//! Hub-local PTY over WebSocket.
//!
//! Spawns a login shell on the hub machine and pipes its stdin/stdout to a
//! WebSocket client. Used by the web UI to embed an xterm.js terminal inside
//! a phone-friendly modal for quick smoke-tests of the agent connection.
//!
//! Wire protocol (text frames, JSON, both directions):
//!
//! * client → server `{"i":"<utf8-bytes>"}` — stdin from xterm
//! * client → server `{"r":{"cols":N,"rows":N}}` — resize PTY
//! * server → client `{"o":"<utf8-bytes>"}` — stdout from PTY
//! * server → client `{"e":<exit_code>}` — child exited
//!
//! The handler is admin-gated identically to `/v1/pair/start`: loopback OR
//! the `X-Admin-Secret` header. Browsers cannot send custom headers on a WS
//! handshake from script, so the secret moves to the `?secret=…` query.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        ConnectInfo, Query, State,
    },
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::Arc;

use crate::auth::is_local_or_admin;
use crate::server::AppState;

#[derive(Debug, Deserialize)]
pub struct TermQuery {
    /// Admin secret carried in the URL because browsers cannot send headers
    /// on a WebSocket handshake from script.
    #[serde(default)]
    pub secret: Option<String>,
    /// Optional shell override. Defaults to `$SHELL` else `/bin/bash`.
    #[serde(default)]
    pub cmd: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ClientMsg {
    Input { i: String },
    Resize { r: ResizeMsg },
}

#[derive(Debug, Deserialize)]
struct ResizeMsg {
    cols: u16,
    rows: u16,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum ServerMsg<'a> {
    Output { o: &'a str },
    Exit { e: i32 },
}

pub async fn term_local_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(q): Query<TermQuery>,
) -> Response {
    let mut hdrs = axum::http::HeaderMap::new();
    if let Some(s) = &q.secret {
        if let Ok(v) = axum::http::HeaderValue::from_str(s) {
            hdrs.insert("x-admin-secret", v);
        }
    }
    if !is_local_or_admin(peer, &hdrs, state.admin_secret.as_deref()) {
        return (
            axum::http::StatusCode::UNAUTHORIZED,
            "local-only or admin secret required",
        )
            .into_response();
    }
    let cmd = q.cmd.clone();
    ws.on_upgrade(move |socket| async move { run_pty_session(socket, cmd).await })
}

async fn run_pty_session(socket: WebSocket, cmd_override: Option<String>) {
    let pty_system = portable_pty::native_pty_system();
    let pair = match pty_system.openpty(portable_pty::PtySize {
        rows: 24,
        cols: 80,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(p) => p,
        Err(e) => {
            tracing::error!("openpty failed: {e}");
            return;
        }
    };

    let shell = cmd_override
        .or_else(|| std::env::var("SHELL").ok())
        .unwrap_or_else(|| "/bin/bash".to_string());
    let mut cmd = portable_pty::CommandBuilder::new(&shell);
    cmd.arg("-il");
    if let Ok(home) = std::env::var("HOME") {
        cmd.env("HOME", &home);
        cmd.cwd(&home);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("LANG", "en_US.UTF-8");

    let mut child = match pair.slave.spawn_command(cmd) {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("spawn shell failed: {e}");
            return;
        }
    };
    drop(pair.slave);

    let writer = match pair.master.take_writer() {
        Ok(w) => w,
        Err(e) => {
            tracing::error!("take writer failed: {e}");
            let _ = child.kill();
            return;
        }
    };
    let writer = Arc::new(tokio::sync::Mutex::new(writer));
    let master = Arc::new(tokio::sync::Mutex::new(pair.master));

    let (ws_tx, mut ws_rx) = socket.split();
    let ws_tx = Arc::new(tokio::sync::Mutex::new(ws_tx));

    // PTY reads happen on a blocking thread. Bytes flow through an mpsc into
    // the async send-loop.
    let (data_tx, mut data_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    let mut reader = match master.lock().await.try_clone_reader() {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("clone reader failed: {e}");
            let _ = child.kill();
            return;
        }
    };
    let reader_handle = tokio::task::spawn_blocking(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if data_tx.blocking_send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let ws_tx_send = ws_tx.clone();
    let send_task = tokio::spawn(async move {
        while let Some(chunk) = data_rx.recv().await {
            let text = String::from_utf8_lossy(&chunk).to_string();
            let payload = serde_json::to_string(&ServerMsg::Output { o: &text })
                .unwrap_or_else(|_| String::from("{\"o\":\"\"}"));
            let mut tx = ws_tx_send.lock().await;
            if tx.send(Message::Text(payload)).await.is_err() {
                break;
            }
        }
    });

    let writer_for_recv = writer.clone();
    let master_for_resize = master.clone();
    let recv_task = tokio::spawn(async move {
        while let Some(msg) = ws_rx.next().await {
            let Ok(msg) = msg else { break };
            match msg {
                Message::Text(t) => {
                    if let Ok(parsed) = serde_json::from_str::<ClientMsg>(&t) {
                        match parsed {
                            ClientMsg::Input { i } => {
                                let mut w = writer_for_recv.lock().await;
                                let _ = w.write_all(i.as_bytes());
                                let _ = w.flush();
                            }
                            ClientMsg::Resize { r } => {
                                let m = master_for_resize.lock().await;
                                let _ = m.resize(portable_pty::PtySize {
                                    cols: r.cols,
                                    rows: r.rows,
                                    pixel_width: 0,
                                    pixel_height: 0,
                                });
                            }
                        }
                    }
                }
                Message::Binary(b) => {
                    let mut w = writer_for_recv.lock().await;
                    let _ = w.write_all(&b);
                    let _ = w.flush();
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
    });

    tokio::select! {
        _ = send_task => {},
        _ = recv_task => {},
    }

    let _ = child.kill();
    let exit_code = child
        .wait()
        .ok()
        .map(|s| s.exit_code() as i32)
        .unwrap_or(-1);
    let payload = serde_json::to_string(&ServerMsg::Exit { e: exit_code })
        .unwrap_or_else(|_| String::from("{\"e\":-1}"));
    let mut tx = ws_tx.lock().await;
    let _ = tx.send(Message::Text(payload)).await;
    let _ = tx.send(Message::Close(None)).await;
    let _ = reader_handle.await;
}
