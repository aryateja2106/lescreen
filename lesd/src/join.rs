//! Join mode: pair-complete handshake + heartbeat loop.
//!
//! Run by `lesd join <hub-url> --token T`. Blocks the process forever; the
//! user terminates it with Ctrl-C (v0 deliberately does not install a
//! systemd unit or launch agent).

use anyhow::{anyhow, Context, Result};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::{
    machine, HeartbeatRequest, HeartbeatResponse, PairCompleteRequest, PairCompleteResponse,
};

/// Heartbeat cadence. Matches `next_in_s` returned by the hub.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

/// Run the full join flow: pair-complete once, then heartbeat forever.
pub async fn run_join(
    hub_url: &str,
    pair_token: &str,
    label: Option<&str>,
    data_dir: &Path,
) -> Result<()> {
    let hub_url = hub_url.trim_end_matches('/').to_string();
    let machine_id = machine::load_or_create_machine_id(data_dir)?;
    let hostname = machine::hostname_string();
    let os = machine::os_string();
    let ip = machine::primary_ip();

    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true) // v0 ships self-signed; tighten in v1
        .timeout(Duration::from_secs(20))
        .build()?;

    tracing::info!(
        "join: completing pair with hub={} machine_id={} hostname={}",
        hub_url,
        machine_id,
        hostname
    );

    let complete_req = PairCompleteRequest {
        token: pair_token.to_string(),
        hostname: hostname.clone(),
        os: os.clone(),
        ip: ip.clone(),
        machine_id_proposal: machine_id.clone(),
        label: label.map(|s| s.to_string()),
    };
    let resp = client
        .post(format!("{hub_url}/v1/pair/complete"))
        .bearer_auth(pair_token)
        .json(&complete_req)
        .send()
        .await
        .context("send pair/complete")?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow!("pair/complete failed: {status} {body}"));
    }
    let complete: PairCompleteResponse = resp
        .json()
        .await
        .context("parse pair/complete response")?;
    let agent_token = complete.agent_token.clone();
    let machine_id = complete.machine_id.clone();

    // Persist the agent token next to machine_id so a future v1 systemd unit
    // can resume without a fresh pair.
    let token_path = data_dir.join("agent_token");
    if let Some(parent) = token_path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    if let Err(e) = std::fs::write(&token_path, &agent_token) {
        tracing::warn!("could not persist agent token: {e}");
    }

    tracing::info!("join: paired as machine_id={}", machine_id);
    println!("paired with hub: machine_id={machine_id}");

    // Heartbeat loop.
    let started = Instant::now();
    loop {
        let req = HeartbeatRequest {
            machine_id: machine_id.clone(),
            os: os.clone(),
            hostname: hostname.clone(),
            ip: machine::primary_ip(),
            uptime_s: started.elapsed().as_secs(),
            agents: Vec::new(),
        };
        match client
            .post(format!("{hub_url}/v1/heartbeat"))
            .bearer_auth(&agent_token)
            .json(&req)
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => {
                let next_in = r
                    .json::<HeartbeatResponse>()
                    .await
                    .map(|h| h.next_in_s)
                    .unwrap_or(30);
                tracing::debug!("heartbeat ok, next_in={next_in}");
                println!("heartbeat ok ({}s uptime)", req.uptime_s);
            }
            Ok(r) => {
                let status = r.status();
                let body = r.text().await.unwrap_or_default();
                tracing::warn!("heartbeat failed: {status} {body}");
            }
            Err(e) => tracing::warn!("heartbeat error: {e}"),
        }
        tokio::time::sleep(HEARTBEAT_INTERVAL).await;
    }
}
