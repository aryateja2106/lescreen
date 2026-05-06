# lesd — LeScreen Daemon (v0)

`lesd` is a single Rust binary with two roles. On your control machine it runs
as a **hub** that exposes a tiny HTTP fleet API plus a mobile-first web UI. On
target machines it runs as an **agent** that pairs once with the hub and then
heartbeats every 30 seconds.

This is the throwaway-able v0. No agent spawn, no VNC bridge, no auth beyond
bearer tokens, self-signed TLS only. v1 will harden.

## Install

You need Rust on every machine that will run `lesd` (hub or agent). v0 builds
from source.

```bash
# from this repo
cd /path/to/lescreen
cargo install --path lesd
# or run without installing
cargo run -p lesd -- serve
```

Data lives under `~/.config/lesd/` by default (override with `LESD_HOME`).

## Run the hub

```bash
lesd serve --admin-secret hunter2
```

Defaults: `--bind 0.0.0.0`, `--port 8443`, data dir `~/.config/lesd/`. The web
UI is at `http://127.0.0.1:8443/`. From anywhere other than loopback you must
present the admin secret either as a header (`X-Admin-Secret: hunter2`) or via
the URL hash (`http://hub.tail.../#secret=hunter2`).

## Pair a new machine

On the hub:

```bash
LESD_ADMIN_SECRET=hunter2 lesd pair --label "DataFlow VM" \
    --hub http://127.0.0.1:8443
```

`lesd pair` prints a code, an install one-liner, and an ASCII QR to **stderr**.
Stdout receives a single JSON line you can pipe into other tools.

Example output:

```
  Pair code: ABCD-1234
  Expires in 10 minutes.

  Run on the target machine:
    curl -fsSL http://10.0.0.5:8443/install.sh | bash -s -- --hub http://10.0.0.5:8443 --token <TOK> --label 'DataFlow VM'

  Or scan this QR with the agent app:
    [ascii qr]
```

Paste the one-liner on the target machine. It runs `cargo install` from this
git repo, then `lesd join`. Within 30 seconds the hub web UI shows the new
machine as `online`.

## Run as an agent (manually)

```bash
lesd join http://hub.tail.example:8443 --token <PAIR_TOKEN> --label "DataFlow VM"
```

Blocks the foreground. `Ctrl-C` stops the heartbeat loop. The agent token is
persisted at `~/.config/lesd/agent_token` so v1 can resume without a fresh
pair.

## CLI reference

```
lesd serve [--port 8443] [--bind 0.0.0.0] [--data-dir DIR] [--admin-secret S] [--public-url URL]
lesd pair  [--label NAME] [--hub URL]
lesd join  <hub-url> --token T [--label NAME] [--data-dir DIR]
lesd version
lesd doctor [--data-dir DIR]
```

Environment overrides: `LESD_HOME`, `LESD_ADMIN_SECRET`, `LESD_PUBLIC_URL`.

## HTTP API (v0)

| Method | Path | Auth |
|---|---|---|
| `GET`  | `/v1/health`         | none |
| `POST` | `/v1/pair/start`     | local-only OR `X-Admin-Secret` |
| `POST` | `/v1/pair/complete`  | bearer pair token |
| `GET`  | `/v1/pair/qr?token=` | local-only OR `X-Admin-Secret` |
| `POST` | `/v1/heartbeat`      | bearer agent token |
| `GET`  | `/v1/fleet`          | local-only OR `X-Admin-Secret` OR bearer agent token |
| `GET`  | `/`                  | none (HTML) |
| `GET`  | `/install.sh`        | none (shell script) |

"local-only" = the request originates from `127.0.0.1`/`::1`. Tailscale
clients are not local; use the admin secret.

## Troubleshooting

| Symptom | Fix |
|---|---|
| `lesd pair` says `is lesd serve running locally?` | Start the hub. If you're calling a remote hub, set `LESD_ADMIN_SECRET` and pass `--hub https://...`. |
| Agent never appears in the fleet | On the agent machine: `lesd doctor`. Check that the hub URL resolves. The agent prints `heartbeat ok (Ns uptime)` on each successful beat. |
| Web UI shows `Could not load fleet` | You opened the UI from a non-loopback origin without setting `#secret=...` in the URL. |
| `cargo install` fails on the agent | Install Rust first: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \| sh -s -- -y`. |
| Self-signed TLS errors | v0 accepts invalid certs intentionally. v1 will require a real chain. |

## Test

```bash
cargo test -p lesd
cargo clippy --all-targets -- -D warnings
```

## Layout

```
lesd/
├── src/
│   ├── main.rs        # clap dispatch
│   ├── lib.rs         # shared types
│   ├── server.rs      # axum app + handlers
│   ├── store.rs       # rusqlite layer
│   ├── pair.rs        # codes, tokens, ASCII QR
│   ├── join.rs        # agent heartbeat loop
│   ├── machine.rs     # identity, OS, IP
│   ├── auth.rs        # bearer + admin secret middleware
│   └── web/index.html # mobile-first fleet view
└── tests/
    └── integration.rs # end-to-end pair → heartbeat → fleet
```
