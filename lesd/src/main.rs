//! `lesd` — clap dispatch.
//!
//! Dispatches to one of: `serve`, `pair`, `join`, `version`, `doctor`. The
//! heavy lifting lives in the library modules; `main.rs` is a thin shim.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use lesd::{
    join::run_join,
    machine,
    pair::{ascii_qr, install_oneliner, PAIR_TOKEN_TTL_SECONDS},
    server::{self, AppState},
    store::Store,
    VERSION,
};

#[derive(Parser, Debug)]
#[command(name = "lesd", version = VERSION, about = "LeScreen Daemon — fleet hub + agent")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Run the lesd hub: HTTP API + web UI.
    Serve {
        #[arg(long, default_value_t = 8443)]
        port: u16,

        #[arg(long, default_value = "0.0.0.0")]
        bind: String,

        #[arg(long, env = "LESD_HOME")]
        data_dir: Option<PathBuf>,

        /// Optional shared secret for non-loopback admin endpoints.
        #[arg(long, env = "LESD_ADMIN_SECRET")]
        admin_secret: Option<String>,

        /// Public URL the hub advertises in install one-liners.
        /// Defaults to `http://<bind>:<port>` if not set.
        #[arg(long, env = "LESD_PUBLIC_URL")]
        public_url: Option<String>,
    },

    /// Generate a one-time pair code + token + ASCII QR and exit.
    /// Requires the hub to be running locally.
    Pair {
        #[arg(long)]
        label: Option<String>,

        /// URL of the hub to register the pair token with.
        #[arg(long, default_value = "http://127.0.0.1:8443")]
        hub: String,

        #[arg(long, env = "LESD_HOME")]
        data_dir: Option<PathBuf>,
    },

    /// Run as a fleet agent: pair, then heartbeat forever.
    Join {
        /// Base URL of the lesd hub, e.g. `https://hub.example:8443`.
        hub_url: String,

        /// Pair token from `lesd pair` on the hub.
        #[arg(long)]
        token: String,

        #[arg(long)]
        label: Option<String>,

        #[arg(long, env = "LESD_HOME")]
        data_dir: Option<PathBuf>,
    },

    /// Print version and exit.
    Version,

    /// Run environment probes: data dir writable, port reachable, etc.
    Doctor {
        #[arg(long, env = "LESD_HOME")]
        data_dir: Option<PathBuf>,
    },
}

fn default_data_dir() -> PathBuf {
    if let Ok(v) = std::env::var("LESD_HOME") {
        return PathBuf::from(v);
    }
    if let Some(home) = dirs_home() {
        return home.join(".config").join("lesd");
    }
    PathBuf::from(".lesd")
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

#[tokio::main]
async fn main() -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("lesd=info,axum=info")),
        )
        .try_init();

    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Serve {
            port,
            bind,
            data_dir,
            admin_secret,
            public_url,
        } => cmd_serve(port, bind, data_dir, admin_secret, public_url).await,
        Cmd::Pair {
            label,
            hub,
            data_dir,
        } => cmd_pair(label, hub, data_dir).await,
        Cmd::Join {
            hub_url,
            token,
            label,
            data_dir,
        } => cmd_join(hub_url, token, label, data_dir).await,
        Cmd::Version => {
            println!("lesd {VERSION}");
            Ok(())
        }
        Cmd::Doctor { data_dir } => cmd_doctor(data_dir),
    }
}

async fn cmd_serve(
    port: u16,
    bind: String,
    data_dir: Option<PathBuf>,
    admin_secret: Option<String>,
    public_url: Option<String>,
) -> Result<()> {
    let data_dir = data_dir.unwrap_or_else(default_data_dir);
    std::fs::create_dir_all(&data_dir)
        .with_context(|| format!("create data dir {}", data_dir.display()))?;
    let machine_id = machine::load_or_create_machine_id(&data_dir)?;
    let store = Store::open(&data_dir.join("lesd.db"))?;
    let mut state = AppState::new(store, admin_secret, machine_id.clone());
    state.set_data_dir(data_dir.clone());
    let advertised = public_url.unwrap_or_else(|| format!("http://{bind}:{port}"));
    state.set_public_url(advertised.clone());
    let ip: IpAddr = bind.parse().context("parse --bind as IP address")?;
    let addr = SocketAddr::new(ip, port);
    eprintln!("lesd serve on {addr} — data_dir={}", data_dir.display());
    eprintln!("public url: {advertised}");
    server::serve(state, addr).await
}

async fn cmd_pair(
    label: Option<String>,
    hub: String,
    _data_dir: Option<PathBuf>,
) -> Result<()> {
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .build()?;
    let admin_secret = std::env::var("LESD_ADMIN_SECRET").ok();

    let body = serde_json::json!({ "label": label });
    let mut req = client
        .post(format!("{}/v1/pair/start", hub.trim_end_matches('/')))
        .json(&body);
    if let Some(s) = &admin_secret {
        req = req.header("X-Admin-Secret", s);
    }
    let resp = req.send().await.context(
        "POST /v1/pair/start failed — is `lesd serve` running locally? \
         Set LESD_ADMIN_SECRET if calling a non-loopback hub.",
    )?;
    if !resp.status().is_success() {
        anyhow::bail!(
            "pair/start failed: {} — {}",
            resp.status(),
            resp.text().await.unwrap_or_default()
        );
    }
    let v: serde_json::Value = resp.json().await.context("parse pair/start response")?;
    let code = v["code"].as_str().unwrap_or("?").to_string();
    let token = v["token"].as_str().unwrap_or("?").to_string();
    let oneliner = v["install_oneliner"]
        .as_str()
        .map(|s| s.to_string())
        .unwrap_or_else(|| install_oneliner(&hub, &token, label.as_deref()));

    // Print to stderr so stdout can be safely piped/captured.
    eprintln!();
    eprintln!("  Pair code: {code}");
    eprintln!("  Expires in {} minutes.", PAIR_TOKEN_TTL_SECONDS / 60);
    eprintln!();
    eprintln!("  Run on the target machine:");
    eprintln!("    {oneliner}");
    eprintln!();
    eprintln!("  Or scan this QR with the agent app:");
    let qr = ascii_qr(&token);
    if qr.is_empty() {
        eprintln!("    (qr unavailable)");
    } else {
        for line in qr.lines() {
            eprintln!("    {line}");
        }
    }
    // Stdout: a machine-parseable JSON line for shell pipelines.
    println!("{}", serde_json::to_string(&v)?);
    Ok(())
}

async fn cmd_join(
    hub_url: String,
    token: String,
    label: Option<String>,
    data_dir: Option<PathBuf>,
) -> Result<()> {
    let data_dir = data_dir.unwrap_or_else(default_data_dir);
    run_join(&hub_url, &token, label.as_deref(), &data_dir).await
}

fn cmd_doctor(data_dir: Option<PathBuf>) -> Result<()> {
    let data_dir = data_dir.unwrap_or_else(default_data_dir);
    println!("lesd {VERSION}");
    println!("data_dir: {}", data_dir.display());

    match std::fs::create_dir_all(&data_dir) {
        Ok(_) => println!("[ok] data_dir is writable"),
        Err(e) => println!("[fail] cannot create data_dir: {e}"),
    }

    match machine::load_or_create_machine_id(&data_dir) {
        Ok(id) => println!("[ok] machine_id: {id}"),
        Err(e) => println!("[fail] machine_id: {e}"),
    }

    println!("[ok] hostname: {}", machine::hostname_string());
    println!("[ok] os: {}", machine::os_string());
    println!("[ok] primary_ip: {}", machine::primary_ip());

    let cargo_present = std::process::Command::new("cargo")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if cargo_present {
        println!("[ok] cargo available (needed by install.sh on targets)");
    } else {
        println!("[warn] cargo not found — `lesd join` from source will require Rust on this machine");
    }

    Ok(())
}
