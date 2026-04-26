# lescreen — Competitor & Prior-Art Survey

Scope: open-source remote desktop / pixel-streaming projects relevant to a modern VNC/RealVNC/TeamViewer replacement using ScreenCaptureKit (macOS), PipeWire (Linux), HW-encoded H.265/AV1 over WebRTC or QUIC. Latency targets: sub-30 ms LAN, sub-80 ms WAN-via-Tailscale.

Date: 2026-04-26.

---

## 1. RustDesk (`rustdesk/rustdesk`)

- License: AGPL-3.0 (viral; SaaS-hostile for proprietary forks).
- Last release: v1.4.6, March 2026 — actively maintained.
- Platforms: Win, Linux, macOS, Android, iOS, Web. Self-host or use their relay.
- Capture (macOS): `src/platform/macos.mm` uses **ScreenCaptureKit** when `majorVersion() >= 11` (gated by `CanUseNewApiForScreenCaptureCheck()`), falls back to CGDisplayStream. Permissions via `CGPreflightScreenCaptureAccess()`. Build flag: `--screencapturekit`.
- Codecs: VP8/VP9/AV1 (software, libvpx/libaom), H.264/H.265 (hardware via `hwcodec` crate — wraps NVENC/QSV/AMF/VideoToolbox through FFmpeg). Two paths: HWRAM (FFmpeg + system memory) and VRAM (direct GPU texture). Auto-codec currently prefers AV1.
- Transport: custom protobuf-over-TCP with optional UDP holepunch via their `hbbs`/`hbbr` rendezvous+relay servers. **Not WebRTC, not QUIC.** Reliability is hand-rolled.
- P2P / relay: hybrid — direct hole-punch when possible, falls back to relay.
- Right: ScreenCaptureKit already wired; full VideoToolbox H.265 path; cross-platform Rust core; Flutter UI; mature pairing UX.
- Wrong for us: **AGPL** kills any closed-source SaaS / enterprise edition; transport is proprietary TCP/UDP, not WebRTC/QUIC — so no browser client without re-architecture; codebase is large, opinionated, and tightly coupled to their `hbb` rendezvous.

## 2. Sunshine (`LizardByte/Sunshine`) + Moonlight

- License: GPL-3.0 (Sunshine). Moonlight clients: GPL-3.0.
- Last release: v2025.924, Sep 2025; 3.2k commits, very active.
- Platforms: Win 11+, Linux (Deb13/Fedora41/Ubu22.04+), macOS 14.2+, FreeBSD 14.3+. Clients: Moonlight on every platform incl. browsers, Apple TV, Steam Deck.
- Capture (macOS): **ScreenCaptureKit** (macOS 14.2+ requirement is precisely because of SCK).
- Codecs: H.264, HEVC, AV1 — all hardware. Encoders: NVENC, QSV, AMF, VAAPI, **VideoToolbox**, software fallback.
- Transport: implements NVIDIA **GameStream** wire protocol. Three streams after pairing: NVHTTP (TCP, pairing/control plane), RTSP (session setup), ENet-over-UDP (control/input), and RTP-style UDP for video/audio with FEC. Not WebRTC, not QUIC.
- P2P / relay: LAN-direct by default; WAN requires user-supplied tunnel (Tailscale, ZeroTier, port-forward). No built-in relay.
- Latency: published numbers — Parsec/Moonlight reach ~4–8 ms total LAN at 240 fps; typical setups 15–25 ms (10 ms encode + 5 ms net + 5 ms decode). LAN sub-30 ms is *easy*.
- Right: best-in-class hardware encoder coverage; battle-tested low-latency pipeline; ScreenCaptureKit done; Moonlight clients exist for every device we care about; FEC tuned for packet loss.
- Wrong for us: **GPL-3.0** (less viral than AGPL but still copyleft); built for *gaming* (one user, exclusive session, captures full display) — not multi-monitor desk sharing, not multi-session, weak input-injection on macOS (Apple sandbox), no clipboard/file-transfer/multi-cursor; protocol is GameStream, not WebRTC, so no zero-install browser client without a transcoding gateway.

## 3. Apache Guacamole (`apache/guacamole-server`)

- License: Apache-2.0 (permissive — friendly).
- Architecture: server-heavy gateway. `guacd` daemon translates RDP/VNC/SSH/Telnet into a text-based protocol over TCP:4822, consumed by an HTML5 JS client.
- Codecs: per-rectangle PNG/JPEG/WebP image tiles, plus FFmpeg `guacenc` for session recording. **No real-time H.264/H.265/AV1.**
- Transport: TCP only, custom text protocol.
- P2P: none — pure proxy/gateway.
- Right: zero-install browser client; clean Apache license; mature multi-protocol gateway.
- Wrong for us: text protocol + image tiles cannot meet sub-30 ms; no hardware video; centralized; Guacamole is a *bastion host*, we want a peer-to-peer pixel pipe. **Ignore for runtime**, but the HTML5 client UX is a useful UI reference.

## 4. NICE-DCV / Amazon DCV

- License: closed source, AWS proprietary.
- Architecture (per AWS docs): pixel-streaming protocol; H.264 (and recently AV1) with adaptive quality; transports include TCP/TLS and **QUIC-over-UDP**; AES-256 + TLS for both pixels and input; VDI session manager + connection gateway.
- Right (lessons): QUIC for lossy WAN, full pixel fidelity over geometry, end-to-end AES, session-manager separation from data plane.
- Wrong for us: closed; no usable reverse-engineering corpus exists publicly. Use as **architectural inspiration only** (QUIC + per-frame pixel + session broker pattern).

## 5. NVIDIA GameStream / Steam Remote Play

- License: closed (NVIDIA discontinued GameStream 2023; Steam Remote Play is proprietary).
- GameStream: Sunshine + Moonlight already ship a clean-room implementation (covered above). Wire format is documented in `moonlight-common-c` (C99, GPLv3) — RTP-ish UDP video + ENet control.
- Steam Remote Play: documented via the SSTIC 2023 reverse-engineering paper by Valentino Ricotta — Protobuf message framing, SDL for media, **Steam Networking Sockets (GNS-fork)** for P2P transport with TURN/STUN + custom encryption. Discovery on UDP/27036. Not full WebRTC.
- Right: P2P with NAT traversal baked in; Protobuf for control plane; clean separation of discovery/pairing/data.
- Wrong for us: closed; we'd be re-implementing from a security paper. Better to copy the *patterns* (Protobuf control + P2P + STUN/TURN) than the wire.

## 6. Parsec

- License: closed (acquired by Unity 2021).
- Protocol: **BUD** ("Better User Datagrams") — UDP with DTLS 1.2 (OpenSSL), custom congestion control tuned over 3 years, 97% NAT-traversal rate. Co-designed with their encoder/decoder for shared-state decisions on packet loss.
- Latency: 4–8 ms LAN at 240 fps; ~7 ms added on LAN ethernet.
- Right (lessons): co-designing transport with codec is the only way to hit sub-10 ms LAN; DTLS-over-UDP beats TCP-on-loss; aggressive NAT traversal is a product feature, not a nice-to-have.
- Wrong for us: closed; we cannot reuse code. **Architectural inspiration only** — and the lesson confirms QUIC (with custom congestion controller hooks) is the right modern equivalent of BUD.

## 7. MeshCentral (`Ylianst/MeshCentral`)

- License: Apache-2.0 (friendly).
- Stack: Node.js + browser; **WebRTC** for P2P, WebSocket relay fallback. `meshrelay.js`, `webrelayserver.js`, `meshdesktopmultiplex.js`.
- Platforms: Win/Linux/macOS agents.
- Capture (macOS): software framebuffer scraping in JS land — no ScreenCaptureKit, no VideoToolbox. Codec is JPEG tiles, not H.264/H.265/AV1.
- Right: WebRTC P2P with WebSocket relay is the right shape; permissive license; mature management plane (device groups, RBAC, MFA, agent autoupdate).
- Wrong for us: JS desktop capture is too slow for sub-30 ms; no hardware encode; no modern codec; the management plane is overkill for our v1.

---

## Quick Comparison Matrix

| Project        | License    | macOS Capture     | Codecs                   | Transport            | P2P  | Fits us? |
|----------------|------------|-------------------|--------------------------|----------------------|------|----------|
| RustDesk       | AGPL-3.0   | ScreenCaptureKit  | VP8/9, AV1, H.264/265 HW | Custom TCP/UDP       | Yes  | License blocker |
| Sunshine+Moonlight | GPL-3.0 | ScreenCaptureKit | H.264, HEVC, AV1 HW     | GameStream (ENet+RTP)| LAN  | Tech yes, license/scope no |
| Guacamole      | Apache-2.0 | n/a (proxies VNC) | PNG/JPEG tiles           | Text-over-TCP        | No   | No |
| NICE-DCV       | Closed     | —                 | H.264/AV1                | QUIC + TCP           | No   | Inspiration only |
| GameStream/Steam | Closed   | —                 | H.264/HEVC               | RTP+ENet / GNS       | Yes  | Inspiration only |
| Parsec         | Closed     | —                 | H.264/HEVC               | BUD (custom UDP+DTLS)| Yes  | Inspiration only |
| MeshCentral    | Apache-2.0 | JS framebuffer    | JPEG                     | WebRTC + WS          | Yes  | Architecture yes, perf no |

---

## Recommendation

**Build clean, with strategic vendoring. Do not fork RustDesk or Sunshine.**

### Why not fork
- **RustDesk** is AGPL — poison for any future closed-source SaaS / enterprise tier and any binary distribution that mixes proprietary code. Even relicensing requires every contributor's sign-off. Hard pass.
- **Sunshine** is GPL-3.0 *and* architected as a single-user gaming host with the GameStream wire protocol. Re-purposing it for desk-sharing means rewriting capture session management, input injection, multi-monitor, clipboard, and ripping out ENet/RTP for WebRTC — at which point you've kept ~10% of the code and inherited GPL.

### What to build clean (lescreen core)
1. **Capture layer**: thin Rust crates per-OS.
   - macOS: `screencapturekit-rs` (MIT, doom-fish) — already idiomatic SCK bindings.
   - Linux: `pipewire-rs` + xdg-desktop-portal `RemoteDesktop`/`ScreenCast`.
   - Windows: WGC (Windows.Graphics.Capture) for v2.
2. **Encode layer**: VideoToolbox (macOS) and VAAPI/NVENC (Linux) directly. Skip FFmpeg wrapper layers — we want zero-copy GPU textures into the encoder.
3. **Transport**: **WebRTC (via `webrtc-rs` or `str0m`, both MIT)** as primary — gets us browser clients, ICE/STUN/TURN, DTLS-SRTP, congestion control for free. **QUIC (`quinn`, Apache-2.0)** as a second profile for native-to-native where we want H.265/AV1 without WebRTC's H.264 baseline tax.
4. **Signaling/rendezvous**: small Rust service, MIT/Apache, talks Tailscale ts-net for the WAN happy path; STUN/TURN for the rest.
5. **Control plane**: Protobuf (steal the *pattern* from Steam Remote Play and Sunshine's NVHTTP separation — pairing, capability negotiation, input events on a separate reliable channel from video).

### What to vendor / learn from (hybrid touches)
- **`moonlight-common-c`** (GPL-3.0): read it, don't link it. The FEC tuning, jitter buffer, and frame-pacing logic are gold. Reimplement the patterns under our own license.
- **`hwcodec`** (RustDesk's encoder crate, MIT-licensed sub-component — verify): the FFmpeg-bridging code for VideoToolbox/NVENC is reusable IF licensed permissively. Confirm before vendoring.
- **`screencapturekit-rs`**: vendor or depend on directly (MIT).
- **Parsec/DCV blog posts**: copy the *engineering decisions* — co-design transport+codec, QUIC over TCP-on-loss, DTLS for both pixels and input.

### What to ignore
- Guacamole — wrong shape entirely (gateway, not pipe).
- MeshCentral — JS capture is a non-starter for our latency budget.
- Reverse-engineering Parsec BUD or DCV — months of work for a worse outcome than `quinn` + a custom congestion-control plugin.

### Minimum viable architecture (v0)
```
[macOS host]                                        [client: native or browser]
  ScreenCaptureKit  -->  VideoToolbox H.265/AV1
        |                       |
        +--> CMSampleBuffer --> NAL units
                                |
                                v
                       webrtc-rs (DTLS-SRTP) <==Tailscale/STUN==>  WebRTC peer
                       quinn    (QUIC+TLS1.3) <======UDP=========>  native peer
                                ^
                                |
                       protobuf control channel (input, clipboard, pairing)
```

### License posture for lescreen
Pick **Apache-2.0 or MPL-2.0** for the core. Avoid GPL/AGPL deps in the runtime path. AGPL relay/signaling can ship as an *optional* sidecar if useful, but the main daemon and client SDKs must remain permissive to keep enterprise/embedding paths open.

---

## Sources
- RustDesk: github.com/rustdesk/rustdesk; deepwiki.com/rustdesk/rustdesk/5.1, 5.3
- Sunshine: github.com/LizardByte/Sunshine; deepwiki.com/LizardByte/Sunshine/4
- Moonlight: github.com/moonlight-stream/moonlight-common-c
- Guacamole: github.com/apache/guacamole-server
- NICE-DCV: docs.aws.amazon.com/dcv/latest/adminguide/what-is-dcv.html
- Parsec: parsec.app/blog (BUD protocol post; 240 fps latency post)
- Steam Remote Play: SSTIC 2023, "Bug hunting in Steam: a journey into the Remote Play protocol", Valentino Ricotta
- MeshCentral: github.com/Ylianst/MeshCentral
