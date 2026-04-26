# Transport Protocols for lescreen

Date: 2026-04-26
Scope: Low-latency desktop streaming. H.265/AV1 video + bidirectional input. Server: macOS/Linux. Client: iOS/Mac/web. Targets: ≤30ms RTT LAN, ≤80ms over Tailscale.

## TL;DR Recommendation

- **v1 primary transport: WebRTC** (DataChannel for input, RTP/SRTP over ICE for video) using `str0m` on the server. It is the only option that natively reaches iOS Safari, WKWebView, and desktop browsers without a custom client, and recent Safari 26.4 (March 2026) parity removes the historical pain points. It is what Chrome Remote Desktop ships and what Parsec's web client uses.
- **v1 native client transport: a custom UDP path on top of `quinn` QUIC datagrams (RFC 9221)** for the native macOS/iOS app. Lower latency floor than WebRTC, no SCTP head-of-line blocking, 0-RTT resumption, and cleaner integration with our own FEC/congestion logic. Same code path can talk to either WebRTC peers (via `str0m`) or QUIC peers from one Rust core.
- **v2 fallback: WebTransport (HTTP/3)** when UDP is blocked but H/3 isn't, then **TCP-tunneled QUIC** as last resort. Don't bother with raw ENet (Sunshine learned this the hard way and is migrating off it).
- **Skip for now:** MoQ (latency is 2x WebRTC in the only published apples-to-apples benchmark; relay model is wrong for P2P desktop), raw custom UDP+FEC (Parsec spent 3 years on BUD; we cannot match that ROI), rust-libp2p (wrong abstraction layer).

## The Decision Matrix

| Transport | One-way floor | iOS browser | Native iOS | Tailscale | Library | Complexity |
|---|---|---|---|---|---|---|
| WebRTC | ~5ms LAN | Yes (Safari) | Yes (WebKit) | Direct via ICE | `str0m` (sans-IO) / `webrtc-rs` | Med-High |
| QUIC datagrams | ~2ms LAN | No | Yes (custom) | Direct UDP | `quinn` | Medium |
| WebTransport | ~3ms LAN | Yes (Safari 26.4+) | Yes | Direct UDP | `wtransport` | Medium |
| ENet | ~2ms LAN | No | Custom only | Direct UDP | `rusty-enet` | Low |
| Custom UDP+FEC | <1ms LAN | No | Custom only | Direct UDP | DIY | Very High |
| MoQ | ~12ms LAN | No (immature) | No | Relay-based | `moq-rs` | High, immature |
| TCP fallback | RTT-bound | Yes | Yes | Yes | std | Low |

## Per-Transport Analysis

### 1. WebRTC

**Pros.** Universal client reach is the killer feature. Built-in SRTP encryption, mature ICE for NAT traversal, NACK + RTX + FEC primitives in libwebrtc that browsers implement. Chrome Remote Desktop runs this exact stack ("Chromoting" wraps WebRTC, with ICE/STUN/TURN selection between Direct, STUN, TURN modes).

**Cons.** SCTP DataChannel does have head-of-line blocking when ordered+reliable mode is used. Mitigation: open the input DataChannel in `unordered=true, maxRetransmits=0` mode — effectively unreliable datagrams for inputs, with sequence numbers we add ourselves. SRTP overhead is ~10 bytes/packet, negligible. ICE gathering can take 200-1500ms on cold start; trickle-ICE helps.

**Latency.** Published benchmark (arxiv 2505.22132, 2026) measured WebRTC end-to-end at 249-289ms over Wi-Fi for full remote-render pipeline including encode/decode. The transport portion is single-digit ms; the rest is encoder + jitter buffer. RoQ beat WebRTC by ~90ms in that study, but largely because of jitter buffer differences, not transport fundamentals.

**Congestion control.** GCC (Google Congestion Control, delay-based) is standard. For desktop streaming Meta's Copa and Google's SQP are documented as superior to GCC for interactive video — SQP achieved 27%/15% more high-bitrate-low-delay sessions vs Copa in Google's AR platform. We can ship GCC in v1 and swap in SQP-style logic later via `str0m`'s pluggable BWE.

**Loss recovery.** RTP NACK + RTX (selective retransmit) + ULPFEC. Standard, well-tested.

**Tailscale behavior.** This is the key question. WebRTC ICE runs *inside* the Tailscale tunnel — both peers see each other as direct LAN-routable IPs (100.x.x.x). ICE will pick the host candidate immediately, no STUN needed, no TURN fallback. Latency penalty over Tailscale = WireGuard tunnel cost only (~1-3ms typical, more if DERP-relayed when direct WireGuard fails). **WebRTC over Tailscale is essentially WebRTC over LAN.** The only failure mode is DERP relay, which Tailscale uses when direct WireGuard fails (~5-10% of connections per Tailscale's published data) — that adds the relay's geographic distance.

**Library.** `str0m` (sans-IO, no async, no Arc/Mutex, ~14k lines) is the right choice. `webrtc-rs` is a Pion-port with Tokio lock-in and async-callback-induced lock contention; community is migrating off it. New `rtc` crate (webrtc.rs 0.3.0, Jan 2026) is also sans-IO but earlier-stage. `str0m` it is.

### 2. QUIC (raw, with datagrams)

**Pros.** RFC 9221 unreliable datagrams are exactly the right primitive for video frames — no head-of-line blocking, shared crypto handshake with reliable streams (use streams for control, datagrams for video). 0-RTT resumption shaves a full RTT off reconnect. Single TLS 1.3 handshake covers everything. Pluggable congestion control. `quinn`'s default is BBR-derived — for desktop streaming we want delay-based (Copa/SQP) which we can plug in.

**Cons.** No browser-ready story without WebTransport wrapper. Datagram MTU is ~1200 bytes; we must fragment/reassemble video frames ourselves. Quinn benchmarks showed MsQuic outperforms it under loss/reordering — needs tuning (GSO/GRO, segment sizes). Default Quinn config is tuned for 100Mbps/100ms, must override for LAN-low-RTT.

**Latency.** Single-digit ms transport floor. Quinn can hit 4 Gbit/s on CPU-bound benchmarks with proper batching (100-200µs flush windows).

**Tailscale behavior.** Pure UDP inside the tunnel, no NAT traversal needed inside Tailscale (peers are routable). Direct WireGuard path = LAN-equivalent latency. Tailscale's DERP fallback is HTTPS-tunneled, which adds ~10-30ms but works.

**Library.** `quinn` is the obvious pick — actively maintained, 0.10+ has solid datagram support, used in Cloudflare's stack. Mature enough for production.

### 3. ENet

**Pros.** Battle-tested in games for 20 years. Sunshine/Moonlight uses it for the control channel (port 47999, "ENet wait interrupted" shows in their logs). Simple sequenced+reliable channels.

**Cons.** No encryption (we'd layer DTLS, doubling complexity). No browser story. Custom congestion control (sender-side bandwidth throttling). Fragmentation built-in but crude. Sunshine actually uses ENet only for the *control* channel — video goes over plain RTP-style UDP with their own Reed-Solomon FEC. So ENet is doing the easy job there, not the hard one.

**Verdict.** No reason to pick this over QUIC in 2026. QUIC gives us the same datagram primitive, plus encryption, plus reliable streams when we want them, plus 0-RTT, plus a real congestion controller. ENet is a 2005 solution.

### 4. Custom UDP + FEC (the Parsec route)

Parsec's BUD ("Better User Datagrams") is custom UDP + DTLS 1.2 + custom congestion control, built over 3 years. Their words: "we tried WebRTC, plain UDP, and others, but nothing could achieve the reliability of TCP with the latency of UDP." On LAN they add only 7ms. They do tight encoder/network co-design — packet loss feedback adjusts the encoder bitrate within ms.

**For us.** This is the theoretical optimum but the worst ROI. We get most of BUD's benefits from `quinn` + a smart congestion controller + Reed-Solomon FEC on top. Parsec's edge is the encoder-network feedback loop, which we can replicate inside the QUIC layer because we control both ends. **Don't reinvent the wheel; extend QUIC.**

### 5. MoQ (Media over QUIC)

IETF draft, Cloudflare-backed, designed for one-to-many CDN-style media. Latency benchmarks (arxiv 2505.22132): **MoQ was 90-100% slower than WebRTC for remote rendering** (432-560ms Wi-Fi, 524-538ms 5G, vs WebRTC's 234-289ms) because of its relay-based model. MoQ is solving a different problem (live streaming at scale). Wrong tool for P2P desktop streaming. Revisit in 2027 if we ever need a fan-out broadcast mode.

### 6. WebTransport (HTTP/3)

**Pros.** Browser-native QUIC datagrams. Safari 26.4 ships it (March 2026, "Baseline" status — Chromium had it for years, Apple finally caught up). Means we get the QUIC latency profile in the browser without WebRTC's complexity.

**Cons.** Server-side: `wtransport` Rust crate exists, less battle-tested than `quinn` raw. Browser API surface is still evolving. Most importantly: in Safari 26.x WebTransport is in WKWebView too, but on iOS app store reach for older iOS versions (<26.4) is zero.

**Verdict.** Excellent v2 path. For v1, WebRTC has 4+ years of iOS Safari support; WebTransport has 1 month. Use WebTransport as a *secondary* browser path once we hit 90%+ Safari 26.4 adoption (~2026 Q4 / 2027 Q1).

### 7. TCP fallback

When corporate networks block UDP entirely. Both QUIC-over-TCP-tunnel and WebRTC-over-TURN-TCP work but latency floor jumps to RTT-bound (jitter buffer must be 2-3 RTTs). Acceptable for "it works at all" mode, not for our 80ms target. Ship it for last-resort connectivity.

## Specific Investigations

### Sunshine's actual transport (2026)

NVIDIA GameStream protocol clone. Architecture per LizardByte deepwiki:
- **NVHTTP** (HTTPS) — discovery, pairing
- **RTSP** (TCP) — stream negotiation
- **Video/Audio** — UDP with Reed-Solomon FEC, AES-CBC encryption, adjustable FEC percentage based on conditions
- **Control** — UDP with ENet, AES-GCM encryption (this is where input events flow)
- **Ports** — 47984/47989 (HTTP/HTTPS), 48010 (RTSP), 47998-48000 (UDP streams), 47999 (control/ENet)

Sub-10ms total latency on LAN ethernet. They have *not* migrated off ENet, but issues like #4421 (IPv6) and ongoing latency discussions show they're hitting limits of the GameStream protocol shape. They're stuck with it because Moonlight clients depend on the wire format.

### Parsec's BUD

Custom UDP + DTLS 1.2, ~7ms LAN added latency, 97% NAT traversal success, custom congestion control with encoder feedback loop, 3-year development. Rejected WebRTC explicitly. Their browser client uses WebRTC (different code path from native).

### Chrome Remote Desktop

Pure WebRTC. Internal name "Chromoting." ICE-based with Direct/STUN/TURN selection. DTLS for control, SRTP for media. P2P negotiated via Google relay services. Confirms WebRTC is production-viable for desktop streaming at billion-user scale.

### Tailscale + WebRTC

Inside a Tailscale tailnet, peers are routable to each other via 100.x.x.x CGNAT addresses. WebRTC ICE will discover these as host candidates and use them directly — **no STUN, no TURN, no relay**. The tunnel itself is WireGuard, which Tailscale itself NAT-traverses (if WireGuard direct fails it falls back to DERP, an HTTPS relay). So:
- Best case: WireGuard direct → WebRTC sees LAN-equivalent latency (1-3ms tunnel overhead).
- Fallback: WireGuard via DERP → adds the DERP relay's geographic latency (~10-50ms typical).
- WebRTC's own TURN servers are never involved — Tailscale handles the relay layer below WebRTC.

This is ideal: we get WebRTC's universal client reach without needing to operate STUN/TURN infrastructure for users on Tailscale.

## Congestion Control Choice

For interactive desktop streaming, the priority order is: **delay sensitivity > loss tolerance > bandwidth maximization** (opposite of bulk TCP).

- **GCC** (WebRTC default): adequate, well-tested. Ship in v1.
- **BBRv2/v3**: bandwidth-optimal but builds queue during probing → bad for latency. Avoid.
- **Copa** (Meta): delay-based, ~25% better tail latency than BBR. Good fit.
- **SQP** (Google): purpose-built for interactive video, encoder-coupled. Best published results. 27%/15% more high-quality sessions vs Copa.
- **AQDC-BBR** (2026): 26% tail latency reduction vs Copa. New, untested in production.

**Plan.** Ship GCC (via str0m) and a Copa-derived controller for the QUIC path. Migrate to SQP-style encoder-coupled control in v2.

## Loss Recovery Choice

- LAN: Negligible loss; pure NACK with RTX is fine.
- Tailscale (wired): <0.1% loss typical; NACK+RTX.
- Tailscale (over Wi-Fi/cellular): up to 5% loss bursts; need FEC. Reed-Solomon at 10-20% redundancy (Sunshine's approach), tunable.
- Strategy: NACK+RTX for low-loss paths, switch to FEC when loss probe exceeds 1%. Both layers active above 3%.

## Final Architecture for v1

```
                  +---- iOS / Mac native ---- QUIC datagrams (quinn) ---+
Server (Rust) ----+                                                     +--- single encoder, single capture
                  +---- Browser / iOS Safari -- WebRTC (str0m) ---------+
```

One encode pipeline, two transport adapters. Both speak the same internal frame protocol; transport layer is responsible for packetization, FEC, congestion feedback. This gives us:

1. Best-possible latency on native (QUIC datagrams, custom CC).
2. Universal reach in browsers (WebRTC via str0m).
3. Tailscale-friendly out of the box (both protocols ride direct WireGuard cleanly).
4. A clean v2 migration path: add WebTransport as a third adapter once Safari 26.4 is >80% of users.

Estimated effort: 4-6 weeks for str0m integration, 2-3 weeks for quinn datagram path, 2 weeks for shared FEC/CC layer. Total ~2 months for both transports to MVP.

## What we explicitly are NOT doing

- Not writing a custom UDP protocol (Parsec proves the cost; we lack their data corpus).
- Not using ENet (QUIC supersedes it on every axis except code size).
- Not using MoQ (wrong topology, 2x WebRTC latency in benchmarks).
- Not running our own STUN/TURN (Tailscale handles relay; ICE host candidates suffice for non-Tailscale users on same LAN; punt true-Internet P2P to v2).

## Sources

- [Sunshine Network Streaming Architecture (LizardByte deepwiki)](https://deepwiki.com/LizardByte/Sunshine/4-core-streaming-architecture)
- [Parsec: Networking Protocol for Low Latency Game Streaming](https://parsec.app/blog/a-networking-protocol-built-for-the-lowest-latency-interactive-game-streaming-1fd5a03a6007)
- [QUIC vs WebRTC for Remote Rendering (arxiv 2505.22132, 2026)](https://arxiv.org/html/2505.22132v1)
- [RFC 9221: Unreliable Datagram Extension to QUIC](https://www.rfc-editor.org/rfc/rfc9221.html)
- [Tailscale: How NAT traversal works](https://tailscale.com/blog/how-nat-traversal-works)
- [Chrome Remote Desktop network guide](https://support.google.com/chrome/a/answer/16364503)
- [str0m sans-IO WebRTC](https://github.com/algesten/str0m)
- [quinn QUIC implementation](https://github.com/quinn-rs/quinn)
- [WebTransport baseline (Safari 26.4)](https://webrtc.ventures/2026/04/webtransport-is-now-baseline-what-it-means-for-real-time-media/)
- [Meta on Copa congestion control](https://engineering.fb.com/2019/11/17/video-engineering/copa/)
- [SQP: Congestion Control for Low-Latency Interactive Video Streaming (Google)](https://research.google/pubs/sqp-congestion-control-for-low-latency-interactive-video-streaming/)
- [AQDC-BBR (IET Communications, 2026)](https://ietresearch.onlinelibrary.wiley.com/doi/10.1049/cmu2.70141)
