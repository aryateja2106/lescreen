# LeScreen

> Fleet command center for AI coding agents and remote machines. Phone-accessible. Self-hosted. Lightweight.

[![Branch](https://img.shields.io/badge/branch-main-blue)](https://github.com/aryateja2106/lescreen)
[![License](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-green)](#license)
[![Status](https://img.shields.io/badge/status-v0%20alpha-orange)](./ROADMAP.md)

LeScreen lets you connect any machine you own — your Mac, a Raspberry Pi, a hackathon VM, a friend's spare desktop — into a single fleet that you control from any browser, including your phone. Agents installed on each machine register with a hub, heartbeat continuously, and accept work. The phone-friendly web UI gives you fleet health, an embedded terminal, and (next) live screen sharing — without forcing every node onto Tailscale.

The long-term mission ([SPEC.md](./SPEC.md)) is a 10× better remote-desktop stack built on ScreenCaptureKit + WebRTC. The short-term v0 ([ROADMAP.md](./ROADMAP.md)) is the agent fleet daemon — `lesd` — that proves the loop end-to-end on real hardware.

## Status — v0 alpha (2026-05)

| Capability | State |
|---|---|
| Hub HTTP API + mobile-first web UI | ✅ shipped |
| Agent pair → heartbeat → fleet view | ✅ shipped |
| Public exposure via Cloudflare Tunnel | ✅ documented |
| Pre-built Linux binary download (no Rust on target) | ✅ shipped |
| Scannable SVG QR for pairing | ✅ shipped |
| In-browser terminal of the hub via WebSocket PTY | ✅ shipped |
| Remote terminal of *any* fleet machine | 🚧 next slice |
| VNC desktop tab in fleet | 🚧 planned |
| Lockshell-managed credentials | 🚧 planned |
| ScreenCaptureKit + WebRTC pipeline | 🗓️ v2 |
| iOS native app | 🗓️ v2 |

See [ROADMAP.md](./ROADMAP.md) and [FEATURES.md](./FEATURES.md) for the full breakdown.

## Quick start

You need Rust 1.83+ on the **hub** machine. Target machines can use the pre-built binary path (no Rust required).

```bash
# clone + build
git clone https://github.com/aryateja2106/lescreen
cd lescreen
cargo build --release -p lesd

# run the hub
./target/release/lesd serve --admin-secret hunter2

# open http://127.0.0.1:8443/ in a browser
```

To pair another machine onto the fleet:

```bash
LESD_ADMIN_SECRET=hunter2 ./target/release/lesd pair --label "Raspberry Pi"
# copy the printed curl one-liner, paste on the target machine
```

For phone access without Tailscale on every node, expose the hub via Cloudflare Tunnel:

```bash
brew install cloudflared
cloudflared tunnel --url http://localhost:8443
# point lesd at the *.trycloudflare.com URL via --public-url
```

Full guide: [lesd/README.md](./lesd/README.md).

## Architecture

```
                phone / iPad / laptop browser
                            │
                  http(s) over tailnet OR
                  cloudflared public tunnel
                            │
                ┌───────────▼───────────┐
                │    lesd  (hub mode)   │
                │  axum + sqlite + ws   │
                └─┬───────────┬─────────┘
                  │           │
            heartbeat    /v1/term/local (PTY)
                  │           │
        ┌─────────▼─┐  ┌──────▼──────┐
        │ lesd  Pi  │  │ lesd  VM-N  │
        │ join mode │  │ join mode   │
        └───────────┘  └─────────────┘
```

The hub runs anywhere. Agents dial outbound to the hub, so non-Tailscale machines (friends' machines, university VMs, hackathon environments) can join without inbound exposure.

## Repository layout

```
lescreen/
├── lesd/                   # the daemon (hub + agent in one binary)
│   ├── src/                # rust crate
│   ├── tests/              # integration tests
│   └── README.md           # daemon-specific guide
├── docs/                   # design docs and notes
├── prototypes/             # early experiments (mac, linux, ios, transport)
├── research/               # 10 parallel research reports (read these first)
├── install.sh              # bootstrap script served by the hub
├── SPEC.md                 # north-star v2 spec (ScreenCaptureKit, WebRTC)
├── ROADMAP.md              # phase status, what's done, what's next
├── FEATURES.md             # capability matrix
├── AGENTS.md               # contract for AI agents working on this repo
└── README.md               # you are here
```

## Documentation map

- **New here?** Read this README, then [FEATURES.md](./FEATURES.md).
- **Building a feature?** [ROADMAP.md](./ROADMAP.md) tells you what's next; [AGENTS.md](./AGENTS.md) tells you how to work in the repo.
- **Operating the daemon?** [lesd/README.md](./lesd/README.md).
- **Curious about v2?** [SPEC.md](./SPEC.md) plus the 10 reports in [research/](./research/).

## Contributing

LeScreen is an actively evolving v0. PRs welcome on:

- Documented gaps in [ROADMAP.md](./ROADMAP.md)
- Bugs filed against the live integration loop (DataFlow → hub on phone)
- Cross-platform packaging for `lesd` (Tauri shell, deb/rpm, Homebrew)

Before opening a PR:

```bash
cargo clippy --all-targets -- -D warnings
cargo test -p lesd
```

Both must be green. Conventional Commits required (`feat(lesd): …`, `fix(server): …`, etc).

## License

Dual-licensed under MIT or Apache-2.0 at your option.
