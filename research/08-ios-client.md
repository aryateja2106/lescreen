# 08 — iOS / iPadOS Client Architecture

`lescreen` ships an iOS/iPadOS app as the **primary** client driving a remote macOS or Linux host. iOS 17 is the deployment baseline; iOS 18 adds polish (HDR PiP, refined PointerInteraction). Below is the architecture, API selection, and Swift skeletons.

---

## 1. Video decode — VideoToolbox + Metal

**API:** `VTDecompressionSession` for H.265 (HEVC) on all iOS 17 devices and **AV1 hardware decode** on A17 Pro / M3+ (iPhone 15 Pro, iPad Pro M4, iPad Air M3). On older silicon, AV1 falls back to software (≈10× the energy of HEVC HW), so HEVC is the safe primary codec; AV1 is opportunistic.

**Pipeline:** server emits an Annex-B HEVC elementary stream → client wraps NAL units in `CMBlockBuffer`/`CMSampleBuffer` → `VTDecompressionSessionDecodeFrame(... flags: ._EnableAsynchronousDecompression | ._EnableTemporalProcessing)` → `CVPixelBuffer` (in `kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange` for HDR; 8-bit `420f` otherwise) → `CVMetalTextureCacheCreateTextureFromImage` produces zero-copy luma + chroma `MTLTexture`s → fragment shader does YCbCr→RGB → present on `MTKView`'s drawable.

**Low-latency knobs:**
- `kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder = true` (and `RequireHardwareAcceleratedVideoDecoder` to fail loud rather than fall to SW).
- `kVTDecompressionPropertyKey_RealTime = true`.
- `kVTDecompressionPropertyKey_MaximizePowerEfficiency = false` (we trade a bit of power for latency).
- Server-side: encode with reference-picture-list = previous frame only (no B-frames), periodic IDR every 2–4 s, `LowDelay` profile. Apple covers this in WWDC21 *Explore low-latency video encoding with VideoToolbox*.

**Render presentation — `CAMetalDisplayLink` (iOS 17+)**
This is the crucial 2023 addition. Compared to `CADisplayLink`, it gives the **next drawable's target presentation timestamp before you start encoding the GPU work**, lets you commit with `present(drawable, atTime:)`, and skips re-acquiring drawables when the queue is full. Apple explicitly recommends it over `CADisplayLink` for Metal frame pacing (WWDC23 *Bring your game to Mac*, frame-pacing sample). Use it; on iOS 16 fallback path, use plain `CADisplayLink` + `MTKView.preferredFramesPerSecond = 120` on ProMotion.

```swift
import VideoToolbox
import Metal
import MetalKit
import QuartzCore

final class RemoteVideoRenderer: NSObject, CAMetalDisplayLinkDelegate {
    private let device   = MTLCreateSystemDefaultDevice()!
    private let queue: MTLCommandQueue
    private let metalView: MTKView
    private var displayLink: CAMetalDisplayLink!
    private var session: VTDecompressionSession?
    private var textureCache: CVMetalTextureCache!
    private var pendingFrame: CVPixelBuffer?       // last decoded frame
    private let frameLock = os_unfair_lock_s()
    private let pipeline: MTLRenderPipelineState   // YCbCr→RGB shader

    init(view: MTKView, pipeline: MTLRenderPipelineState) {
        self.metalView = view
        self.queue = device.makeCommandQueue()!
        self.pipeline = pipeline
        super.init()
        metalView.device = device
        metalView.colorPixelFormat = .bgra8Unorm   // .rgba16Float for HDR
        metalView.framebufferOnly = true
        metalView.isPaused = true                  // we drive presentation
        metalView.enableSetNeedsDisplay = false
        CVMetalTextureCacheCreate(nil, nil, device, nil, &textureCache)

        displayLink = CAMetalDisplayLink(metalLayer: metalView.layer as! CAMetalLayer)
        displayLink.delegate = self
        displayLink.preferredFrameRateRange = .init(minimum: 60, maximum: 120, preferred: 120)
        displayLink.add(to: .main, forMode: .common)
    }

    // Called whenever the network layer hands us a parsed HEVC sample buffer.
    func decode(_ sample: CMSampleBuffer) {
        ensureSession(for: CMSampleBufferGetFormatDescription(sample)!)
        let flags: VTDecodeFrameFlags = [._EnableAsynchronousDecompression, ._EnableTemporalProcessing, ._1xRealTimePlayback]
        VTDecompressionSessionDecodeFrame(session!, sampleBuffer: sample, flags: flags,
            infoFlagsOut: nil) { [weak self] status, _, image, _, _ in
            guard status == noErr, let image else { return }
            os_unfair_lock_lock(&self!.frameLock)
            self?.pendingFrame = image
            os_unfair_lock_unlock(&self!.frameLock)
        }
    }

    // CAMetalDisplayLink delegate — fires aligned to v-sync.
    func metalDisplayLink(_ link: CAMetalDisplayLink, needsUpdate update: CAMetalDisplayLink.Update) {
        os_unfair_lock_lock(&frameLock)
        guard let pixel = pendingFrame else { os_unfair_lock_unlock(&frameLock); return }
        os_unfair_lock_unlock(&frameLock)

        let drawable = update.drawable
        let cmd = queue.makeCommandBuffer()!
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .dontCare
        pass.colorAttachments[0].storeAction = .store
        let enc = cmd.makeRenderCommandEncoder(descriptor: pass)!
        enc.setRenderPipelineState(pipeline)
        bindYCbCrTextures(from: pixel, encoder: enc)   // make luma+chroma MTLTextures via cache
        enc.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4)
        enc.endEncoding()
        cmd.present(drawable, atTime: update.targetPresentationTimestamp)
        cmd.commit()
    }

    private func ensureSession(for fd: CMFormatDescription) { /* HW-only, RealTime=true */ }
    private func bindYCbCrTextures(from p: CVPixelBuffer, encoder: MTLRenderCommandEncoder) { /* CVMetalTextureCache */ }
}
```

---

## 2. Network transport — pick **WebRTC**, leave QUIC as v2

Three candidates: `Network.framework` raw QUIC, WebRTC (Google's `WebRTC.xcframework` or LiveKit's wrapper), and Media-over-QUIC.

| Option | Pros | Cons |
|---|---|---|
| `NWConnection` QUIC | Native, no third-party, datagram-style streams, ~30% lower latency than WebRTC in 2025 remote-rendering benchmark | You build congestion-control feedback, FEC, jitter buffer, ICE/NAT yourself. No SFU support out of the box. |
| **WebRTC (`WebRTC.xcframework` or LiveKitClient)** | Battle-tested NACK/PLI/FEC/RTX, ICE/STUN/TURN built in, SFU ecosystem, sub-200 ms achievable, `RTCVideoDecoderFactory` pluggable for VT | Heavy framework (~30 MB), opinionated SDP/SCTP, AV1 RTP payload only stable in M120+ |
| Media-over-QUIC | Future-facing, MoQ + WebTransport on Safari iOS 26.4 | Spec still moving in IETF; not production-ready Q2 2026 |

**Recommendation:** ship WebRTC v1 via **LiveKitClient** (Swift package, MIT, wraps `WebRTC.xcframework`). Replace the default VP8/H.264 with HEVC via a custom `RTCVideoDecoderFactory` that vends a `VTDecompressionSession`-backed decoder. Reliable data channel for input/clipboard, unreliable for telemetry. Keep `NWConnection` QUIC behind a feature flag for the LAN/Tailscale fast path.

---

## 3. Latency-critical rendering details

- Use `CAMetalDisplayLink` (iOS 17+). It exposes `targetPresentationTimestamp`, so you can reorder/discard old decoded frames (drop > 1 frame behind real-time) before encoding GPU work.
- **ProMotion (iPad Pro, iPhone 15 Pro+):** request `preferredFrameRateRange = (60, 120, 120)`. iPhone 15 Pro display can run 120 Hz only when content actually demands it — `CAMetalDisplayLink` advertises that demand correctly.
- **Non-ProMotion (iPhone 14, base iPad, iPad Air pre-M2):** locked 60 Hz; aim for one v-sync of present-to-display latency (~16.7 ms). Use `CAMetalLayer.maximumDrawableCount = 2` to avoid triple-buffer latency penalty.
- **M-series iPad (M2/M3/M4):** decoder is dramatically faster than the display, so latency floor is dominated by network + 1 v-sync.
- Avoid `MTKView.draw()` polling — pause the view and present from the display-link delegate. Avoid `AVSampleBufferDisplayLayer` for the main view: it queues frames, adding ≥1-frame jitter we cannot control. (We **do** use it for PiP — see §7.)
- Keep `CADisableMinimumFrameDurationOnPhone = YES` in Info.plist to opt out of the 60 Hz cap on iPhones.

---

## 4. Gesture → input event mapping

We use UIKit gesture recognizers (faster signal than SwiftUI). Each emits a `RemoteInputEvent` over the WebRTC reliable data channel (binary, MessagePack-framed).

| Gesture | Recognizer | Remote event |
|---|---|---|
| Single-tap | `UITapGestureRecognizer(numberOfTouches:1)` | move + left mousedown/up |
| Two-finger tap | `UITapGestureRecognizer(numberOfTouches:2)` | right mousedown/up |
| Three-finger tap | `UITapGestureRecognizer(numberOfTouches:3)` | middle mousedown/up |
| One-finger pan | `UIPanGestureRecognizer(min:1,max:1)` | move (relative) |
| Two-finger pan | `UIPanGestureRecognizer(min:2,max:2)` | scroll wheel (Δy/Δx) |
| Pinch | `UIPinchGestureRecognizer` | Cmd-+/Cmd-− or `wl_pointer.axis_discrete` |
| Three-finger swipe up | `UISwipeGestureRecognizer(.up,3)` | macOS Mission Control (`Ctrl+Up`); Linux: super-key event |
| Three-finger swipe down | `UISwipeGestureRecognizer(.down,3)` | App Exposé (`Ctrl+Down`) |
| Three-finger swipe left/right | `UISwipeGestureRecognizer(.left/right,3)` | Switch Space (`Ctrl+←/→`) |
| Four-finger pinch in | `UIPinchGestureRecognizer(numberOfTouches:4)` | Launchpad (macOS) |
| Long-press | `UILongPressGestureRecognizer` | hold left button (drag mode) |
| Hover (Apple Pencil / trackpad) | `UIHoverGestureRecognizer` | move without buttons |

```swift
final class GestureBridge: NSObject, UIGestureRecognizerDelegate {
    let send: (RemoteInputEvent) -> Void

    func install(on view: UIView) {
        let tap1 = UITapGestureRecognizer(target: self, action: #selector(onTap1))
        let tap2 = UITapGestureRecognizer(target: self, action: #selector(onTap2))
        tap2.numberOfTouchesRequired = 2
        let tap3 = UITapGestureRecognizer(target: self, action: #selector(onTap3))
        tap3.numberOfTouchesRequired = 3
        let pan1 = UIPanGestureRecognizer(target: self, action: #selector(onPan(_:)))
        pan1.minimumNumberOfTouches = 1; pan1.maximumNumberOfTouches = 1
        let pan2 = UIPanGestureRecognizer(target: self, action: #selector(onScroll(_:)))
        pan2.minimumNumberOfTouches = 2; pan2.maximumNumberOfTouches = 2
        let swipeUp3 = UISwipeGestureRecognizer(target: self, action: #selector(onMissionControl))
        swipeUp3.direction = .up; swipeUp3.numberOfTouchesRequired = 3
        let pinch = UIPinchGestureRecognizer(target: self, action: #selector(onPinch(_:)))
        let hover = UIHoverGestureRecognizer(target: self, action: #selector(onHover(_:)))

        [tap1, tap2, tap3, pan1, pan2, swipeUp3, pinch, hover].forEach {
            $0.delegate = self
            view.addGestureRecognizer($0)
        }
    }

    @objc private func onTap1(_ g: UITapGestureRecognizer) {
        let p = g.location(in: g.view)
        send(.move(p)); send(.button(.left, .down)); send(.button(.left, .up))
    }
    @objc private func onTap2(_ g: UITapGestureRecognizer) {
        let p = g.location(in: g.view); send(.move(p)); send(.button(.right, .clickAt(p)))
    }
    @objc private func onTap3(_ g: UITapGestureRecognizer) {
        send(.button(.middle, .clickAt(g.location(in: g.view))))
    }
    @objc private func onPan(_ g: UIPanGestureRecognizer) {
        send(.moveRelative(dx: g.translation(in: g.view).x, dy: g.translation(in: g.view).y))
        g.setTranslation(.zero, in: g.view)
    }
    @objc private func onScroll(_ g: UIPanGestureRecognizer) {
        let v = g.velocity(in: g.view); send(.scroll(dx: v.x / 60, dy: v.y / 60))
    }
    @objc private func onMissionControl() { send(.shortcut(.macOSMissionControl)) }
    @objc private func onPinch(_ g: UIPinchGestureRecognizer) {
        send(.zoom(scale: Float(g.scale))); g.scale = 1
    }
    @objc private func onHover(_ g: UIHoverGestureRecognizer) {
        send(.move(g.location(in: g.view)))
    }

    func gestureRecognizer(_ a: UIGestureRecognizer,
                           shouldRecognizeSimultaneouslyWith b: UIGestureRecognizer) -> Bool { true }
}
```

The gesture catalog is configurable per-OS (macOS three-finger semantics ≠ GNOME three-finger semantics); ship a profile selector in settings.

---

## 5. Trackpad / Magic Keyboard pass-through

When the iPad is docked to a Magic Keyboard or paired with a Magic Trackpad, we want **indirect-pointer mode** to behave like a real mouse on the remote machine — no iOS-style pointer effects, no click-snap.

- Attach `UIPointerInteraction` to the video view and set the pointer style to `.hidden` so iOS doesn't render its own pointer over the stream (the remote OS draws the cursor). On iOS 17+, `UIPointerInteractionDelegate.pointerInteraction(_:styleFor:)` returns `.init(effect: nil, shape: nil)` plus `.hidden` to suppress.
- Capture motion via `UIPanGestureRecognizer` with `allowedScrollTypesMask = .all` (gives you `.indirectPointer` momentum) and inspect `UITouch.type == .indirectPointer` to distinguish trackpad from finger and route as relative motion.
- Trackpad scroll → use `UIScrollView`'s pan with `panGestureRecognizer.allowedScrollTypesMask = .continuous` or attach a dedicated `UIPanGestureRecognizer` filtered to indirect pointer.
- Hardware modifier keys arrive on `UIKey` events via the responder chain — combine modifiers with mouse events to send e.g. Cmd-click, Option-drag.
- Three/four-finger trackpad gestures on Magic Trackpad surface as **system gestures** (Mission Control, App Exposé) — they're consumed by iPadOS and never reach you. We document this limitation; users invoke equivalent shortcuts via on-screen control bar or external keyboard.

---

## 6. Multi-display rendering (server has 3 monitors)

Remote enumerates displays in the handshake (`{id, w, h, scale, primary}`). Client UI:
1. **Single-display mode** (default, lowest bandwidth): pick one monitor; show a switcher pill at the top — tap to cycle, long-press for grid picker. (Same UX Jump Desktop ships.)
2. **Pan-across-all mode**: server composites a virtual canvas of all monitors stitched horizontally (with bezel hints rendered server-side); client treats it as a single ultra-wide stream with a minimap.
3. **Per-display PiP**: monitor 1 fills the main view, monitor 2 lives in `AVPictureInPictureController` (see §7). Three monitors? Show monitor 3 in a floating UIWindow that the user can park in Slide Over. Cap to 2 active streams; the third is paused server-side.

iPadOS does not extend an app independently across an attached external display, so multi-monitor stays a within-iPad concept.

---

## 7. Picture-in-Picture for the remote video

iOS only allows PiP from `AVPlayerLayer` or `AVSampleBufferDisplayLayer`. Since our main view is `MTKView`, we maintain a **shadow** `AVSampleBufferDisplayLayer` that we feed the same decoded `CVPixelBuffer`s (cheap — same buffer, different layer) and hand to `AVPictureInPictureController(contentSource: .init(sampleBufferDisplayLayer:playbackDelegate:))`. Required: `UIBackgroundModes = audio` and category `.playback`; `AVPictureInPictureController.canStartPictureInPictureAutomaticallyFromInline = true`.

When PiP starts we keep the decoder alive but tear down the Metal pipeline; when it ends, the reverse. The playback delegate has to answer `isPlaybackPaused` honestly — for live remote desktop we always return `false` and respond to skip/seek requests as no-ops.

---

## 8. Background audio

Server captures macOS audio (BlackHole or our own AudioServerPlugIn) or Linux PipeWire and ships Opus over a WebRTC audio track. Client uses `AVAudioSession` category `.playback`, mode `.moviePlayback`, `[.mixWithOthers]`; `UIBackgroundModes = ["audio"]` in Info.plist. `preferredIOBufferDuration = 0.005` for low-latency mic, otherwise 20 ms to save power.

---

## 9. External keyboard / hardware modifier keys

- Override `UIResponder.pressesBegan/pressesEnded` and inspect `UIKey.modifierFlags` + `keyCode` for raw HID. Send keycodes as USB HID usage IDs over the data channel; server translates to its native event system (CGEvent on macOS, libei/uinput on Linux).
- Register `UIKeyCommand`s for **every** chord we want to intercept that iPadOS would otherwise eat (Cmd-Tab, Cmd-Space, Cmd-H, Cmd-Q). Set `wantsPriorityOverSystemBehavior = true` (iOS 15+). Caveats: Cmd-Tab still surfaces the iPad app switcher in Mac Catalyst; on pure iPadOS the flag works, but there are documented edge cases (QLPreviewController, Stage Manager focus). Document a "Disable iPad shortcuts" toggle in settings that pushes a giant `UIKeyCommand` list covering A–Z and digits with all modifier permutations.
- Do not fight Cmd-H/Home — it cannot be overridden and the iPad will background the app. Surface a clear UI affordance.

---

## 10. Clipboard sync

Client → remote: when a `UIPasteControl` button is tapped (iOS 16+, no permission prompt), or when `UIPasteboard.general.string` access fires (does prompt). Avoid background polling — that triggers the iOS 14 "X pasted from Y" toast on every poll.

Use `UIPasteboard.detectPatterns(for: [.url, .number, .probableWebURL])` for metadata-only checks; this **does not** trigger the prompt. Full content access requires a user gesture.

Remote → client: server pushes clipboard over the data channel; we cache it but never write silently to `UIPasteboard.general`. Surface an in-app "remote clipboard" panel + `UIPasteControl` so the user authorizes the paste.

---

## 11. File transfer

Drop **into** remote: `UIDropInteraction` on the video view; `performDrop` pulls `NSItemProvider`s via `loadFileRepresentation`, streams over a dedicated WebRTC data channel (16 KiB chunks, 256 KiB window). Remote drops to `~/Desktop/<filename>` or the cursor target (macOS via `NSDraggingInfo`).

Drop **out** of remote: iPad only (cross-app DnD is iPad-only). `UIDragInteraction` on a selection-rectangle overlay; server provides the file via `NSItemProvider`. iPhone is in-app only.

---

## 12. Battery — H.265 4K60 sustained

Field estimates (no published Apple numbers):
- **iPhone 15 Pro** 4K60 HEVC ~25 Mbps + 120 Hz display: ~3.5–4.5 W → ~3 h streaming. Stage-1 thermal throttle after ~30 min.
- **iPad Pro M2/M3/M4**: media engine barely loaded; ~5–7 W total → 7–9 h, flat thermals.
- **iPad Air M2 / iPad mini A17 Pro**: ~5 h.
- **AV1 4K60** on A17 Pro / M3+ ≈ HEVC power; below those, software AV1 ~2× draw — hard-disable AV1 below A17/M3.

Mitigations: drop to 1080p60 below 20% battery, clamp refresh range to (30, 60, 60), pause stream on `applicationWillResignActive` unless PiP active.

---

## 13. App Store review

Remote-desktop apps are allowed — Jump Desktop, Screens 5, Microsoft RD, Splashtop, Parsec, Moonlight all ship. Rules:

- **3.1.1 IAP**: iOS subscriptions must use IAP. Cross-platform accounts paid elsewhere may unlock content but you can't link out for that purchase.
- **4.7 mini-apps**: showing the user's *own* machine is fine; provisioning remote VMs we host crosses into mini-app territory and needs disclosure.
- **5.1.1 privacy**: purpose strings for clipboard/keyboard/mic; declare `UIPasteboard`/`UserDefaults`/`FileTimestamp`/`SystemBootTime` in `PrivacyInfo.xcprivacy` (required since May 2024).
- **2.5.4**: PiP + background audio entitlements must be genuinely used.
- **2.1 Performance** is the #1 rejection driver — submit demo creds + a public test server.
- Avoid: linking to web purchase for the iOS subscription; remote-streaming an iOS device's screen (different rule set).

Common rejection patterns: missing demo creds, vague purpose strings, broken PiP, ATT missing if analytics SDKs added.

---

## Sources

- [CAMetalDisplayLink — Apple Developer](https://developer.apple.com/documentation/quartzcore/cametaldisplaylink)
- [VTDecompressionSession — Apple Developer](https://developer.apple.com/documentation/VideoToolbox/VTDecompressionSession)
- [Explore low-latency video encoding with VideoToolbox — WWDC21](https://developer.apple.com/videos/play/wwdc2021/10158/)
- [Streaming Remote Rendering: QUIC vs WebRTC (arXiv 2505.22132, 2025)](https://arxiv.org/abs/2505.22132)
- [Jump Desktop — Fluid Remote Desktop hardware codecs](https://changelog.jumpdesktop.com)
- [Jump Desktop — iPad input methods](https://support.jumpdesktop.com/hc/en-us/articles/216423623-iPad-Input-methods)
- [Jump Desktop — switching remote monitors on iOS](https://support.jumpdesktop.com/hc/en-us/articles/360037987092-iOS-How-do-I-switch-between-remote-monitors-when-connecting-from-iPad-and-iPhone)
- [wantsPriorityOverSystemBehavior — Apple Developer](https://developer.apple.com/documentation/uikit/uikeycommand/3780513-wantspriorityoversystembehavior)
- [UIPointerInteraction — Apple Developer](https://developer.apple.com/documentation/uikit/uipointerinteraction)
- [AVPictureInPictureController + sampleBufferDisplayLayer](https://developer.apple.com/documentation/avkit/avpictureinpicturecontroller/contentsource/3750330-samplebufferdisplaylayer)
- [UIPasteboard privacy change (iOS 16) — Sarunw](https://sarunw.com/posts/uipasteboard-privacy-change-ios16/)
- [App Store Review Guidelines](https://developer.apple.com/app-store/review/guidelines/)
- [iPhone 15 Pro AV1 hardware decoding](https://ireplay.tv/blog/iphone-15-pro-av1-hardware-decoding-support/)
- [WebRTC iOS framework (webrtc.googlesource.com)](https://webrtc.googlesource.com/src)
- [LiveKit iOS Client SDK](https://github.com/livekit/client-sdk-swift)
