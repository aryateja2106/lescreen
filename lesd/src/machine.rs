//! Machine identity and OS detection helpers.
//!
//! `machine_id` is a stable random UUID stored in `<data_dir>/machine_id`.
//! It is generated on first run and reused thereafter, so a single host
//! keeps the same identity across daemon restarts.

use anyhow::{Context, Result};
use std::path::Path;
use uuid::Uuid;

/// Read or create the persistent machine_id file under `data_dir`.
pub fn load_or_create_machine_id(data_dir: &Path) -> Result<String> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("create data dir {}", data_dir.display()))?;
    let path = data_dir.join("machine_id");
    if path.exists() {
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("read {}", path.display()))?;
        let trimmed = raw.trim().to_string();
        if !trimmed.is_empty() {
            return Ok(trimmed);
        }
    }
    let id = Uuid::new_v4().to_string();
    std::fs::write(&path, &id).with_context(|| format!("write {}", path.display()))?;
    Ok(id)
}

/// Best-effort short OS string, e.g. `"macos-arm64"` or `"linux-x86_64"`.
pub fn os_string() -> String {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    format!("{os}-{arch}")
}

/// Hostname as a `String`, falling back to `"unknown"` if the OS call fails.
pub fn hostname_string() -> String {
    hostname::get()
        .ok()
        .and_then(|h| h.into_string().ok())
        .unwrap_or_else(|| "unknown".to_string())
}

/// Best-effort primary IPv4 address. Returns the first non-loopback IPv4
/// address found by `sysinfo`, falling back to the loopback address.
pub fn primary_ip() -> String {
    use sysinfo::Networks;
    let nets = Networks::new_with_refreshed_list();
    for (_iface, data) in nets.iter() {
        for ip in data.ip_networks() {
            if let std::net::IpAddr::V4(v4) = ip.addr {
                if !v4.is_loopback() && !v4.is_unspecified() && !v4.is_link_local() {
                    return v4.to_string();
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

/// Process uptime (rough): seconds since this process started. Computed from
/// a `std::time::Instant` captured when the daemon initialises.
pub fn uptime_s(start: std::time::Instant) -> u64 {
    start.elapsed().as_secs()
}
