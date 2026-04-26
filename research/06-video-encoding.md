# 06 — Hardware Video Encoding for Low-Latency Desktop Streaming

**Target:** ≤8 ms encode latency at 4K60 for `lescreen`. Capture macOS/Linux desktops; deliver to iOS/Mac/web clients.

8 ms is below one frame period at 60 Hz (16.67 ms). Achievable on Apple Silicon, NVENC Ada/Blackwell, Intel Arc, and AMD RDNA3+ in their lowest-latency modes for 1080p–1440p; at native 4K60 expect 6–12 ms on the best ASICs and ~15 ms on older silicon. Plan for the full encode budget = capture wait + GPU upload + encode + bitstream copy.

---

## 1. VideoToolbox (macOS)

`VTCompressionSession` is the only sanctioned hw path. The 2021 WWDC "low-latency video encoding" session introduced an explicit low-delay mode keyed on `kVTVideoEncoderSpecification_EnableLowLatencyRateControl`. Originally H.264-only on Intel; in 2025 FFmpeg and Apple shipped HEVC low-delay support on Apple Silicon (M1+).

**Mandatory low-latency knobs:**

| Property | Value | Notes |
|---|---|---|
| `kVTVideoEncoderSpecification_EnableLowLatencyRateControl` | `kCFBooleanTrue` | Pass in `encoderSpecification` dict at create time. |
| `kVTCompressionPropertyKey_RealTime` | `true` | Hard real-time scheduling. |
| `kVTCompressionPropertyKey_AllowFrameReordering` | `false` | No B-frames; keeps DTS == PTS. |
| `kVTCompressionPropertyKey_MaxKeyFrameInterval` | `0` (or huge) | Disable periodic IDRs; force on demand. |
| `kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration` | `0` | Same, time-based. |
| `kVTCompressionPropertyKey_AverageBitRate` | required | Auto bitrate is **not** allowed in low-delay. |
| `kVTCompressionPropertyKey_DataRateLimits` | `[bytes, 1.0]` | Hard CBR cap (HRD). |
| `kVTCompressionPropertyKey_ProfileLevel` | `HEVC_Main_AutoLevel` or `H264_High_AutoLevel` | |
| `kVTCompressionPropertyKey_ConstantBitRate` | `true` (macOS 13+) | True CBR rate-control mode. |

**CBR vs VBR for screen content:** desktop traffic is bursty (idle → scroll → idle). True CBR wastes bandwidth on idle frames. Best practice: **capped VBR** via `AverageBitRate` + `DataRateLimits` (peak ~1.5× avg over 1 s window), OR low-latency CBR with `kVTCompressionPropertyKey_AllowOpenGOP=false` and rely on the LL rate controller. For 4K60 desktop start at 25 Mbps avg / 40 Mbps peak HEVC, 35/55 H.264.

**Codec choice on Apple:** H.264 and HEVC have hw encode everywhere from M1. **AV1 hw encode is not supported on any Apple Silicon through M4** — only AV1 *decode* on M3+. Use HEVC for the macOS sender.

**Forced keyframe (new client joining):** set `kVTEncodeFrameOptionKey_ForceKeyFrame=true` in the per-frame `frameProperties` dict on the next `VTCompressionSessionEncodeFrame` call. Do not recreate the session.

**Zero copy:** `ScreenCaptureKit` delivers `CMSampleBuffer` whose pixel buffer is an `IOSurface`. `VTCompressionSessionEncodeFrame` accepts the same `CVPixelBuffer` directly — encoder reads the IOSurface on the GPU side, no `memcpy`.

```swift
var session: VTCompressionSession?
let spec: [CFString: Any] = [
    kVTVideoEncoderSpecification_EnableLowLatencyRateControl: kCFBooleanTrue!,
    kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder: kCFBooleanTrue!,
]
VTCompressionSessionCreate(
    allocator: nil, width: 3840, height: 2160,
    codecType: kCMVideoCodecType_HEVC,
    encoderSpecification: spec as CFDictionary,
    imageBufferAttributes: nil, compressedDataAllocator: nil,
    outputCallback: encodedCallback, refcon: ctx, compressionSessionOut: &session)

VTSessionSetProperties(session!, propertyDictionary: [
    kVTCompressionPropertyKey_RealTime: true,
    kVTCompressionPropertyKey_AllowFrameReordering: false,
    kVTCompressionPropertyKey_ProfileLevel: kVTProfileLevel_HEVC_Main_AutoLevel,
    kVTCompressionPropertyKey_AverageBitRate: 25_000_000,
    kVTCompressionPropertyKey_DataRateLimits: [4_500_000, 1.0],
    kVTCompressionPropertyKey_MaxKeyFrameInterval: 600,
    kVTCompressionPropertyKey_ExpectedFrameRate: 60,
] as CFDictionary)

// Force IDR on client-join:
let frameProps: [CFString: Any] = [kVTEncodeFrameOptionKey_ForceKeyFrame: kCFBooleanTrue!]
VTCompressionSessionEncodeFrame(session!, imageBuffer: ioSurfacePixelBuffer,
    presentationTimeStamp: pts, duration: .invalid,
    frameProperties: frameProps as CFDictionary,
    sourceFrameRefcon: nil, infoFlagsOut: nil)
```

---

## 2. VAAPI (Linux: Intel + AMD)

`libva` exposes two encoder entrypoints: `VAEntrypointEncSlice` (full-power, higher quality) and `VAEntrypointEncSliceLP` (low-power, fixed-function). LP rules per Intel-gen: SKL–CFL support both for H.264 only; ICL/TGL/RKL support both modes for H.264/HEVC; **DG2/Arc, MTL, ARL, LNL are LP-only**. AMD VAAPI is provided by `radeonsi`/Mesa and maps to AMF/VCN underneath.

LP pros: 30–50 % lower encode latency, lower power, no preemption from 3D. LP cons: fewer rate-control modes, slightly lower BD-rate at same bitrate, no full SCC tools.

**Reference low-latency hevc_vaapi:**

```
ffmpeg -vaapi_device /dev/dri/renderD128 \
  -f kmsgrab -i - \
  -vf 'hwmap=derive_device=vaapi,format=vaapi' \
  -c:v hevc_vaapi -profile:v main -level 5.1 \
  -rc_mode CBR -b:v 25M -maxrate 25M -bufsize 4M \
  -low_power 1 -async_depth 1 \
  -g 600 -bf 0 -refs 1 \
  -idr_interval 0 -compression_level 1 \
  -f rtp_mpegts rtp://...
```

Key flags: `-low_power 1` selects LP entrypoint; `-async_depth 1` blocks queue-ahead (cuts ~1 frame); `-bf 0` no B-frames; `-bufsize` ≤ 1 frame’s bits for tight HRD. Force IDR via `force_keyframes` filter source or by re-injecting on a side channel (`av_frame->pict_type = AV_PICTURE_TYPE_I`).

Rust skeleton via `ffmpeg-next`:

```rust
let mut octx = ffmpeg::format::output(&"udp://...")?;
let codec = ffmpeg::encoder::find_by_name("hevc_vaapi").unwrap();
let mut enc = octx.add_stream(codec)?.codec().encoder().video()?;
enc.set_format(Pixel::VAAPI);
enc.set_width(3840); enc.set_height(2160);
enc.set_time_base((1, 60));
enc.set_bit_rate(25_000_000);
enc.set_max_b_frames(0);
let opts = dict! {
    "low_power" => "1", "async_depth" => "1", "rc_mode" => "CBR",
    "idr_interval" => "0", "g" => "600", "bf" => "0",
};
enc.open_with(opts)?;
```

DMA-BUF zero copy: `kmsgrab` produces a `vaapi`-tagged `AVFrame` carrying a DRM PRIME fd; `hwmap` imports it into the encoder's VA device with no CPU touch.

---

## 3. NVENC (Linux/Windows)

NVENC SDK 12/13 collapsed legacy `ll`/`llhq`/`llhp` presets into the **P1–P7** matrix paired with a **tuning_info** of `hq | ll | ull | lossless`. For lescreen: `tune=ull` + `preset=p1` + `rc=cbr` + `zerolatency=1` + `delay=0`. Ada (RTX 40) added 8th-gen NVENC with AV1; Blackwell (RTX 50) added dual NVENC and faster AV1.

**Session cap:** consumer GeForces are firmware-limited to 3 concurrent NVENC sessions (raised from 2 in Apr 2023). Workstation Quadro/RTX A-series are unlimited. Bypasses: `keylase/nvidia-patch` (Linux + Windows) NOPs the check in `libnvidia-encode.so`. Sunshine itself does **not** bypass — it advises the patch in its docs and architects a single-encoder/multi-client model so one NVENC session feeds many Moonlight peers.

**Reference settings (FFmpeg → libnvenc):**

```
ffmpeg -f x11grab -i :0 \
  -c:v hevc_nvenc -preset p1 -tune ull -profile:v main \
  -rc cbr -b:v 25M -maxrate 25M -bufsize 4M \
  -zerolatency 1 -delay 0 -no-scenecut 1 \
  -g 600 -bf 0 -rc-lookahead 0 -surfaces 4 \
  -forced-idr 1 \
  -f mpegts udp://...
```

For AV1 (Ada+): `-c:v av1_nvenc -preset p1 -tune ull`. Per NVIDIA blog, AV1 NVENC at the *low-latency quality* preset gives ~40 % bitrate saving vs H.264 at matched quality, ~15 % vs HEVC; at 4K screen content the win grows because AV1’s screen tools (palette-mode-like, intrabc) help.

Force IDR through SDK by setting `NV_ENC_PIC_PARAMS::encodePicFlags |= NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS`.

---

## 4. AMF (AMD, Linux/Windows)

AMF wraps VCN via `amdgpu-pro`/Mesa. Usage modes: `transcoding | lowlatency | ultralowlatency | webcam | highquality | lowlatencyhighquality`. RDNA3 (RX 7000) added AV1 hw encode; RDNA4 improved it.

```
ffmpeg -c:v hevc_amf -usage ultralowlatency -quality speed \
  -rc cbr -b:v 25M -maxrate 25M -bufsize 4M \
  -profile:v main -bf 0 -g 600 -header_insertion_mode idr \
  -enforce_hrd 1 -preanalysis 0 -filler_data 0 \
  ...
```

`av1_amf` accepts the same `-usage ultralowlatency`. Force IDR: `-force_key_frames` or set `AMF_VIDEO_ENCODER_FORCE_PICTURE_TYPE=IDR` on the next submit.

---

## 5. AV1 Encoding — when to prefer over HEVC

Hw AV1 encoders today: NVIDIA Ada/Blackwell, Intel Arc + Meteor Lake+, AMD RDNA3+, Apple **decode-only** through M4. Pick AV1 when:

- All clients have AV1 decode (M3+ Mac, iPhone 15 Pro+, modern Chrome/Firefox via dav1d).
- You are bandwidth-limited (~30 % less bitrate at iso-quality vs HEVC for screen content).
- You can absorb 1–3 ms more encode latency vs HEVC on the same generation.

Stick with HEVC when iOS targets predate A17 Pro, or you need the absolute-lowest encode latency on M-series Mac (HEVC stays hw, AV1 falls back to SVT-AV1 software).

Royalty-free licensing is also an operational reason to pick AV1 for browser delivery.

---

## 6. HEVC Screen Content Coding (SCC)

SCC tools — Intra Block Copy (IBC), Palette mode, Adaptive Color Transform, Adaptive Motion Vector Resolution — give 30–60 % BD-rate savings on text/UI vs Main HEVC. Reality 2025:

- **x265** has SCC via `--scc 1` (MulticoreWare patches; software only, doesn’t help our latency budget).
- **NVENC**: no SCC profile; uses Main/Main10 only. Quality on screens is still good because the encoder is tuned for low complexity.
- **VAAPI / Intel**: no SCC profile exposed.
- **VideoToolbox**: no SCC.
- **AMF**: no SCC.

Practical takeaway: AV1’s built-in screen tools (intrabc, palette) are the closest hw-accelerated equivalent. For HEVC senders, mitigate with **lower QP on flat text regions**, region-of-interest maps if the encoder supports them (NVENC `qpmap`, AMF ROI), and aggressive long-GOP with frequent on-demand IDRs.

---

## 7. Encoder Pipeline Architecture

```
[Capturer]  ──(GPU surface)──▶  [Encoder]  ──(NAL units)──▶  [Packetizer]  ──▶  [Transport]
ScreenCaptureKit   IOSurface     VTCompressionSession         RTP/QUIC          WebRTC/SRT
kmsgrab/PipeWire   DMA-BUF       hevc_vaapi/_nvenc/_amf
```

**Where copies sneak in:**

1. Capture format ≠ encoder format (e.g., BGRA → NV12). Always negotiate `kCVPixelFormatType_420YpCbCr8BiPlanarFullRange` on macOS, `DRM_FORMAT_NV12` on Linux. Use `VTPixelTransferSession` or `vpp_vaapi`/`scale_vaapi` filter to keep conversion on-GPU.
2. Software readback of bitstream: `CMBlockBuffer` on macOS is host memory — fine, the encoded NAL is small. The expensive copy is *raw frame* readback; never do it.
3. RTP packetization: split NAL units in-place; reuse a packet pool.

`CMVideoFormatDescription` carries the SPS/PPS/VPS in `extensions[kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms]`; extract with `CMVideoFormatDescriptionGetHEVCParameterSetAtIndex` for out-of-band signaling.

Linux: `v4l2_request` and `vaExportSurfaceHandle` produce dma-buf fds you hand to encoder + transport (e.g., GStreamer `vapostproc ! vah265enc` keeps it zero-copy through to `rtph265pay`).

---

## 8. Bitrate Model for Screen Content

Desktop is bursty. Three regimes:

| Scene | Frame size (HEVC, 4K) | Strategy |
|---|---|---|
| Idle, no change | <5 KB (skip-heavy) | Encoder will naturally produce tiny frames; do not pad. |
| Typing / cursor | 20–80 KB | Steady stream. |
| Scroll / video / window drag | 300–800 KB | Bursts. Need VBV headroom. |

Pure CBR forces filler bits during idle and starves during bursts → motion blur and IDR re-requests. Recommend **capped VBR** with a 1-second VBV the size of `peak_rate * 1s`, peak = 1.5–2× target. For congestion control use **GCC / Google Congestion Control** style or **SCReAM** as a feedback loop, target moves with `pacer.send_rate` from the transport. Refresh target every 200 ms; clamp slew to ±15 %/s to avoid encoder thrash.

---

## 9. Keyframe Strategy

Two reasonable policies; pick *one*, not both:

1. **On-demand IDR (recommended).** Disable periodic keyframes (`gop_size = INT_MAX`, `MaxKeyFrameInterval=600`). Send IDR only on:
   - New client connects (server-initiated).
   - RTCP **PLI** from any client (loss recovery).
   - RTCP **FIR** (RFC 5104 — used for SSRC change / new participant).
   - Detected long burst loss the NACK pipeline could not repair.
2. **Periodic IDR**, e.g., every 4 s. Simple, but wastes 5–15 % bitrate at 4K and adds jitter spikes.

Per RFC 5104, **PLI = loss-recovery, FIR = new participant**. RPSI (Reference Picture Selection Indication) lets a receiver point at a specific known-good reference; useful if you maintain a long-term reference (LTR) frame — NVENC and VideoToolbox both expose LTR APIs (`kVTCompressionPropertyKey_BaseLayerFrameRate`-adjacent on VT; `NV_ENC_PIC_FLAG_LTR_REF` on NVENC). With LTR you can recover *without* a full IDR: receiver NACKs an LTR-anchored P-frame, encoder emits a new P referring to the LTR. This is the modern low-latency pattern (used in Sunshine, Parsec, WebRTC simulcast).

---

## 10. Decoder side: iOS / Mac

`VTDecompressionSession` with `kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder=true`. HEVC hw decode is universal on Apple Silicon and on every iPhone since A9 (some 10-bit limits on older). Feed `CMSampleBuffer`s into `AVSampleBufferDisplayLayer` for an OS-managed display path, OR pull `CVPixelBuffer`s out of the decode callback and bind as `MTLTexture` via `CVMetalTextureCache` for a custom Metal renderer (lower latency, no AVFoundation queue depth). Web side: WebCodecs `VideoDecoder({codec:'hev1.1.6.L153.B0'})` → `VideoFrame` → WebGPU/Canvas.

Critical decode-side knobs: `kCVPixelBufferIOSurfacePropertiesKey` set to `[:]` so output buffers are IOSurface-backed and shareable with Metal without copy; set `kVTDecompressionPropertyKey_RealTime=true`.

---

## Concrete Encoder Settings — Quick-Pick Tables

### macOS (VideoToolbox, HEVC, 4K60)

| Property | Value |
|---|---|
| `EnableLowLatencyRateControl` | true |
| `RealTime` | true |
| `AllowFrameReordering` | false |
| `ProfileLevel` | HEVC_Main_AutoLevel |
| `AverageBitRate` | 25 Mbps |
| `DataRateLimits` | [4.5 MB, 1.0 s] |
| `MaxKeyFrameInterval` | 600 (effectively off) |
| `ExpectedFrameRate` | 60 |
| Force IDR | per-frame `ForceKeyFrame=true` |

### Linux Intel/AMD (`hevc_vaapi`, 4K60)

| Flag | Value |
|---|---|
| `-low_power` | 1 (Arc/MTL/DG2 mandatory) |
| `-async_depth` | 1 |
| `-rc_mode` | CBR |
| `-b:v / -maxrate` | 25M / 25M |
| `-bufsize` | 4M |
| `-bf` | 0 |
| `-g` | 600 |
| `-idr_interval` | 0 |
| `-refs` | 1 |
| `-compression_level` | 1 (fastest LP) |

### NVIDIA (`hevc_nvenc` / `av1_nvenc`, 4K60)

| Flag | Value |
|---|---|
| `-preset` | p1 |
| `-tune` | ull |
| `-rc` | cbr |
| `-zerolatency` | 1 |
| `-delay` | 0 |
| `-bf` | 0 |
| `-rc-lookahead` | 0 |
| `-surfaces` | 4 |
| `-no-scenecut` | 1 |
| `-forced-idr` | 1 |
| `-g` | 600 |
| Bitrate (HEVC) | 25M cap 25M, buf 4M |
| Bitrate (AV1) | 18M cap 18M, buf 3M |

### AMD (`hevc_amf` / `av1_amf`, 4K60)

| Flag | Value |
|---|---|
| `-usage` | ultralowlatency |
| `-quality` | speed |
| `-rc` | cbr |
| `-bf` | 0 |
| `-g` | 600 |
| `-header_insertion_mode` | idr |
| `-enforce_hrd` | 1 |
| `-preanalysis` | 0 |
| `-filler_data` | 0 |

---

## Recommendation for lescreen

- **macOS sender:** ScreenCaptureKit → IOSurface → `VTCompressionSession` HEVC, low-latency mode, capped-VBR, on-demand IDR, LTR refs.
- **Linux sender:** PipeWire/`kmsgrab` → DMA-BUF → `hevc_vaapi` (LP) on Intel/AMD or `hevc_nvenc`/`av1_nvenc` (p1/ull) on NVIDIA. Patch nvidia drivers when targeting consumer GPUs hosting >3 viewers per box.
- **AV1 phase 2:** enable `av1_nvenc`/`av1_amf` once iOS client is on A17 Pro+ and Mac client is M3+; gain 30 %+ bitrate at the same quality on screen content.
- **Keyframes:** disable periodic, use PLI-driven IDR + LTR-based recovery.
- **Bitrate ladder:** 1080p60 8M / 1440p60 14M / 4K60 25M (HEVC); knock 30 % off for AV1.

Sources:
- [VideoToolbox EnableLowLatencyRateControl](https://developer.apple.com/documentation/videotoolbox/kvtvideoencoderspecification_enablelowlatencyratecontrol)
- [WWDC21: Explore low-latency video encoding with VideoToolbox](https://developer.apple.com/videos/play/wwdc2021/10158/)
- [FFmpeg patch: HEVC low-latency RC on Apple Silicon](https://www.mail-archive.com/ffmpeg-devel@ffmpeg.org/msg185545.html)
- [Apple AV1 support (M3 decode, M4 iPad Pro)](https://bitmovin.com/blog/apple-av1-support/)
- [keylase/nvidia-patch (NVENC session limit removal)](https://github.com/keylase/nvidia-patch)
- [Sunshine documentation — Advanced Usage / encoder tuning](https://docs.lizardbyte.dev/projects/sunshine/v0.23.0/about/advanced_usage.html)
- [LizardByte/Sunshine GitHub](https://github.com/LizardByte/Sunshine)
- [NVENC Video Encoder API Programming Guide (SDK 13)](https://docs.nvidia.com/video-technologies/video-codec-sdk/13.0/nvenc-video-encoder-api-prog-guide/index.html)
- [Improving Video Quality with NVIDIA Video Codec SDK 12.2 for HEVC](https://developer.nvidia.com/blog/improving-video-quality-with-nvidia-video-codec-sdk-12-2-for-hevc/)
- [AV1 + Ada Lovelace bitrate gains](https://developer.nvidia.com/blog/improving-video-quality-and-performance-with-av1-and-nvidia-ada-lovelace-architecture/)
- [AMF Recommended FFmpeg Encoder Settings](https://github.com/GPUOpen-LibrariesAndSDKs/AMF/wiki/Recommended-FFmpeg-Encoder-Settings)
- [AMF Encoder Settings and Tuning in FFmpeg](https://github.com/GPUOpen-LibrariesAndSDKs/AMF/wiki/AMF-Encoder-Settings-and-Tuning-in-FFmpeg)
- [Intel VAAPI / libva entrypoints (Wikipedia)](https://en.wikipedia.org/wiki/Video_Acceleration_API)
- [Brainiarc7 FFmpeg/VAAPI low-latency gist](https://gist.github.com/Brainiarc7/4636a162ef7dc2e8c9c4c1d4ae887c0e)
- [MulticoreWare: x265 + HEVC SCC](https://multicorewareinc.com/enhancing-x265-with-hevc-screen-content-coding/)
- [HEVC SCC at Fraunhofer HHI](https://hevc.hhi.fraunhofer.de/scc)
- [PLI / FIR in WebRTC](https://bloggeek.me/webrtcglossary/pli/)
- [WebRTC media communication (NACK/PLI/FIR/RPSI)](https://webrtcforthecurious.com/docs/06-media-communication/)
- [ScreenCaptureKit / IOSurface zero copy (WWDC22)](https://developer.apple.com/videos/play/wwdc2022/10155/)
- [screencapturekit-rs crate](https://github.com/doom-fish/screencapturekit-rs)
