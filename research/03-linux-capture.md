# 03 — Linux Desktop Capture

Target: open-source remote-desktop server. macOS-first via ScreenCaptureKit; Linux is the
second tier. Goal — pick a primary path that "just works" on modern Wayland distros and a set
of fallbacks for X11 and game-streaming-class latency.

## TL;DR — recommended ladder

1. **Primary (Wayland + X11, all distros): xdg-desktop-portal ScreenCast → PipeWire stream
   with DMA-BUF.** Works under GNOME, KDE Plasma 6, Sway, Hyprland, Cosmic, Niri. Use a
   `RestoreToken` with `persist_mode=2` so the user only confirms once. Gives DMA-BUF FDs
   we can hand straight to VAAPI / NVENC.
2. **Fallback 1 (low-latency / HDR, NVIDIA on Wayland): KMS/DRM capture.** Same path Sunshine
   uses. Requires `cap_sys_admin` on the binary. Bypasses the compositor entirely.
3. **Fallback 2 (X11 only, NVIDIA, max throughput): NvFBC.** Driver-level capture, ~zero
   overhead, but proprietary and requires an unlocked driver (Sunshine/GSR ship a patcher).
4. **Fallback 3 (X11 last resort): XShm + XFixes for cursor.** Slow (CPU readback) but
   universal.
5. **Skip on day one:** raw wlr-screencopy / ext-image-copy, raw PipeWire without portal,
   per-compositor D-Bus APIs (Mutter ScreenCast, KWin). They're useful as optimisations
   later but each is a per-compositor branch.

The portal+PipeWire path is what OBS, gnome-remote-desktop, KRDP, and Firefox/Chromium use.
Sunshine adds KMS/NvFBC for game-streaming-grade latency.

## 1. xdg-desktop-portal ScreenCast + PipeWire

The canonical Wayland capture API. The portal runs out-of-process, prompts the user, and
hands back a PipeWire remote FD plus a node ID per selected source. Frames are delivered
as PipeWire buffers — usually `SPA_DATA_DmaBuf` on modern compositors (Mutter MR !1939
landed DMA-BUF advertising; KWin and wlroots all support it).

Key options on `SelectSources`:

- `types`: bitmask of `MONITOR (1) | WINDOW (2) | VIRTUAL (4)`.
- `multiple`: true → one PipeWire node per selected output. This is how you do
  multi-monitor — one stream each, sized + positioned in the response.
- `cursor_mode`: `Hidden | Embedded | Metadata`. Use **Metadata** so we composite the
  cursor ourselves (lower latency on movement, sharper on the wire).
- `persist_mode` (portal v4+): `0` do-not-persist, `1` while-running, `2` until-revoked.
- `restore_token`: pass back the token returned in `Start`'s response on the next session
  to skip the picker dialog. Tokens are single-use; the response gives you a fresh one
  each `Start`. Persist it to disk keyed by user.

Latency: portal handshake adds 100–300 ms once (mostly the user dialog). Steady-state
latency is whatever PipeWire + the compositor add — typically one compositor frame
(~16 ms at 60 Hz on KWin/Mutter; lower on wlroots-based compositors that copy on demand).
Multi-monitor — yes, one stream per output.

Rust crates: [`ashpd`](https://docs.rs/ashpd) (zbus wrapper, async, has a `Screencast`
helper plus a `pipewire_streams` integration), [`pipewire-rs`](https://docs.rs/pipewire)
for the actual stream consumption, [`zbus`](https://docs.rs/zbus) underneath.

### Skeleton — portal handshake

```rust
use ashpd::desktop::{
    PersistMode,
    screencast::{CursorMode, Screencast, SourceType, Streams},
};

pub struct PortalHandle {
    pub pw_fd: std::os::fd::OwnedFd,
    pub streams: Streams,
    pub restore_token: Option<String>,
}

pub async fn open_portal(restore_token: Option<&str>) -> ashpd::Result<PortalHandle> {
    let proxy = Screencast::new().await?;
    let session = proxy.create_session().await?;

    proxy
        .select_sources(
            &session,
            CursorMode::Metadata,
            SourceType::Monitor | SourceType::Window,
            /* multiple */ true,
            restore_token,
            PersistMode::ExplicitlyRevoked, // mode 2
        )
        .await?;

    let resp = proxy.start(&session, None).await?.response()?;
    let pw_fd = proxy.open_pipe_wire_remote(&session).await?;
    Ok(PortalHandle {
        pw_fd,
        restore_token: resp.restore_token().map(str::to_owned),
        streams: resp,
    })
}
```

### Skeleton — consume one PipeWire stream with DMA-BUF

```rust
use pipewire as pw;
use pw::{properties::properties, spa};

pub fn attach_stream(pw_fd: i32, node_id: u32) -> anyhow::Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoop::new(None)?;
    let context = pw::context::Context::new(&mainloop)?;
    let core = context.connect_fd(pw_fd, None)?; // FD from portal

    let stream = pw::stream::Stream::new(
        &core,
        "lescreen-capture",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )?;

    let _listener = stream
        .add_local_listener::<()>()
        .process(|stream, _| {
            let Some(mut buf) = stream.dequeue_buffer() else { return };
            let datas = buf.datas_mut();
            for d in datas {
                match d.type_() {
                    spa::buffer::DataType::DmaBuf => {
                        let fd = d.as_raw().fd; // -> hand to VAAPI/EGL/Vulkan
                        // import via vaCreateSurfaces(VASurfaceAttribDRMPRIMESurfaceDescriptor)
                        // or eglCreateImage(EGL_LINUX_DMA_BUF_EXT)
                        let _ = fd;
                    }
                    spa::buffer::DataType::MemPtr => { /* CPU fallback memcpy */ }
                    _ => {}
                }
            }
        })
        .register()?;

    let mut params = []; // build SPA_PARAM_EnumFormat with DMABUF + RGBA/BGRA
    stream.connect(
        spa::utils::Direction::Input,
        Some(node_id),
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;

    mainloop.run();
    Ok(())
}
```

Caveats:
- mmap'ing a DMABUF for CPU access is **slow** on discrete GPUs — always import into the
  encoder's GPU context.
- Some compositors negotiate `MemFd` shared memory if our format params don't list DMABUF
  modifiers correctly. List `SPA_PARAM_BUFFERS_dataType` with both bits set, and offer
  modifiers via `SPA_PARAM_VIDEO_modifier`.

## 2. PipeWire direct (skipping the portal)

Possible but not generally useful. The portal is the **only** way to get the compositor
to consent to streaming a screen on Wayland — without it, PipeWire just doesn't have a
node to attach to. A long-lived daemon (e.g., gnome-remote-desktop running under GDM)
can be wired directly into `org.gnome.Mutter.ScreenCast`, which gives you a PipeWire
node bypassing the portal dialog. For an end-user app, don't bother.

No root needed for PipeWire itself; the user's session bus is enough. `pipewire-pulse`
is unrelated (it's the audio compatibility shim).

## 3. KMS / DMA-BUF / DRM lease

Bypass the compositor and read the scanout buffer directly from `/dev/dri/cardN`. This is
how Sunshine gets HDR and minimum latency on Wayland NVIDIA. Mechanism:
`drmModeGetFB2()` → DMA-BUF FD → encode. Requires `CAP_SYS_ADMIN` (effectively root):

```
sudo setcap cap_sys_admin+p $(readlink -f $(which lescreen))
```

DRM leases (`drmModeCreateLease`) are an alternative for VR-style "give me an output"
handoffs, but compositors don't lease the user's primary output to a capture client — so
not useful here. KMS capture is the practical path. Kernel ≥ 5.15 recommended for
`drmModeGetFB2` reliability.

Latency: ≤ 1 frame; we read whatever's currently scanning out. HDR metadata is preserved
(unlike portal/NvFBC). Multi-monitor is per-CRTC.

Risks: requires elevated capability — undermines the "no root" install story; this is
strictly an opt-in "performance mode" toggle. Will not work inside an unprivileged Flatpak.

## 4. NvFBC

NVIDIA's Frame Buffer Capture. Lives in `libnvidia-fbc1.so`. Captures from the GPU
without involving GL/Vulkan, then `NvFBCToCuda` / `NvFBCToSys` / `NvFBCToGL` deliver the
buffer. Pair with NVENC and you have a fully-on-GPU pipeline.

- Officially restricted to enterprise GRID / Quadro drivers. Consumer GeForce drivers
  have it stubbed out — Sunshine and gpu-screen-recorder ship a small driver patcher
  (`nvidia-patch`) that flips the check.
- License: proprietary. We document the path; we don't redistribute the patcher.
- **X11 only.** NVIDIA explicitly says NvFBC has no native Wayland support and won't
  capture XWayland either. So on Wayland-NVIDIA, fall through to KMS.
- Latency: sub-millisecond capture. The fastest path that exists on Linux.

## 5. X11 fallback

Three pieces:
- **XShm / `XGetImage`** — copies the root window pixmap to a SHM segment. CPU readback,
  ceiling around 1080p60 before the CPU eats lunch.
- **XComposite (`XCompositeNameWindowPixmap`) + GLX/EGL `glXBindTexImageEXT`** — lets us
  texture-from-pixmap and stay on the GPU; usable up to 4K on integrated GPUs.
- **XFixes (`XFixesGetCursorImage`)** — cursor shape + position out-of-band; we composite.
- **XDamage** for "what changed" hints to skip idle frames.

Rust: [`x11rb`](https://docs.rs/x11rb) covers all four extensions cleanly.

## 6. Wayland compositor protocols (direct)

If we ever want to dodge the portal:

| Protocol | Compositors | Status |
|---|---|---|
| `zwlr_screencopy_v1` | wlroots (Sway, Hyprland, labwc, river), KWin (added) | de-facto since 2019; wl_shm + linux-dmabuf-v1 buffers; per-output |
| `ext-image-capture-source-v1` + `ext-image-copy-capture-v1` | merged upstream Wayland; KDE, wlroots, Cosmic, Niri, Sway, labwc, Hyprland | the new portable protocol; supersedes wlr-screencopy |
| `org.gnome.Mutter.ScreenCast` (D-Bus) | GNOME only | what gnome-remote-desktop talks to |
| KWin's `org.kde.KWin.ScreenShot2` | KDE only | screenshots, not streaming |

GNOME does **not** implement wlr-screencopy. So a "no portal" Wayland path forces us to
maintain at least two backends (wlr-screencopy/ext-image-copy + Mutter D-Bus). Not
worth it day one — ship portal-only, add ext-image-copy later if we need it for kiosk
deploys without a session bus.

Rust: [`wayland-client`](https://docs.rs/wayland-client),
[`wayland-protocols-wlr`](https://docs.rs/wayland-protocols-wlr),
[`smithay-client-toolkit`](https://docs.rs/smithay-client-toolkit).

## 7. Hardware encoding paths

| API | Vendor | Linux Rust | DMA-BUF in | Notes |
|---|---|---|---|---|
| **VAAPI** | Intel + AMD (mesa) | `cros-codecs`, `libva-rs`, ffmpeg via `ac-ffmpeg` | yes (`VASurfaceAttribDRMPRIMESurfaceDescriptor`) | first-class; H.264/HEVC/AV1 on recent gens |
| **NVENC** | NVIDIA | `nvidia-video-codec-rs`, ffmpeg | yes via CUDA interop | H.264/HEVC/AV1 (Ada+); lowest latency presets `p1`/`ll` |
| **AMF** | AMD | none mature; via ffmpeg `h264_amf` | partial | Linux support thin; prefer VAAPI on AMD |
| **V4L2 M2M** | Rockchip, RPi, some ARM | `v4l2-rs`, ffmpeg `h264_v4l2m2m` | yes via dmabuf import | for SBC builds |

Pipeline target: PipeWire DMA-BUF → VAAPI/NVENC GPU surface → encode → packetize. No
CPU touches the pixels. ffmpeg via `ac-ffmpeg` or direct VAAPI/NVENC calls both work; for
v1 just use ffmpeg with `-vaapi_device` / `-hwaccel cuda`.

## 8. Distro support matrix

| Distro | Wayland default | Portal backend | DMA-BUF in portal | Notes |
|---|---|---|---|---|
| **Ubuntu 24.04 LTS** | GNOME on Wayland | xdpw-gnome / xdpw-gtk | yes (Mutter !1939 in this branch) | works out of the box |
| **Fedora 40 / 41** | GNOME on Wayland | xdpw-gnome | yes | reference platform — everything works |
| **Fedora KDE 40+** | Plasma 6 Wayland | xdpw-kde | yes | Plasma 6 portal mature; multi-monitor fine |
| **Arch (current)** | user-chosen | one of: gnome / kde / hyprland / wlr | yes | Hyprland uses xdph; Sway uses xdpw with `wlr` impl |
| **Debian 12** | GNOME on Wayland | xdpw-gnome (older) | partial | older portal, persist_mode v4 may be missing → token logic must downgrade gracefully |
| **NixOS unstable** | user-chosen | depends on `xdg.portal.config` | yes | needs explicit `xdg.portal.extraPortals` config; common foot-gun |

Known broken combos to detect and warn about:
- Hyprland inside an unprivileged container — `cap_sys_admin` fails, so KMS fallback won't
  help; portal is the only path.
- Sunshine-style flatpak on Fedora atomic Wayland — broken upstream; not a concern for
  us if we ship a regular package, but a warning sign that flatpak portal sandboxing is
  brittle here.
- NVIDIA proprietary + Wayland + portal in 2024 had black-frame issues; fixed in
  555.42.x driver and Mutter 46+.

## Decision

- **v1**: portal + PipeWire DMA-BUF only. Persist `RestoreToken` per user. Encode via
  VAAPI on Intel/AMD, NVENC on NVIDIA. X11 fallback via XComposite+GLX for old machines.
- **v1.1**: KMS opt-in for users who run `setcap` and want sub-frame latency / HDR.
- **Defer**: NvFBC (proprietary patcher), raw wlr-screencopy/ext-image-copy, per-compositor
  D-Bus.

## Sources

- [XDG Desktop Portal — ScreenCast](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html)
- [PipeWire Portal Access Control](https://docs.pipewire.org/page_portal.html)
- [PipeWire DMA-BUF Sharing](https://docs.pipewire.org/page_dma_buf.html)
- [ashpd — Rust XDG portals wrapper](https://docs.rs/ashpd/latest/ashpd/desktop/screencast/index.html)
- [wlr-screencopy protocol](https://wayland.app/protocols/wlr-screencopy-unstable-v1)
- [Wayland merges new screen capture protocols (Phoronix)](https://www.phoronix.com/news/Wayland-Merges-Screen-Capture)
- [Sunshine Linux Platform Implementation (DeepWiki)](https://deepwiki.com/LizardByte/Sunshine/8.2-linux-platform-implementation)
- [Sunshine Getting Started — KMS / cap_sys_admin](https://docs.lizardbyte.dev/projects/sunshine/latest/md_docs_2getting__started.html)
- [GPU Screen Recorder (NvFBC + KMS)](https://git.dec05eba.com/gpu-screen-recorder/about/)
- [NVIDIA Capture SDK (NvFBC)](https://developer.nvidia.com/capture-sdk)
- [Mutter MR !1939 — DMA-BUF in PipeWire ScreenCast](https://gitlab.gnome.org/GNOME/mutter/-/merge_requests/1939)
- [gnome-remote-desktop](https://github.com/GNOME/gnome-remote-desktop)
- [xdg-desktop-portal-hyprland](https://wiki.hypr.land/Hypr-Ecosystem/xdg-desktop-portal-hyprland/)
- [ArchWiki — Hardware video acceleration](https://wiki.archlinux.org/title/Hardware_video_acceleration)
