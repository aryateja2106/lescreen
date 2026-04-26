# lescreen — Open-Source Remote Desktop

## Mission
Replace VNC/RealVNC/TeamViewer/Parsec for the macOS-first developer who wants to drive their laptop from any other device (iOS, iPad, another Mac, Linux). Open source. Tailscale-native. ScreenCaptureKit on the server side. Hardware-encoded H.265/AV1 over WebRTC or QUIC. Sub-30ms motion-to-photon target on LAN, sub-80ms over Tailscale WAN.

## Why this exists
Apple's Screen Sharing emits RFB 003.889, a proprietary RFB dialect. Free RealVNC Viewer iOS handshake breaks on it on macOS Sequoia/Tahoe (2025+). The whole VNC stack is also fundamentally limited:

- No hardware video codec (RFB carries raw/zlib pixels or Tight encoding)
- No multi-display selection
- No GPU-accelerated capture (ScreenCaptureKit is 5-10× faster than CGDisplayStream)
- No audio
- TLS retrofit, not native-encrypted
- 1990s input model

Modern primitives (ScreenCaptureKit + VideoToolbox + WebRTC/QUIC) make a 10× better stack possible in <5k LOC of Rust + Swift.

## Non-negotiables
1. **Performance** — H.265/AV1 hardware-encoded, motion-to-photon target ≤30ms LAN / ≤80ms Tailscale.
2. **Cross-platform server** — macOS first (ScreenCaptureKit), Linux second (PipeWire/portals on Wayland, X11 fallback).
3. **Cross-platform client** — iOS (Swift/Metal), macOS (Swift/Metal), Linux (Rust+wgpu), Web (WASM/WebRTC) eventually.
4. **Multi-display** — server enumerates all attached displays; client picks one or pans across all.
5. **Zero-config networking** — Tailscale-native; P2P direct or DERP relay fallback.
6. **One-click setup app** — macOS app handles Screen Recording TCC grant, Accessibility grant for input, port firewall, daemon install. No terminal commands.
7. **Open source** — MIT or Apache-2.0. Public from day one.
8. **No password debacle** — auth via Tailscale identity (tsnet) or signed device certificates, not VNC passwords.

## Stack hypothesis (to validate)
- **Server**: Rust core (transport, encoder pipeline, input dispatch) + thin Swift/ObjC++ shim for ScreenCaptureKit on macOS / Rust binding for PipeWire on Linux
- **Transport**: WebRTC (data + media channels) for browser/iOS reach; QUIC fallback for native-only paths
- **Codec**: VideoToolbox (Mac) / VAAPI+NVENC (Linux) → H.265 default, AV1 where available, H.264 fallback
- **Client iOS**: Swift, Metal renderer, Network.framework, custom gesture-to-CGEvent mapping
- **Client macOS**: shared Swift core with iOS, AppKit shell
- **Client Linux**: Rust + wgpu (long-tail)
- **Setup app**: SwiftUI macOS app, signed + notarized, scripts the TCC dance + launchd plist install

## Open questions (research phase — see `research/`)
1. Is ScreenCaptureKit's `SCStream` low-latency enough at 60fps multi-display? What's the documented capture-to-callback delay?
2. Linux Wayland: PipeWire `xdg-desktop-portal-screencast` API maturity vs raw KMS DMA-BUF
3. WebRTC for desktop streaming: who's done it well? (Parsec uses custom UDP, Sunshine uses Moonlight protocol over ENet)
4. Input injection on Wayland — `libei` vs `uinput` vs compositor-specific
5. macOS Screen Recording TCC permission: can MDM/profile auto-grant for our app bundle ID?
6. Sub-80ms over Tailscale — feasible? DERP relay penalty?
7. Audio: capture via ScreenCaptureKit `SCStreamAudio`; transport sync to video; client playback latency budget
8. Existing OSS to fork vs build clean: RustDesk, Sunshine/Moonlight, Apache Guacamole, NICE-DCV — license + architecture audit

## File ownership during parallel build
- `prototypes/mac/` — macOS ScreenCaptureKit capture + VideoToolbox encode prototype (Swift/ObjC++)
- `prototypes/linux/` — Linux PipeWire capture + VAAPI encode prototype (Rust)
- `prototypes/transport/` — WebRTC data path + QUIC alternative (Rust)
- `prototypes/ios/` — iOS receiver app (Swift)
- `docs/architecture.md` — synthesis of research → architecture
- `research/*.md` — one file per research topic, agent output
