//! Authentication helpers for the lesd hub.
//!
//! Three flavours of caller, all served by the same axum app:
//!
//! * **Local-only routes** (`/v1/pair/start`, `/`) — accept the request if it
//!   originates from `127.0.0.1`/`::1` *or* if the caller presents the admin
//!   secret in the `X-Admin-Secret` header.
//! * **Pair-token routes** (`/v1/pair/complete`) — accept a bearer token that
//!   matches an unredeemed row in the `pair_tokens` table.
//! * **Agent-token routes** (`/v1/heartbeat`, `/v1/fleet`) — accept a bearer
//!   token that matches a row in the `agent_tokens` table. `/v1/fleet` also
//!   accepts the local-only path for the web UI.

use axum::http::HeaderMap;
use std::net::{IpAddr, SocketAddr};

/// Header name carrying the optional admin secret for non-loopback callers.
pub const ADMIN_SECRET_HEADER: &str = "x-admin-secret";

/// Extract a `Bearer <token>` value from the `Authorization` header.
pub fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(axum::http::header::AUTHORIZATION)?.to_str().ok()?;
    let rest = raw.strip_prefix("Bearer ")?;
    if rest.is_empty() {
        None
    } else {
        Some(rest.to_string())
    }
}

/// Returns `true` if the request is allowed on a local-only route.
///
/// `peer` is the connecting socket address. `admin_secret` is the value
/// configured on the hub (`None` = no admin secret was set, in which case
/// only loopback callers are accepted).
pub fn is_local_or_admin(
    peer: SocketAddr,
    headers: &HeaderMap,
    admin_secret: Option<&str>,
) -> bool {
    if is_loopback(peer.ip()) {
        return true;
    }
    let Some(expected) = admin_secret else {
        return false;
    };
    let Some(provided) = headers.get(ADMIN_SECRET_HEADER) else {
        return false;
    };
    provided
        .to_str()
        .map(|v| constant_time_eq(v, expected))
        .unwrap_or(false)
}

fn is_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

/// Constant-time string comparison. Avoids leaking the admin secret length
/// or contents through timing.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn bearer_extraction() {
        let mut h = HeaderMap::new();
        h.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer abc"),
        );
        assert_eq!(bearer_token(&h).as_deref(), Some("abc"));

        let mut empty = HeaderMap::new();
        empty.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer "),
        );
        assert_eq!(bearer_token(&empty), None);

        let none = HeaderMap::new();
        assert_eq!(bearer_token(&none), None);
    }

    #[test]
    fn loopback_is_always_local() {
        let peer: SocketAddr = "127.0.0.1:5500".parse().unwrap();
        let h = HeaderMap::new();
        assert!(is_local_or_admin(peer, &h, None));
        assert!(is_local_or_admin(peer, &h, Some("hunter2")));
    }

    #[test]
    fn non_loopback_requires_admin_secret() {
        let peer: SocketAddr = "10.1.10.62:55555".parse().unwrap();
        let mut h = HeaderMap::new();
        assert!(!is_local_or_admin(peer, &h, None));
        assert!(!is_local_or_admin(peer, &h, Some("hunter2")));
        h.insert(ADMIN_SECRET_HEADER, HeaderValue::from_static("hunter2"));
        assert!(is_local_or_admin(peer, &h, Some("hunter2")));
        assert!(!is_local_or_admin(peer, &h, Some("other")));
    }

    #[test]
    fn constant_time_eq_basic() {
        assert!(constant_time_eq("abc", "abc"));
        assert!(!constant_time_eq("abc", "abd"));
        assert!(!constant_time_eq("abc", "abcd"));
    }
}
