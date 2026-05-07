//! Axum HTTP server for `lesd serve`.
//!
//! Wires up the seven routes defined in the project brief and serves the
//! mobile-first web UI from a single `include_str!`'d HTML blob.

use anyhow::Result;
use axum::{
    extract::{ConnectInfo, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;

use crate::auth::{bearer_token, is_local_or_admin};
use crate::pair::{generate_pair, install_oneliner, svg_qr, PAIR_TOKEN_TTL_SECONDS};
use crate::store::Store;
use crate::{
    machine, FleetResponse, HealthResponse, HeartbeatRequest, HeartbeatResponse,
    PairCompleteRequest, PairCompleteResponse, PairStartRequest, PairStartResponse, VERSION,
};

/// Embedded UI. Single static asset, served at `GET /`.
const INDEX_HTML: &str = include_str!("web/index.html");

/// Bootstrap script offered at `GET /install.sh`.
const INSTALL_SH: &str = include_str!("../../install.sh");

/// Shared application state passed to every handler.
#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub admin_secret: Option<String>,
    pub start_instant: Instant,
    pub machine_id: String,
    pub public_url: Arc<std::sync::Mutex<String>>,
    pub data_dir: PathBuf,
}

impl AppState {
    pub fn new(store: Store, admin_secret: Option<String>, machine_id: String) -> Self {
        Self {
            store,
            admin_secret,
            start_instant: Instant::now(),
            machine_id,
            public_url: Arc::new(std::sync::Mutex::new(String::new())),
            data_dir: PathBuf::from("."),
        }
    }

    pub fn set_data_dir(&mut self, path: PathBuf) {
        self.data_dir = path;
    }

    pub fn set_public_url(&self, url: String) {
        if let Ok(mut g) = self.public_url.lock() {
            *g = url;
        }
    }

    fn admin_secret_opt(&self) -> Option<&str> {
        self.admin_secret.as_deref()
    }
}

/// Build the axum router for the given state.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index_handler))
        .route("/install.sh", get(install_handler))
        .route("/dl/:name", get(dl_handler))
        .route("/v1/health", get(health_handler))
        .route("/v1/pair/start", post(pair_start_handler))
        .route("/v1/pair/complete", post(pair_complete_handler))
        .route("/v1/pair/qr", get(pair_qr_handler))
        .route("/v1/heartbeat", post(heartbeat_handler))
        .route("/v1/fleet", get(fleet_handler))
        .route("/v1/term/local", get(crate::term::term_local_handler))
        .layer(TraceLayer::new_for_http())
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .with_state(state)
}

/// Bind and serve. Blocks until ctrl-c.
pub async fn serve(state: AppState, addr: SocketAddr) -> Result<()> {
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("lesd serving on http://{}", addr);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}

// --- handlers ---------------------------------------------------------------

async fn index_handler() -> impl IntoResponse {
    Html(INDEX_HTML)
}

async fn install_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        [("content-type", "text/x-shellscript; charset=utf-8")],
        INSTALL_SH,
    )
}

async fn health_handler(State(state): State<AppState>) -> impl IntoResponse {
    let resp = HealthResponse {
        ok: true,
        version: VERSION,
        machine_id: state.machine_id.clone(),
        hostname: machine::hostname_string(),
        os: machine::os_string(),
        uptime_s: machine::uptime_s(state.start_instant),
    };
    Json(resp)
}

async fn pair_start_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Option<Json<PairStartRequest>>,
) -> Response {
    if !is_local_or_admin(peer, &headers, state.admin_secret_opt()) {
        return (StatusCode::UNAUTHORIZED, "local-only or admin secret required").into_response();
    }
    let label = body.and_then(|Json(b)| b.label);
    let (code, token) = generate_pair();
    let expires_at = match state.store.insert_pair_token(
        &token,
        &code,
        label.as_deref(),
        PAIR_TOKEN_TTL_SECONDS,
    ) {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("pair_start insert failed: {e}");
            return (StatusCode::INTERNAL_SERVER_ERROR, "store error").into_response();
        }
    };
    let hub = {
        let g = state.public_url.lock().unwrap();
        if g.is_empty() {
            format!("http://{}", peer.ip())
        } else {
            g.clone()
        }
    };
    let oneliner = install_oneliner(&hub, &token, label.as_deref());
    Json(PairStartResponse {
        code,
        token,
        expires_at,
        install_oneliner: oneliner,
    })
    .into_response()
}

#[derive(Deserialize)]
struct QrParams {
    token: String,
}

async fn pair_qr_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<QrParams>,
) -> Response {
    if !is_local_or_admin(peer, &headers, state.admin_secret_opt()) {
        return (StatusCode::UNAUTHORIZED, "local-only or admin secret required").into_response();
    }
    // Encode the FULL install one-liner so the QR is actionable on scan, not
    // just an opaque token. Look up the token's label so the rendered command
    // matches what `pair_start_handler` returned.
    let label = state
        .store
        .lookup_pair_token(&q.token)
        .ok()
        .flatten()
        .and_then(|(label, _)| label);
    let hub = {
        let g = state.public_url.lock().unwrap();
        g.clone()
    };
    let payload = if hub.is_empty() {
        q.token.clone()
    } else {
        install_oneliner(&hub, &q.token, label.as_deref())
    };
    let svg = svg_qr(&payload);
    if svg.is_empty() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "qr render failed").into_response();
    }
    (
        StatusCode::OK,
        [
            ("content-type", "image/svg+xml; charset=utf-8"),
            ("cache-control", "no-store"),
        ],
        svg,
    )
        .into_response()
}

async fn dl_handler(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Response {
    // Whitelist: only allow `lesd-<os>-<arch>` filenames. No path traversal.
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        || name.contains("..")
        || !name.starts_with("lesd-")
    {
        return (StatusCode::BAD_REQUEST, "invalid binary name").into_response();
    }
    let path = state.data_dir.join("binaries").join(&name);
    match tokio::fs::read(&path).await {
        Ok(bytes) => (
            StatusCode::OK,
            [
                ("content-type", "application/octet-stream"),
                ("content-disposition", "attachment"),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => (StatusCode::NOT_FOUND, format!("binary not staged: {name}")).into_response(),
    }
}

async fn pair_complete_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PairCompleteRequest>,
) -> Response {
    let provided = bearer_token(&headers).unwrap_or_default();
    if provided.is_empty() || provided != body.token {
        return (StatusCode::UNAUTHORIZED, "missing or mismatched bearer token").into_response();
    }
    let label = match state.store.lookup_pair_token(&provided) {
        Ok(Some((label, _expires))) => label,
        Ok(None) => return (StatusCode::UNAUTHORIZED, "unknown or expired pair token").into_response(),
        Err(e) => {
            tracing::error!("pair_complete lookup failed: {e}");
            return (StatusCode::INTERNAL_SERVER_ERROR, "store error").into_response();
        }
    };
    let machine_id = if body.machine_id_proposal.trim().is_empty() {
        uuid::Uuid::new_v4().to_string()
    } else {
        body.machine_id_proposal.clone()
    };
    let final_label = body.label.clone().or(label);
    if let Err(e) = state.store.upsert_machine(
        &machine_id,
        &body.hostname,
        &body.os,
        &body.ip,
        final_label.as_deref(),
    ) {
        tracing::error!("upsert_machine failed: {e}");
        return (StatusCode::INTERNAL_SERVER_ERROR, "store error").into_response();
    }
    let agent_token = crate::pair::random_token();
    if let Err(e) = state.store.insert_agent_token(&agent_token, &machine_id) {
        tracing::error!("insert_agent_token failed: {e}");
        return (StatusCode::INTERNAL_SERVER_ERROR, "store error").into_response();
    }
    if let Err(e) = state.store.redeem_pair_token(&provided) {
        tracing::error!("redeem_pair_token failed: {e}");
    }
    Json(PairCompleteResponse {
        machine_id,
        agent_token,
    })
    .into_response()
}

async fn heartbeat_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<HeartbeatRequest>,
) -> Response {
    let token = match bearer_token(&headers) {
        Some(t) => t,
        None => return (StatusCode::UNAUTHORIZED, "missing bearer token").into_response(),
    };
    let owner = match state.store.machine_id_for_agent_token(&token) {
        Ok(Some(id)) => id,
        Ok(None) => return (StatusCode::UNAUTHORIZED, "unknown agent token").into_response(),
        Err(e) => {
            tracing::error!("agent_token lookup failed: {e}");
            return (StatusCode::INTERNAL_SERVER_ERROR, "store error").into_response();
        }
    };
    if owner != body.machine_id {
        return (StatusCode::FORBIDDEN, "token does not match machine_id").into_response();
    }
    if let Err(e) = state.store.record_heartbeat(
        &body.machine_id,
        &body.hostname,
        &body.os,
        &body.ip,
        body.uptime_s,
    ) {
        tracing::error!("record_heartbeat failed: {e}");
        return (StatusCode::INTERNAL_SERVER_ERROR, "store error").into_response();
    }
    Json(HeartbeatResponse {
        ok: true,
        next_in_s: 30,
    })
    .into_response()
}

async fn fleet_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let local_ok = is_local_or_admin(peer, &headers, state.admin_secret_opt());
    let agent_ok = match bearer_token(&headers) {
        Some(t) => state
            .store
            .machine_id_for_agent_token(&t)
            .ok()
            .flatten()
            .is_some(),
        None => false,
    };
    if !local_ok && !agent_ok {
        return (StatusCode::UNAUTHORIZED, "local-only, admin secret, or agent token required")
            .into_response();
    }
    match state.store.list_machines() {
        Ok(machines) => Json(FleetResponse { machines }).into_response(),
        Err(e) => {
            tracing::error!("list_machines failed: {e}");
            (StatusCode::INTERNAL_SERVER_ERROR, "store error").into_response()
        }
    }
}

// Suppress unused-warning for `HashMap` in case future handlers want it.
#[allow(dead_code)]
fn _types_marker(_: HashMap<String, String>) {}
