//! End-to-end integration test: spawn a hub on a random port, walk the full
//! pair → complete → heartbeat → fleet flow, assert each step.

use std::net::SocketAddr;
use std::time::Duration;

use lesd::{
    server::{self, AppState},
    store::Store,
    FleetResponse, HeartbeatRequest, HeartbeatResponse, PairCompleteRequest, PairCompleteResponse,
    PairStartResponse,
};

async fn spawn_hub() -> (SocketAddr, tempfile::TempDir) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(&tmp.path().join("lesd.db")).expect("store");
    let state = AppState::new(store, Some("test-secret".into()), "hub-machine".into());
    state.set_public_url("http://hub.test".into());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = server::build_router(state);
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .ok();
    });
    // Tiny pause so the listener is ready.
    tokio::time::sleep(Duration::from_millis(50)).await;
    (addr, tmp)
}

#[tokio::test]
async fn health_route_serves_json() {
    let (addr, _tmp) = spawn_hub().await;
    let body: serde_json::Value = reqwest::get(format!("http://{addr}/v1/health"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["ok"], serde_json::Value::Bool(true));
    assert!(!body["version"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn pair_complete_heartbeat_fleet_roundtrip() {
    let (addr, _tmp) = spawn_hub().await;
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // pair/start (loopback caller, so admin secret not required)
    let pair: PairStartResponse = client
        .post(format!("{base}/v1/pair/start"))
        .json(&serde_json::json!({ "label": "DataFlow VM" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(pair.code.contains('-'));
    assert!(!pair.token.is_empty());
    assert!(pair.install_oneliner.contains("--hub"));

    // pair/complete with the bearer token
    let complete_req = PairCompleteRequest {
        token: pair.token.clone(),
        hostname: "dataflow".into(),
        os: "linux-x86_64".into(),
        ip: "10.1.10.62".into(),
        machine_id_proposal: "machine-dataflow".into(),
        label: None,
    };
    let complete: PairCompleteResponse = client
        .post(format!("{base}/v1/pair/complete"))
        .bearer_auth(&pair.token)
        .json(&complete_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(complete.machine_id, "machine-dataflow");
    assert!(!complete.agent_token.is_empty());

    // pair/complete a second time should be rejected (token redeemed)
    let second = client
        .post(format!("{base}/v1/pair/complete"))
        .bearer_auth(&pair.token)
        .json(&complete_req)
        .send()
        .await
        .unwrap();
    assert!(!second.status().is_success());

    // heartbeat with the agent token
    let hb_req = HeartbeatRequest {
        machine_id: complete.machine_id.clone(),
        os: "linux-x86_64".into(),
        hostname: "dataflow".into(),
        ip: "10.1.10.62".into(),
        uptime_s: 7,
        agents: Vec::new(),
    };
    let hb: HeartbeatResponse = client
        .post(format!("{base}/v1/heartbeat"))
        .bearer_auth(&complete.agent_token)
        .json(&hb_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(hb.ok);
    assert_eq!(hb.next_in_s, 30);

    // fleet should now contain the machine
    let fleet: FleetResponse = client
        .get(format!("{base}/v1/fleet"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fleet.machines.len(), 1);
    assert_eq!(fleet.machines[0].machine_id, "machine-dataflow");
    assert_eq!(fleet.machines[0].hostname, "dataflow");
    assert_eq!(fleet.machines[0].status, "online");

    // wrong agent token: heartbeat must fail
    let bad = client
        .post(format!("{base}/v1/heartbeat"))
        .bearer_auth("not-a-real-token")
        .json(&hb_req)
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status().as_u16(), 401);
}

#[tokio::test]
async fn index_html_served() {
    let (addr, _tmp) = spawn_hub().await;
    let r = reqwest::get(format!("http://{addr}/")).await.unwrap();
    assert!(r.status().is_success());
    let ctype = r
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(ctype.contains("text/html"), "got content-type {ctype}");
    let body = r.text().await.unwrap();
    assert!(body.contains("LeScreen Fleet"));
}

#[tokio::test]
async fn install_sh_served() {
    let (addr, _tmp) = spawn_hub().await;
    let r = reqwest::get(format!("http://{addr}/install.sh")).await.unwrap();
    assert!(r.status().is_success());
    let body = r.text().await.unwrap();
    assert!(body.contains("lesd"));
    assert!(body.contains("--hub"));
}
