//! SQLite persistence layer.
//!
//! Three tables:
//!
//! * `pair_tokens` — short-lived (default 10 min) bearer tokens that the
//!   target machine presents to `/v1/pair/complete`. Single-use; deleted on
//!   redemption.
//! * `agent_tokens` — long-lived bearer tokens issued at pair completion.
//!   The agent presents these on every heartbeat.
//! * `machines` — fleet roster. One row per joined machine. Last-seen and
//!   live-ish state are updated on every heartbeat.

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::{Arc, Mutex};
use time::OffsetDateTime;

use crate::MachineView;

/// Threadsafe handle to the on-disk SQLite database.
#[derive(Clone)]
pub struct Store {
    inner: Arc<Mutex<Connection>>,
}

impl Store {
    /// Open the database at `path` (creating it if needed) and run migrations.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create db parent dir {}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("open sqlite db at {}", path.display()))?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            CREATE TABLE IF NOT EXISTS pair_tokens (
                token TEXT PRIMARY KEY,
                code TEXT NOT NULL,
                label TEXT,
                created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS agent_tokens (
                token TEXT PRIMARY KEY,
                machine_id TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS machines (
                machine_id TEXT PRIMARY KEY,
                hostname TEXT NOT NULL,
                os TEXT NOT NULL,
                ip TEXT NOT NULL,
                label TEXT,
                first_seen TEXT NOT NULL,
                last_seen TEXT NOT NULL,
                uptime_s INTEGER NOT NULL DEFAULT 0
            );
            "#,
        )?;
        Ok(Self {
            inner: Arc::new(Mutex::new(conn)),
        })
    }

    /// In-memory store for tests.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            r#"
            CREATE TABLE pair_tokens (
                token TEXT PRIMARY KEY,
                code TEXT NOT NULL,
                label TEXT,
                created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL
            );
            CREATE TABLE agent_tokens (
                token TEXT PRIMARY KEY,
                machine_id TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TABLE machines (
                machine_id TEXT PRIMARY KEY,
                hostname TEXT NOT NULL,
                os TEXT NOT NULL,
                ip TEXT NOT NULL,
                label TEXT,
                first_seen TEXT NOT NULL,
                last_seen TEXT NOT NULL,
                uptime_s INTEGER NOT NULL DEFAULT 0
            );
            "#,
        )?;
        Ok(Self {
            inner: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn insert_pair_token(
        &self,
        token: &str,
        code: &str,
        label: Option<&str>,
        ttl_seconds: i64,
    ) -> Result<String> {
        let now = OffsetDateTime::now_utc();
        let expires = now + time::Duration::seconds(ttl_seconds);
        let now_s = now
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap();
        let exp_s = expires
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap();
        let conn = self.inner.lock().unwrap();
        conn.execute(
            "INSERT INTO pair_tokens (token, code, label, created_at, expires_at) VALUES (?, ?, ?, ?, ?)",
            params![token, code, label, now_s, exp_s],
        )?;
        Ok(exp_s)
    }

    /// Look up a pair token. Returns `(label, expires_at)` if present.
    pub fn lookup_pair_token(&self, token: &str) -> Result<Option<(Option<String>, String)>> {
        let conn = self.inner.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT label, expires_at FROM pair_tokens WHERE token = ?",
                params![token],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        Ok(row)
    }

    /// Delete the given pair token (single-use redemption).
    pub fn redeem_pair_token(&self, token: &str) -> Result<()> {
        let conn = self.inner.lock().unwrap();
        conn.execute("DELETE FROM pair_tokens WHERE token = ?", params![token])?;
        Ok(())
    }

    /// Insert (or update on conflict) a machine row, then return the canonical
    /// `machine_id`. The proposal is honoured if it does not collide.
    pub fn upsert_machine(
        &self,
        machine_id: &str,
        hostname: &str,
        os: &str,
        ip: &str,
        label: Option<&str>,
    ) -> Result<()> {
        let now = OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap();
        let conn = self.inner.lock().unwrap();
        conn.execute(
            "INSERT INTO machines (machine_id, hostname, os, ip, label, first_seen, last_seen, uptime_s)
             VALUES (?, ?, ?, ?, ?, ?, ?, 0)
             ON CONFLICT(machine_id) DO UPDATE SET
                hostname = excluded.hostname,
                os = excluded.os,
                ip = excluded.ip,
                label = COALESCE(excluded.label, machines.label),
                last_seen = excluded.last_seen",
            params![machine_id, hostname, os, ip, label, now, now],
        )?;
        Ok(())
    }

    pub fn insert_agent_token(&self, token: &str, machine_id: &str) -> Result<()> {
        let now = OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap();
        let conn = self.inner.lock().unwrap();
        conn.execute(
            "INSERT INTO agent_tokens (token, machine_id, created_at) VALUES (?, ?, ?)",
            params![token, machine_id, now],
        )?;
        Ok(())
    }

    /// Look up a machine_id from an agent bearer token.
    pub fn machine_id_for_agent_token(&self, token: &str) -> Result<Option<String>> {
        let conn = self.inner.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT machine_id FROM agent_tokens WHERE token = ?",
                params![token],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(row)
    }

    /// Update last_seen + uptime + ip/hostname/os for an existing machine.
    pub fn record_heartbeat(
        &self,
        machine_id: &str,
        hostname: &str,
        os: &str,
        ip: &str,
        uptime_s: u64,
    ) -> Result<()> {
        let now = OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap();
        let conn = self.inner.lock().unwrap();
        conn.execute(
            "UPDATE machines SET hostname = ?, os = ?, ip = ?, last_seen = ?, uptime_s = ? WHERE machine_id = ?",
            params![hostname, os, ip, now, uptime_s as i64, machine_id],
        )?;
        Ok(())
    }

    /// List every machine known to the hub, sorted by `last_seen` descending.
    pub fn list_machines(&self) -> Result<Vec<MachineView>> {
        let conn = self.inner.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT machine_id, hostname, os, ip, last_seen, label FROM machines ORDER BY last_seen DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })?;
        let now = OffsetDateTime::now_utc();
        let mut out = Vec::new();
        for row in rows {
            let (machine_id, hostname, os, ip, last_seen, label) = row?;
            let status = match OffsetDateTime::parse(
                &last_seen,
                &time::format_description::well_known::Rfc3339,
            ) {
                Ok(parsed) => {
                    let age = (now - parsed).whole_seconds();
                    if age <= 90 {
                        "online".to_string()
                    } else {
                        "stale".to_string()
                    }
                }
                Err(_) => "unknown".to_string(),
            };
            out.push(MachineView {
                machine_id,
                hostname,
                os,
                ip,
                last_seen,
                status,
                label,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_token_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        s.insert_pair_token("tok", "ABCD-1234", Some("dev"), 600)
            .unwrap();
        let row = s.lookup_pair_token("tok").unwrap().expect("present");
        assert_eq!(row.0.as_deref(), Some("dev"));
        s.redeem_pair_token("tok").unwrap();
        assert!(s.lookup_pair_token("tok").unwrap().is_none());
    }

    #[test]
    fn machine_upsert_and_heartbeat() {
        let s = Store::open_in_memory().unwrap();
        s.upsert_machine("m1", "host", "linux-x86_64", "10.0.0.1", Some("vm"))
            .unwrap();
        s.insert_agent_token("agent-tok", "m1").unwrap();
        assert_eq!(
            s.machine_id_for_agent_token("agent-tok").unwrap().as_deref(),
            Some("m1")
        );
        s.record_heartbeat("m1", "host", "linux-x86_64", "10.0.0.1", 42)
            .unwrap();
        let list = s.list_machines().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].machine_id, "m1");
        assert_eq!(list[0].status, "online");
    }
}
