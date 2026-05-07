# LeScreen Features

Capability matrix. One row per user-visible feature, with status, surface area, and follow-up notes. Updated on every merge — see [AGENTS.md](./AGENTS.md).

Last refreshed: 2026-05-07

Status legend:
- ✅ shipped on `main`
- 🚧 partially shipped — usable but rough edges or missing follow-ups
- 🗓️ planned
- 💭 speculative

---

## Fleet management

| # | Feature | Status | Where | Notes |
|---|---|---|---|---|
| 1 | Pair a machine via short code + token | ✅ | `POST /v1/pair/start`, `POST /v1/pair/complete` | 8-char Crockford code (`XXXX-XXXX`), 32-byte URL-safe token, 10-min TTL. |
| 2 | Heartbeat every 30 s | ✅ | `lesd join` → `POST /v1/heartbeat` | Persists in SQLite. Status flips to `stale` after 90 s. |
| 3 | Fleet list with online/stale badges | ✅ | `GET /v1/fleet`, web UI `/` | Mobile-first, polls every 5 s. |
| 4 | Add-machine modal with QR | ✅ | Web UI header → `Add machine` | SVG QR, copy-button on the curl one-liner. |
| 5 | Pre-built Linux x86_64 binary served by hub | ✅ | `GET /dl/lesd-linux-x86_64` | Targets without Rust use this path. |
| 6 | macOS arm64 prebuilt binary served by hub | 🚧 | (manual stage) | Build it; expose at `/dl/lesd-macos-aarch64`. Not yet automated. |
| 7 | Linux aarch64 prebuilt binary | 🗓️ | — | Required for Raspberry Pi without `cargo`. |
| 8 | Persistent agent token after pair | ✅ | `~/.config/lesd/agent_token` | Re-authenticates on agent restart without a new pair. |
| 9 | Per-machine label set at pair time | ✅ | `--label` flag, `label` column in DB | Surfaced on the fleet card. |
| 10 | Manual remove-machine | 🗓️ | — | Currently rows are kept indefinitely. |
| 11 | Auto-prune machines stale > N days | 🗓️ | — | Configurable retention. |

## Authentication & authorization

| # | Feature | Status | Where | Notes |
|---|---|---|---|---|
| 12 | Loopback bypass | ✅ | `auth::is_local_or_admin` | `127.0.0.1` and `::1`. |
| 13 | Admin secret header | ✅ | `X-Admin-Secret` header on HTTP, `?secret=` on WS handshakes | Constant-time compare. |
| 14 | Bearer pair token | ✅ | `Authorization: Bearer <token>` on `/v1/pair/complete` | 10-min TTL, single-use, redeemed on success. |
| 15 | Bearer agent token | ✅ | `Authorization: Bearer <token>` on `/v1/heartbeat` and `/v1/fleet` | Long-lived. Persisted server- and agent-side. |
| 16 | Lockshell-managed admin secret | 🗓️ | — | Pull `LESD_ADMIN_SECRET` via `lockshell run`, never store in env files. |
| 17 | OAuth / device-code login (GitHub-style) | 🗓️ | — | v1. |
| 18 | Multi-user fleet (per-user permissions) | 🗓️ | — | v1; SQLite schema needs a `users` table + ACL. |

## Web UI

| # | Feature | Status | Where | Notes |
|---|---|---|---|---|
| 19 | Mobile-first dark theme | ✅ | `lesd/src/web/index.html` | Designed for iPhone Safari first. |
| 20 | URL-hash admin secret persistence | ✅ | `localStorage["lesd_admin"]` | Hash strips on first load; subsequent visits reuse it. |
| 21 | Auto-refreshing fleet view | ✅ | 5 s `setInterval` on `/v1/fleet` | Polls; no WebSocket yet for fleet updates. |
| 22 | Add-machine modal (code + curl + QR) | ✅ | `#addBtn` → `#modal` | "Copy command" uses Clipboard API. |
| 23 | Fullscreen embedded terminal | ✅ | `#termBtn` → `#term-modal` | xterm.js + addon-fit + WS to `/v1/term/local`. |
| 24 | Per-machine card → terminal of *that* machine | 🗓️ | — | Requires reverse-tunnel slice. |
| 25 | Per-machine card → VNC viewer | 🗓️ | — | noVNC viewer in modal. |
| 26 | Live agent stdout streaming | 🗓️ | — | When agent spawn ships in v1. |
| 27 | Mobile push notifications on fleet events | 💭 | — | Web Push API; only useful if hub is publicly addressable. |

## Distribution & install

| # | Feature | Status | Where | Notes |
|---|---|---|---|---|
| 28 | `install.sh` curl one-liner | ✅ | `/install.sh` route, file at repo root | Serves the script and is what the curl bootstrap fetches. |
| 29 | Detect target OS/arch | ✅ | `detect_target()` in `install.sh` | macos/linux × x86_64/aarch64. |
| 30 | Download prebuilt binary first, fall back to cargo | ✅ | `install.sh` | Cargo path used when prebuilt missing AND Rust present. |
| 31 | Print Rust install hint when both fail | ✅ | `install.sh` | Falls through to a friendly `rustup` instruction. |
| 32 | sha256 verification of downloaded binary | 🗓️ | — | Tech debt; add with the release pipeline. |
| 33 | systemd / launchd service install on agent | 🗓️ | — | Currently `lesd join` runs foreground only. |
| 34 | GitHub Releases as the binary source | 🗓️ | — | Replace `<HUB>/dl/` with release asset URLs once tags ship. |
| 35 | Homebrew formula | 🗓️ | — | `brew install lescreen-ai/tap/lesd`. |
| 36 | apt / rpm package | 💭 | — | Lower priority; cargo+install.sh covers Linux today. |
| 37 | Tauri desktop app installer | 🗓️ | — | v1. |

## Networking

| # | Feature | Status | Where | Notes |
|---|---|---|---|---|
| 38 | Bind hub to any interface (`--bind`) | ✅ | `lesd serve --bind` | Defaults to `0.0.0.0`. |
| 39 | Public URL advertised in pair one-liners (`--public-url`) | ✅ | `lesd serve --public-url` | Used to render the curl bootstrap. |
| 40 | Cloudflare Tunnel ephemeral compatibility | ✅ | `cloudflared tunnel --url http://localhost:8443` | Documented; not a code dep. |
| 41 | Tailscale Funnel compatibility | ✅ | `tailscale funnel 8443 on` | Same — runtime-only documentation. |
| 42 | TLS-on-loopback (real cert chain) | 🗓️ | — | `reqwest` accepts invalid certs in v0; v1 must require valid TLS for production hubs. |
| 43 | Self-managed reverse proxy ingress | ✅ | nginx / caddy in front of `:8443` | Already works because lesd is plain HTTP. |
| 44 | WebSocket support behind reverse proxies | ✅ | tunnels tested w/ Cloudflare | Cloudflared and Tailscale Funnel both support WS. |

## Web terminal (Phase 4 of v0)

| # | Feature | Status | Where | Notes |
|---|---|---|---|---|
| 45 | Hub-local PTY over WS | ✅ | `lesd/src/term.rs`, `/v1/term/local` | Spawns `$SHELL -il`, JSON wire protocol. |
| 46 | xterm.js renderer + addon-fit | ✅ | `lesd/src/web/index.html` | CDN-served, vanilla JS. |
| 47 | Resize sync via ResizeObserver | ✅ | `sendResize()` in web UI | Sends `{r:{cols,rows}}` JSON message. |
| 48 | Admin secret in WS query string | ✅ | `?secret=…` | Workaround for browsers that can't send WS handshake headers. |
| 49 | Remote PTY for any joined machine | 🗓️ | — | Reverse-tunnel slice. |
| 50 | Audit log of opened terminals | 🗓️ | — | Lockshell integration. |
| 51 | wterm engine swap | 🗓️ | — | When iOS Safari is verified happy with wterm WASM. |
| 52 | Voice-driven terminal | 💭 | — | Inspired by Paseo. v2. |

## Operations

| # | Feature | Status | Where | Notes |
|---|---|---|---|---|
| 53 | `lesd doctor` environment probe | ✅ | `lesd doctor` subcommand | Verifies data dir, machine ID, hostname, IP, cargo. |
| 54 | `lesd version` | ✅ | `lesd version` | Reads `CARGO_PKG_VERSION`. |
| 55 | Structured logs via `tracing` | ✅ | All modules | Configurable via `RUST_LOG`. |
| 56 | Audit log of admin actions | 🗓️ | — | Today only `tracing` lines; v1 dedicated table. |
| 57 | Backup / restore of `lesd.db` | 🗓️ | — | Document SQLite VACUUM INTO + restore path. |

## Agent ecosystem (v1+)

| # | Feature | Status | Where | Notes |
|---|---|---|---|---|
| 58 | Spawn arbitrary CLI agent on a machine | 🗓️ | — | Inspired by Multica. PTY-backed; subscribes to ring buffer. |
| 59 | Per-task `git worktree` | 🗓️ | — | Mirror of Harmonic Valley Phase 3. |
| 60 | Live diff streaming for agent worktrees | 🗓️ | — | `chokidar`-equivalent in Rust (`notify` crate). |
| 61 | Review-agent pipeline | 🗓️ | — | Multiple agents review the same worktree in parallel. |
| 62 | Token usage tracking across machines | 🗓️ | — | Aggregate per-agent token spend; show on fleet card. |
| 63 | JSONL session transcript collection | 🗓️ | — | Centralize all agent transcripts in the hub for observability. |
| 64 | Skill marketplace | 💭 | — | `/paseo-loop`-style skills, distributable. |

## Cross-platform clients (v2)

| # | Feature | Status | Where | Notes |
|---|---|---|---|---|
| 65 | iOS native app (TestFlight) | 🗓️ | — | Builds on the LeCoder MConnect codebase. |
| 66 | Android native app | 💭 | — | Lower priority. |
| 67 | macOS Tauri shell | 🗓️ | — | v1. |
| 68 | Linux Tauri shell | 🗓️ | — | v1. |
| 69 | Windows Tauri shell | 🗓️ | — | Lower priority but free with Tauri. |

---

## Cross-references

- Phase status and ordering: [ROADMAP.md](./ROADMAP.md)
- Daemon-specific docs (CLI, HTTP API): [lesd/README.md](./lesd/README.md)
- North-star v2 design: [SPEC.md](./SPEC.md)
- Background research that informs v2: [research/](./research/)

If a feature is missing here, add it. If a feature is shipped but still ✅-less, fix it. The next agent looks at this file first.
