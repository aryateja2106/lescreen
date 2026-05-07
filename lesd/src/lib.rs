//! lesd — LeScreen Daemon
//!
//! Two roles in one binary, dispatched by the CLI subcommand:
//!
//! * `lesd serve` — hub mode. Runs an axum HTTP server that exposes a small
//!   fleet API (`/v1/health`, `/v1/pair/start`, `/v1/pair/complete`,
//!   `/v1/heartbeat`, `/v1/fleet`) plus a mobile-first web UI at `/`.
//!   State is persisted in SQLite under the data directory.
//!
//! * `lesd join` — agent mode. Calls a hub's `/v1/pair/complete` once with a
//!   short-lived pair token, stashes the long-lived agent token returned by
//!   the hub, and then heartbeats every 30 seconds for the lifetime of the
//!   process.
//!
//! Plus housekeeping subcommands: `pair`, `version`, `doctor`.

pub mod auth;
pub mod join;
pub mod machine;
pub mod pair;
pub mod server;
pub mod store;
pub mod term;

use serde::{Deserialize, Serialize};

/// Shape of a machine row as returned by `/v1/fleet`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineView {
    pub machine_id: String,
    pub hostname: String,
    pub os: String,
    pub ip: String,
    /// RFC 3339 timestamp of the last heartbeat.
    pub last_seen: String,
    /// `"online"` if seen within the last 90 seconds, otherwise `"stale"`.
    pub status: String,
    pub label: Option<String>,
}

/// Shape of `GET /v1/health`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub version: &'static str,
    pub machine_id: String,
    pub hostname: String,
    pub os: String,
    pub uptime_s: u64,
}

/// Shape of `POST /v1/pair/start`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PairStartRequest {
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairStartResponse {
    pub code: String,
    pub token: String,
    pub expires_at: String,
    /// Convenience: a one-liner the user can paste on the target machine.
    pub install_oneliner: String,
}

/// Shape of `POST /v1/pair/complete`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairCompleteRequest {
    pub token: String,
    pub hostname: String,
    pub os: String,
    pub ip: String,
    pub machine_id_proposal: String,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairCompleteResponse {
    pub machine_id: String,
    pub agent_token: String,
}

/// Shape of `POST /v1/heartbeat`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatRequest {
    pub machine_id: String,
    pub os: String,
    pub hostname: String,
    pub ip: String,
    pub uptime_s: u64,
    /// Reserved for v1 — list of agent processes spawned on this machine.
    #[serde(default)]
    pub agents: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatResponse {
    pub ok: bool,
    pub next_in_s: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetResponse {
    pub machines: Vec<MachineView>,
}

/// Crate version string, surfaced through `/v1/health` and `lesd version`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
