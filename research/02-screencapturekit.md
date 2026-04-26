# ScreenCaptureKit Research for `lescreen`

Target: macOS 14/15/16 (Sonoma/Sequoia/Tahoe). Goal: remote-desktop server that captures the Mac and streams over WebRTC/QUIC with a hardware-encoded zero-copy path.

---

## 1. SCStream API surface

The framework is built around four objects:

- `SCShareableContent` — async enumeration of available displays / apps / windows.
- `SCContentFilter` — what to capture (a display, optionally minus windows; or a single window; or specific apps).
- `SCStreamConfiguration` — how to capture (resolution, pixel format, frame interval, audio, HDR, cursor).
- `SCStream` — the live session. Frames are delivered via the `SCStreamOutput` protocol method `stream(_:didOutputSampleBuffer:of:)`, which fires on a serial dispatch queue you provide.

`SCStreamConfiguration` properties relevant to us (with version notes):

| Property | macOS | Notes |
|---|---|---|
| `width`, `height` | 12.3 | Output buffer size; ScreenCaptureKit GPU-resamples if it differs from source. |
| `minimumFrameInterval: CMTime` | 12.3 | Lower bound on inter-frame time. SCK never delivers faster than real screen updates. |
| `pixelFormat: OSType` | 12.3 | `kCVPixelFormatType_32BGRA` (default), `_420YpCbCr8BiPlanarFullRange` (`'420f'`), `_420YpCbCr8BiPlanarVideoRange` (`'420v'`), `_420YpCbCr10BiPlanarFullRange` (`'x420'`) for HDR. |
| `colorSpaceName: CFString` | 12.3 | e.g. `CGColorSpace.sRGB`, `displayP3`, `itur_2100_PQ`. |
| `colorMatrix: CFString` | 13 | YCbCr matrix selection, e.g. `kCGDisplayStreamYCbCrMatrix_ITU_R_709_2`. |
| `queueDepth: Int` | 12.3 | IOSurface ring depth. Apple sample uses 5; OBS uses 8. Higher = more headroom, more VRAM. |
| `showsCursor: Bool` | 12.3 | Burns the cursor into the frame. |
| `capturesAudio` / `excludesCurrentProcessAudio` / `sampleRate` / `channelCount` | 13 | System audio. |
| `captureMicrophone` / `microphoneCaptureDeviceID` | 14.2 | Mic muxed into the same stream. |
| `captureDynamicRange: SCCaptureDynamicRange` | 14.2 | `.sdr`, `.hdrLocalDisplay`, `.hdrCanonicalDisplay`. |
| `presenterOverlayPrivacyAlertSetting` | 14 | Only meaningful with `SCContentSharingPicker`. |
| `streamName`, `sourceRect`, `destinationRect`, `scalesToFit`, `ignoreShadowsDisplay` | 14 | UX/cropping. |

### Frame rate ceiling

`minimumFrameInterval = CMTime(value: 1, timescale: 60)` caps delivery to 60 Hz. For 120 Hz screens you must set it explicitly — recent macOS releases default to 1/60 even on 120 Hz panels (regression noted by OBS in PR [#11896](https://github.com/obsproject/obs-studio/pull/11896)).

Two hard-won gotchas from the OBS PR:

1. Setting the interval to *exactly* `1 / target_fps` causes heavy frame drops because of jitter between SCK's render loop and yours.
2. Setting it absurdly low (e.g. `1 / (2 * target)`) also drops frames.

The empirical sweet spot is ~10% headroom: target 120 fps → use `CMTime(value: 1, timescale: 132)`. SCK is fundamentally reactive; if no on-screen pixel changed since the last delivery it will not synthesize a duplicate frame, so for a static desktop you'll get 0 fps until something moves. This is great for bandwidth — pair it with a duplicate-frame heartbeat in your encoder for keepalive.

### Capture-to-callback latency

No public Apple number. Anecdotal from production users: 60 fps M-series, ~5–8 ms median VBlank→`didOutputSampleBuffer`; 120 fps with 10% margin, ~3–5 ms typical / ~10 ms p99. The IOSurface arrives in VRAM — no DMA on the read side.

---

## 2. Multi-display capture

**One stream per display.** `SCContentFilter` is initialized with a single `SCDisplay` (or a single window / app set on a single display). There is no API to fan multiple displays into one stream.

Cost of N streams on Apple Silicon is small but real:

- Each stream owns its own IOSurface ring (`queueDepth` × frame size).
- The compositor pipeline is shared; CPU overhead is a few percent per extra 4K stream.
- Each stream gets its own callback queue → easy to pin to a per-display encoder.

Practical pattern for `lescreen`: enumerate `SCShareableContent.displays`, spin up one `SCStream` + one VideoToolbox session per display, present them as separate WebRTC tracks. Watch for `SCStreamDelegate.stream(_:didStopWithError:)` on display reconfiguration (display add/remove, resolution change, sleep) and rebuild the affected stream.

Known bug: virtual displays (DisplayLink / `CGVirtualDisplay`) confuse SCK's enumeration in some configs — disconnecting and reconnecting all virtual displays clears it ([Apple Forums 786829](https://developer.apple.com/forums/thread/786829)). Defensively cap and validate `SCDisplay.displayID`s.

---

## 3. Multi-window vs full-display

Three filter shapes:

```swift
// Full display, optionally minus a list of windows (e.g. our own UI)
SCContentFilter(display: d, excludingWindows: [ourWindow])

// Single window, captured even when behind others (macOS 13+)
SCContentFilter(desktopIndependentWindow: w)

// App-set: include or exclude apps wholesale on a display
SCContentFilter(display: d, including: apps, exceptingWindows: [])
```

Performance: full-display capture is the cheapest — SCK just hands you the compositor's existing IOSurface region. Single-window capture is more expensive because the compositor has to render the window into a private surface even when it's offscreen / occluded; expect ~2× the GPU cost vs full-display for the same pixel area. `excludingWindows` is essentially free on top of full-display because compositing already excludes them.

For a remote desktop server, default to the full-display filter excluding our own preview window.

---

## 4. Pixel format & GPU path (zero-copy into VideoToolbox)

The `CMSampleBuffer` SCK delivers wraps a `CVPixelBuffer` whose backing is an `IOSurface`. That IOSurface is already mappable by VideoToolbox's hardware encoder. The zero-copy contract requires:

- Same pixel format (or a format the encoder accepts directly).
- `kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder = true`.
- Pass the `CVPixelBuffer` directly to `VTCompressionSessionEncodeFrame` (no `CMSampleBufferCreateCopy`, no `vImage` round-trip).

### Format choice

| Format | Pros | Cons |
|---|---|---|
| `BGRA` (default) | Trivial preview, no color conversion | 4 bytes/pixel; encoder must do RGB→YUV internally |
| `420v` (video-range YUV) | Half the bytes; HEVC/H.264 native | Tiny range loss vs `420f` |
| `420f` (full-range YUV) | Half the bytes; full luma range | Some decoders mishandle full-range flags |
| `x420` (10-bit 4:2:0) | Required for HDR | HEVC Main10 only |

For `lescreen` the right default is **`420v` paired with HEVC** (or AV1 on M3+). SCK does the BGRA→YUV conversion in the GPU compositor for free, so you save the round-trip and feed the encoder its preferred format.

### Skeleton

```swift
import ScreenCaptureKit
import VideoToolbox

final class DisplayPipeline: NSObject, SCStreamOutput, SCStreamDelegate {
    private var stream: SCStream!
    private var session: VTCompressionSession!
    private let q = DispatchQueue(label: "lescreen.capture", qos: .userInteractive)

    func start(display: SCDisplay, excluding: [SCWindow]) async throws {
        let cfg = SCStreamConfiguration()
        cfg.width  = display.width  * Int(NSScreen.main?.backingScaleFactor ?? 2)
        cfg.height = display.height * Int(NSScreen.main?.backingScaleFactor ?? 2)
        cfg.minimumFrameInterval = CMTime(value: 1, timescale: 66)   // ~60 fps with 10% slack
        cfg.queueDepth = 6
        cfg.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        cfg.colorSpaceName = CGColorSpace.sRGB
        cfg.showsCursor = true                                       // see §7
        cfg.capturesAudio = true

        let filter = SCContentFilter(display: display, excludingWindows: excluding)
        stream = SCStream(filter: filter, configuration: cfg, delegate: self)
        try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: q)
        try stream.addStreamOutput(self, type: .audio,  sampleHandlerQueue: q)

        try makeEncoder(width: cfg.width, height: cfg.height)
        try await stream.startCapture()
    }

    private func makeEncoder(width: Int, height: Int) throws {
        let spec: [CFString: Any] = [
            kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder: true,
            kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: true,
        ]
        var s: VTCompressionSession?
        VTCompressionSessionCreate(
            allocator: nil, width: Int32(width), height: Int32(height),
            codecType: kCMVideoCodecType_HEVC,
            encoderSpecification: spec as CFDictionary,
            imageBufferAttributes: nil, compressedDataAllocator: nil,
            outputCallback: nil, refcon: nil, compressionSessionOut: &s)
        session = s!
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_ProfileLevel, value: kVTProfileLevel_HEVC_Main_AutoLevel)
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AverageBitRate, value: 12_000_000 as CFNumber)
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_MaxKeyFrameInterval, value: 240 as CFNumber)
    }

    func stream(_ s: SCStream, didOutputSampleBuffer sb: CMSampleBuffer, of type: SCStreamOutputType) {
        guard CMSampleBufferIsValid(sb) else { return }
        switch type {
        case .screen:
            guard let pb = CMSampleBufferGetImageBuffer(sb) else { return }
            let pts = CMSampleBufferGetPresentationTimeStamp(sb)
            let dur = CMSampleBufferGetDuration(sb)
            VTCompressionSessionEncodeFrame(
                session, imageBuffer: pb, presentationTimeStamp: pts, duration: dur,
                frameProperties: nil, infoFlagsOut: nil) { [weak self] _, _, encoded in
                    guard let encoded else { return }
                    self?.ship(encoded)   // hand to WebRTC/QUIC track
                }
        case .audio:
            self.shipAudio(sb)
        @unknown default: break
        }
    }
}
```

The `pb` passed to `VTCompressionSessionEncodeFrame` is the same IOSurface SCK produced. No copy, no DMA — the encoder reads directly from the compositor surface.

---

## 5. HDR + color space

`captureDynamicRange` (macOS 14.2+) wires up the whole pipeline:

- `.hdrLocalDisplay` — capture preserves the local panel's EDR headroom, ideal when the consumer is on the same machine.
- `.hdrCanonicalDisplay` — tonemapped to a canonical 1000-nit BT.2100 PQ surface, the right choice for streaming to a *different* HDR display (which is `lescreen`'s case).

For HDR you must set:

```swift
cfg.captureDynamicRange = .hdrCanonicalDisplay
cfg.pixelFormat = kCVPixelFormatType_420YpCbCr10BiPlanarFullRange   // 'x420'
cfg.colorSpaceName = CGColorSpace.itur_2100_PQ
```

Pair with HEVC Main10 (`kVTProfileLevel_HEVC_Main10_AutoLevel`) or AV1 if the host is M3+. Apple ships the convenience presets `SCStreamConfiguration.captureHDRStreamLocalDisplay` and `captureHDRStreamCanonicalDisplay`. P3 SDR is just `colorSpaceName = CGColorSpace.displayP3` with the 8-bit format. ([WWDC24 10088](https://developer.apple.com/videos/play/wwdc2024/10088/))

---

## 6. Audio

System audio (`capturesAudio = true`) is available since macOS 13 and arrives as separate `.audio` `CMSampleBuffer`s containing PCM Float32 — typically 48 kHz stereo. Set `excludesCurrentProcessAudio = true` so `lescreen`'s own UI sounds don't loop back.

Per-app audio: use a `SCContentFilter` constructed with `including:` an app set; SCK tags audio belonging to those apps and drops the rest. This works on macOS 13+.

Microphone in the same stream (`captureMicrophone`, `microphoneCaptureDeviceID`) is macOS 14.2+. It muxes the mic onto a third output type (`.microphone`) so capture and mic share a clock. Requires `NSMicrophoneUsageDescription` and a separate TCC microphone grant.

Audio latency from input to callback is roughly one buffer (~10–20 ms at 48 kHz with ~512–1024 frames per buffer). Apple does not document the exact buffer size; treat it as ~20 ms.

---

## 7. Cursor capture

`showsCursor = true` (default) burns the cursor into the captured frame at compositor time — zero extra cost, but you cannot reposition it client-side. For a remote-desktop tool you usually want `showsCursor = false` and to send cursor state as a sidechannel:

- `CGEvent.tapCreate` to observe mouse position, or
- Read `NSCursor.current.image` + a hot-spot on each change and send shape updates over a data channel.

This way the remote viewer renders a snappy local cursor at full input rate while the video can run at lower fps. There is no separate cursor-only capture stream in SCK.

---

## 8. Permission model

Screen Recording is gated by TCC under `kTCCServiceScreenCapture`. Required Info.plist key: `NSScreenCaptureUsageDescription`.

Programmatic check (still works on macOS 14/15/16):

```swift
import CoreGraphics
let granted = CGPreflightScreenCaptureAccess()        // bool, no prompt
if !granted { _ = CGRequestScreenCaptureAccess() }    // triggers system dialog, registers the app
```

`CGPreflightScreenCaptureAccess` is reportedly soft-deprecated for Sequoia (xcap issue [#160](https://github.com/nashaofu/xcap/issues/160)) but still functional; the modern alternative is to call `SCShareableContent.current` and treat any error as denied. After grant, the app must be relaunched for SCK to pick up the new TCC entry.

Recovery flow when denied:

1. Detect via `CGPreflightScreenCaptureAccess() == false` or an `SCStreamErrorDomain` -3801/-3804 from `SCShareableContent.current`.
2. Show a recovery sheet that opens System Settings directly: `NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")!)`.
3. After the user toggles, prompt to relaunch. There is no API to re-pick up TCC mid-process for SCK.

Sequoia adds **monthly re-consent prompts** unless the app holds `com.apple.developer.persistent-content-capture` (see §9).

---

## 9. Background capture (sleep, lid closed, logged out, FUS)

- **Display sleep / lid closed on charger**: SCK keeps delivering frames as long as the framebuffer exists. With external power and clamshell-open or external-display attached, capture continues. With the lid closed and no external display, the system disables the framebuffer and SCK pauses (frames stop, no error). On Apple Silicon, prevent system sleep with an `IOPMAssertion` (`kIOPMAssertionTypeNoIdleSleep`); display sleep can be prevented with `kIOPMAssertionTypePreventUserIdleDisplaySleep`.
- **Logged out / login window**: `loginwindow` runs in a separate Mach bootstrap namespace. A normal user-domain app cannot capture it. The supported path is a LaunchDaemon with `LimitLoadToSessionType = ["LoginWindow", "Aqua"]` plus the **`com.apple.developer.persistent-content-capture`** entitlement, which is gated by Apple — you request it via a form, and it's intended for VNC-style products like Apple Remote Desktop. Without that entitlement, capture stops at logout and resumes at next Aqua login.
- **Fast user switching**: when the active session switches away, SCK in the inactive session immediately stops getting frames. The same persistent-content-capture entitlement plus a daemon is the only sanctioned workaround.
- **Sequoia weekly/monthly nag**: holding `persistent-content-capture` also suppresses Sequoia's recurring "App is asking to bypass the system private window picker" prompts ([Michael Tsai 2024-08-08](https://mjtsai.com/blog/2024/08/08/sequoia-screen-recording-prompts-and-the-persistent-content-capture-entitlement/)).

For `lescreen`, the realistic v1 stance is: user-domain only, prevent idle sleep with `IOPMAssertion`, surface a clear UX when the session locks. Pursue `persistent-content-capture` for v2 once the product is in a position to apply.

---

## 10. MDM auto-grant (PPPC)

A PPPC profile shipped via MDM (Jamf, Kandji, Intune, Addigy, SimpleMDM) can pre-allow many TCC services for a signed bundle. **Screen Recording is the special case**: MDM cannot silently grant `kTCCServiceScreenCapture`. The PPPC payload can only set it to `AllowStandardUserToSetSystemService` — the standard user gets the toggle on a managed Mac, but still has to flip it.

PPPC payload essentials for `lescreen`:

```xml
<key>PayloadType</key><string>com.apple.TCC.configuration-profile-policy</string>
<key>Services</key>
<dict>
  <key>ScreenCapture</key>
  <array>
    <dict>
      <key>Identifier</key><string>com.lescreen.agent</string>
      <key>IdentifierType</key><string>bundleID</string>
      <key>CodeRequirement</key><string>identifier "com.lescreen.agent" and anchor apple generic and certificate leaf[subject.OU] = "TEAMID"</string>
      <key>Authorization</key><string>AllowStandardUserToSetSystemService</string>
      <key>StaticCode</key><false/>
    </dict>
  </array>
  <key>Accessibility</key>           <!-- if we ever inject input -->
  <array>...same shape, Authorization=Allow ... </array>
  <key>ListenEvent</key>
  <array>...for input monitoring, Authorization=Allow ... </array>
</dict>
```

Accessibility, Input Monitoring, Microphone, Camera, and Full Disk Access *can* be `Allow`-ed silently via PPPC. Only Screen Recording is locked to user consent. This is identical to Zoom's posture: their PPPC ships pre-allows for everything else and a "please toggle Screen Recording" runbook for the human.

The community-maintained reference is [`poundbangbash/community-screenrecording-pppc-profile`](https://github.com/poundbangbash/community-screenrecording-pppc-profile) — useful starting point for the signed `.mobileconfig`.

---

## Latency budget (capture → encode → transport)

Per-frame, 60 fps, 1440p, M-series Mac, intra-LAN. p50 / p99 estimates synthesized from the OBS PR, Apple Forums, and WWDC22 session 10156 timing slides.

| Stage | p50 | p99 | Notes |
|---|---|---|---|
| Compositor scanout → SCK callback | 4 ms | 10 ms | IOSurface ready, zero-copy ([WWDC22 10156](https://developer.apple.com/videos/play/wwdc2022/10156/)) |
| Our queue handoff | 0.2 ms | 1 ms | `userInteractive` serial queue |
| VideoToolbox HEVC encode (HW, RealTime) | 5 ms | 12 ms | Apple Silicon Media Engine; HEVC Main, no B-frames ([VT docs](https://developer.apple.com/documentation/videotoolbox)) |
| Packetize + WebRTC SRTP | 1 ms | 3 ms | libwebrtc cost is dominated by SRTP+pacing |
| Network LAN | 1 ms | 5 ms | Wi-Fi 6 / 1 GbE |
| Decoder + render (peer) | 6 ms | 15 ms | VT decode + display present at next vsync |
| **Glass-to-glass total** | **~17 ms** | **~46 ms** | i.e. roughly one frame at 60 Hz best case |

For 120 fps capture with HEVC, the encode stage drops to ~3 ms p50; total budget tightens to ~12 ms p50 / ~35 ms p99. Switching to **AV1** on M3+ raises encode p50 to ~7 ms but cuts bitrate ~30% — a fair trade for WAN. Over QUIC instead of WebRTC, expect transport p99 to drop ~3 ms vs WebRTC SRTP because no pacer enforces the inter-packet gap.

The two biggest win-conditions:

1. Keep the IOSurface zero-copy (no `CVPixelBufferLock*` outside the encoder).
2. `kVTCompressionPropertyKey_RealTime = true` and `AllowFrameReordering = false` — turns off look-ahead and drops encode latency by ~40%.

---

## Sources

- [WWDC22 10156](https://developer.apple.com/videos/play/wwdc2022/10156/), [WWDC22 10155](https://developer.apple.com/videos/play/wwdc2022/10155/), [WWDC23 10136](https://developer.apple.com/videos/play/wwdc2023/10136/), [WWDC24 10088](https://developer.apple.com/videos/play/wwdc2024/10088/)
- [Apple sample](https://developer.apple.com/documentation/ScreenCaptureKit/capturing-screen-content-in-macos), [SCStreamConfiguration ref](https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration)
- [Nonstrict / Sonoma](https://nonstrict.eu/blog/2023/a-look-at-screencapturekit-on-macos-sonoma/), [OBS PR #11896](https://github.com/obsproject/obs-studio/pull/11896), [fazm.ai encoding](https://fazm.ai/blog/screencapturekit-screen-recording-encoding-approach)
- [Persistent Content Capture entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.persistent-content-capture), [Michael Tsai / Sequoia](https://mjtsai.com/blog/2024/08/08/sequoia-screen-recording-prompts-and-the-persistent-content-capture-entitlement/), [Community PPPC](https://github.com/poundbangbash/community-screenrecording-pppc-profile), [xcap #160](https://github.com/nashaofu/xcap/issues/160)
