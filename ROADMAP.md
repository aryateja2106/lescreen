# LeScreen Roadmap

This is the source of truth for what is built, what is in flight, and what is queued. Update on every merged slice — see [AGENTS.md](./AGENTS.md) for the contract.

Legend:
- ✅ **Done** — shipped on `main`, with commit shortsha.
- 🚧 **In progress** — actively being worked. One item at a time, ideally.
- 🗓️ **Planned** — scoped, not started.
- 💭 **Speculative** — has interest but not yet committed.

Last refreshed: 2026-05-07

---

## v0 — Fleet daemon foundation

The thinnest possible end-to-end loop: phone → hub → join machine → fleet view → web terminal of the hub. Throwaway-able; v1 hardens.

### Done

- ✅ `lesd` Cargo workspace + crate scaffold (`1683f3b`)
- ✅ Pair flow: code generation, install one-liner, ASCII QR for terminal (`355a136`)
- ✅ Heartbeat → fleet API → mobile-first web UI (`8950a18`)
- ✅ Integration test: pair → complete → heartbeat → fleet roundtrip (`c8fd001`)
- ✅ `lesd/README.md` + `install.sh` bootstrap script (`2956347`)
- ✅ Cross-machine pair flow validated against a real DataFlow Linux VM (manual smoke)
- ✅ Scannable SVG QR code (replaces ASCII), served as `image/svg+xml` (`a3eea39`)
- ✅ `/dl/{name}` route serves prebuilt agent binaries from `<data_dir>/binaries/` (`a3eea39`)
- ✅ `install.sh` falls back to `/dl/` when `cargo` is missing on the target (`a3eea39`)
- ✅ Linux x86_64 musl static-pie binary (cross-compiled via Docker / clux/muslrust)
- ✅ Hub-local web terminal: xterm.js + WebSocket + portable-pty PTY (`a3eea39`)
- ✅ `.omc/` agent runtime state gitignored (`1be9781`)
- ✅ Public GitHub repo + `main` default branch (`aryateja2106/lescreen`)
- ✅ Top-level documentation (README, AGENTS.md, ROADMAP.md, FEATURES.md)

### In progress

- 🚧 *(nothing in flight — pick the top of the Planned list when starting)*

### Planned

- 🗓️ **Remote terminal for any fleet machine** — agent ↔ hub control WebSocket + multiplexed PTY streams. Phone opens terminal of DataFlow VM, not just hub Mac. Estimated 3–5 hours of work.
- 🗓️ **VNC desktop tab** — noVNC viewer in the fleet card detail. Reuses the WebSocket multiplex from the remote-terminal slice. ~3 hours.
- 🗓️ **Lockshell-managed credentials** — replace any in-process secret storage with `lockshell register`/`lockshell run`. Audit trail lands in lockshell's audit log. ~1 day.
- 🗓️ **Pretty `/pair` page** — QR encodes `<HUB>/pair?token=…&label=…` instead of the raw curl one-liner; phone scanners get an HTML page with copy-button + deep links. ~30 min.
- 🗓️ **`lesd join` as a systemd / launchd service** — survive reboot without a foreground tmux session. Generate unit files in `install.sh`. ~1 hour.
- 🗓️ **Cloudflare Tunnel integration in install** — `install.sh` can optionally provision a named tunnel via `cloudflared service install` so non-Tailscale agents are reachable for back-channel use. ~2 hours.

---

## v1 — Productized fleet command center

Move from "demo runs" to "ship to non-technical users." Tauri shell, Stripe billing, exe.dev VM provisioning, GitHub-style auth.

### Planned

- 🗓️ **Tauri desktop shell** — replace the raw axum web UI with a Tauri app that bundles `lesd serve` and a richer frontend. Same JS as the web UI; single binary distribution.
- 🗓️ **Linux remote provisioning wizard** — analogue of Harmonic Valley's Phase 6 macOS wizard, for Ubuntu/Debian targets: `adduser`, `openssh-server`, `tigervnc`, `gnome-session` (light), `systemd vncserver@:1.service`, ufw rules.
- 🗓️ **GitHub-style auth** — paired flows, browser-device-auth (HTTPS-style) and SSH-key paste (SSH-style). Mirrors `gh auth login`.
- 🗓️ **Linux Spotlight equivalent** — `kupfer` / `albert` / `rofi` plugin for agent-driven app launching on provisioned VMs. Bound to `Super+Space`.
- 🗓️ **One-tap "spawn coding VM"** — provision an exe.dev VM, install lesd + agent harness + selected coding CLI, register on the fleet, return a connection card. Requires exe.dev reseller agreement.
- 🗓️ **Stripe billing surface** — Solo / Pro / Team tiers; soft-cap enforcement based on exe.dev pool slot consumption.
- 🗓️ **Skills sub-system** — adopt patterns like Paseo's `/paseo-handoff`, `/paseo-loop`, `/paseo-committee` and Multica's reusable-skill registry. v1 ships a small starter set.

---

## v2 — 10× remote desktop stack

The mission stated in [SPEC.md](./SPEC.md): replace VNC with ScreenCaptureKit + WebRTC at sub-30 ms LAN latency.

### Planned

- 🗓️ **ScreenCaptureKit capture path** (Mac) — `prototypes/mac/` Swift/ObjC++ shim, hardware-encoded H.265 via VideoToolbox.
- 🗓️ **PipeWire capture path** (Linux Wayland) — `prototypes/linux/`, VAAPI/NVENC encode.
- 🗓️ **WebRTC transport** — `webrtc-rs`, replace the v1 noVNC bridge with peer connections.
- 🗓️ **Multi-display support** — server enumerates displays, client picks or pans.
- 🗓️ **iOS native client** — SwiftUI shell, Metal renderer, WebRTC.xcframework. App Store + TestFlight.
- 🗓️ **Audio capture** — `SCStreamAudio` on Mac, sync to video.
- 🗓️ **Setup app for macOS** — handles Screen Recording TCC, Accessibility, port firewall, daemon install.

The 10 research reports under `research/` cover the technical investigation behind each item.

---

## Tooling — cross-cutting concerns

These don't belong to a single phase but show up repeatedly.

### Planned

- 🗓️ **CI on GitHub Actions** — clippy + test + cross-compile check on every PR. Cache `target/`. Block merges on red.
- 🗓️ **Release pipeline** — tag `v0.1.0` → cross-compile binaries for macOS arm64 + Linux x86_64 + Linux aarch64 → publish to GitHub Releases → `install.sh` downloads from the release asset URL instead of `/dl/`.
- 🗓️ **wterm migration** — swap xterm.js for `@wterm/dom` from [vercel-labs/wterm](https://github.com/vercel-labs/wterm) once their iOS Safari story is proven. Performance + bundle size win.
- 🗓️ **Telemetry opt-in** — anonymous fleet-size + heartbeat-error histogram, sent only with explicit user consent.
- 🗓️ **Dashboard polish** — desktop-grade fleet view (column sort, filter, badge legend) for non-phone use.

### 💭 Speculative

- 💭 **Mac→Mac high-performance protocol** — re-use Apple's "High Performance" extensions for Mac↔Mac fleet hops. Spec is undocumented; reverse-engineering effort budget unclear.
- 💭 **Web shell sandbox** — running `@wterm/just-bash` as a fallback when no real machine is available. More demo than product.
- 💭 **Multica/Paseo bridge** — interop layer so users with existing Multica or Paseo runtimes can register them as lesd-fleet machines. License-blocked unless those projects relax.

---

## Tech debt

A running list of things known to be wrong but not blocking. Address opportunistically when an adjacent slice is open.

- `lesd/src/server.rs` `_types_marker` is a stub left from the brief; remove on the next server-routing change.
- `reqwest::Client::builder().danger_accept_invalid_certs(true)` in `lesd/src/main.rs cmd_pair`. v0 self-signed accept; v1 must require valid TLS.
- The QR PNG width is fixed at `min_dimensions(320, 320)`. iPhone Safari scales to layout width, but high-DPI Android may want a larger source. Parameterize when needed.
- `install.sh` does not verify a sha256 of the downloaded binary. Add when `/dl/` releases are tagged.
- Heartbeat interval is hard-coded at 30 s. Make configurable per-machine.
- `Self_send` was a draft helper that briefly survived in `term.rs`; confirm clean before next refactor.

---

## How to use this file

When you (human or agent) finish a slice:

1. Move the item from **In progress** or **Planned** to **Done**, with the commit shortsha.
2. Add follow-ups to **Planned** if the work surfaced new scope.
3. Append regrets to **Tech debt** if you cut a corner you intend to revisit.
4. Update [FEATURES.md](./FEATURES.md) so the capability matrix stays in sync.

If the item you're working on isn't in this file, **stop and add it before coding**. Untracked work becomes invisible to the next agent.
