# Input Injection Research — lescreen

Scope: how the lescreen server (macOS or Linux) takes input events from a remote client (iOS/Mac) and injects them into the host OS as if a local user produced them. Covers mouse, keyboard, gestures, multi-touch, permissions, latency, and coordinate mapping.

---

## 1. macOS server-side

### 1.1 CGEvent — the supported path

`CoreGraphics` (Quartz Event Services) is the only Apple-blessed API for synthetic input.

Primary functions:
- `CGEventCreateMouseEvent(source, type, location, mouseButton)`
- `CGEventCreateKeyboardEvent(source, virtualKey, keyDown)`
- `CGEventCreateScrollWheelEvent(source, units, wheelCount, wheel1, ...)`
- `CGEventSetFlags(event, flags)` for modifiers
- `CGEventPost(tap, event)` to dispatch

Tap location:
- `kCGHIDEventTap` — lowest level, before session taps. Required to reach the login window / lock screen.
- `kCGSessionEventTap` — user-session level. Default for normal app input.
- `kCGAnnotatedSessionEventTap` — annotation only; not for injection.

Default to `kCGSessionEventTap`; use `kCGHIDEventTap` for pre-session injection (1.6).

Permission: process must be granted **Accessibility** (`kTCCServiceAccessibility`). Sandboxed apps cannot post. Unauthorized `CGEventPost` silently no-ops; trigger the prompt with `AXIsProcessTrustedWithOptions({kAXTrustedCheckOptionPrompt: true})`.

Code skeleton (Swift):

```swift
import CoreGraphics

func postMouseMove(to p: CGPoint) {
    let src = CGEventSource(stateID: .hidSystemState)
    let ev  = CGEvent(mouseEventSource: src,
                     mouseType: .mouseMoved,
                     mouseCursorPosition: p,
                     mouseButton: .left)
    ev?.post(tap: .cgSessionEventTap)
}

func postKey(_ keyCode: CGKeyCode, down: Bool, flags: CGEventFlags = []) {
    let src = CGEventSource(stateID: .hidSystemState)
    let ev  = CGEvent(keyboardEventSource: src,
                     virtualKey: keyCode,
                     keyDown: down)
    ev?.flags = flags
    ev?.post(tap: .cgSessionEventTap)
}
```

### 1.2 HIToolbox — modifiers, special keys, layout

Use `Carbon.HIToolbox` virtual keys (`kVK_ANSI_A`, `kVK_Return`, …). For non-ASCII / non-US-layout text, bypass keycodes:

```swift
let ev = CGEvent(keyboardEventSource: src, virtualKey: 0, keyDown: true)
let s: [UniChar] = Array("é".utf16)
ev?.keyboardSetUnicodeString(stringLength: s.count, unicodeString: s)
```

Critical for IME and dead keys. Modifier flags must be set on every event in a chord. Track logical modifier state server-side; reconcile every keystroke (sticky-modifier bugs are the top source of "stuck in caps").

### 1.3 Trackpad gesture synthesis — the hard part

No public API for multi-touch gesture synthesis (pinch, rotate, three-/four-finger swipe). What works:

- **`kCGEventScrollWheel` with phase fields** (`kCGScrollWheelEventScrollPhase`, `kCGScrollWheelEventMomentumPhase`, `IsContinuous`) — fully public, gives real trackpad-scroll feel with inertia.
- **Pinch / rotate / swipe** — private API. BetterTouchTool / Karabiner / Swish reverse-engineer **`MultitouchSupport.framework`** for *reading* touches, then synthesize gestures by constructing private `CGEvent` types (`NSEventTypeMagnify`=30, `Swipe`=31, `Rotate`=18) via undocumented `CGEventCreate` + raw field setters and posting normally.
- **`NSEvent` trick** — build an `NSEvent` of type `.magnify`/`.swipe`, call `.cgEvent`, post it. Still undocumented.

**Risk**: private API → App Store reject (n/a here), Apple can break per release (10.13.2 beta did, briefly). For v1, **don't synthesize gestures**; translate to public-API equivalents (1.4).

### 1.4 Multi-touch passthrough from iOS — translation strategy

| Option | Pros | Cons |
|---|---|---|
| **A. 1:1 raw passthrough** | Natural full-area touch | Needs private API on macOS; risk |
| **B. Translate to mouse + scroll + chord** | Public API, ships today | Lossy (pinch → ⌘±) |

V1: **B**, with a wire `InputEvent` enum so v2 can swap in private-API touch (macOS) or libei touch (Linux) without protocol change.

Mapping:
- 1-finger drag → move; 1-finger tap → left-click; long-press → right-click
- 2-finger tap → right-click; 2-finger pan → scroll (with phase `.began/.changed/.ended`)
- 2-finger pinch → ⌘+/⌘- (or ctrl+scroll, which Safari/Preview accept as zoom)
- 3-finger swipe up → Mission Control (ctrl+up); horizontal → Spaces (ctrl+←/→)

### 1.5 Permission auto-grant via MDM/PPPC

`kTCCServiceAccessibility` **can** be auto-granted by an MDM PPPC profile (Camera/Mic cannot). PPPC keys the binary by `CodeRequirement` (DR string) + bundle ID. Same playbook as `kTCCServiceScreenCapture`, which we already need. One MDM push covers both.

Standalone installs: first-run wizard deep-links via `x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility`.

### 1.6 Login window / lock screen injection

`kCGHIDEventTap` posting works pre-login **only** from a `LaunchDaemon` running as root with system-level Accessibility:
- Pre-login (loginwindow): root daemon + Accessibility can drive the login UI. Used by Jump, Screens, Splashtop. Daemon binary must be in the PPPC profile.
- Lock screen (logged in, locked): same path; user-session LaunchAgent is suspended.
- FileVault pre-boot: **impossible** (no CG). Needs MDM "Erase and unlock" or Bluetooth keyboard.

Architecture: split `lescreen-helper` (root LaunchDaemon, holds Accessibility, owns HID tap) and `lescreen-app` (LaunchAgent, GUI, network, capture), bridged by XPC. Mirrors what the working products do; required for lock-screen support.

---

## 2. Linux server-side

### 2.1 uinput — universal floor

`/dev/uinput` is kernel-level: declare a virtual device, write `input_event` structs, kernel injects into the input subsystem. Every display server (X11, all Wayland compositors, console) receives them as real-device events.

Pros: works everywhere (X11, GNOME/KDE Wayland, sway, Hyprland, headless, console); sub-ms kernel latency; stable ABI.

Cons:
- Needs write access to `/dev/uinput`; default is root only. udev rule:
  ```
  KERNEL=="uinput", SUBSYSTEM=="misc", OPTIONS+="static_node=uinput", TAG+="uaccess"
  ```
  `uaccess` covers the active console user. For a no-user-logged-in daemon, use a `lescreen` group + `MODE="0660", GROUP="lescreen"`.
- Modifier/key-group desync under Wayland (Solaar #2294, #2872). Prefer EI/portal path for keys; reserve uinput as fallback.
- Always use `libevdev_uinput_create_from_device(LIBEVDEV_UINPUT_OPEN_MANAGED)`; store the resulting `/dev/input/eventN` under a stable symlink name.

Code skeleton (C, libevdev):

```c
struct libevdev *dev = libevdev_new();
libevdev_set_name(dev, "lescreen virtual mouse");
libevdev_enable_event_type(dev, EV_KEY);
libevdev_enable_event_code(dev, EV_KEY, BTN_LEFT, NULL);
libevdev_enable_event_code(dev, EV_KEY, BTN_RIGHT, NULL);
libevdev_enable_event_type(dev, EV_REL);
libevdev_enable_event_code(dev, EV_REL, REL_X, NULL);
libevdev_enable_event_code(dev, EV_REL, REL_Y, NULL);
libevdev_enable_event_code(dev, EV_REL, REL_WHEEL_HI_RES, NULL);

struct libevdev_uinput *uidev;
libevdev_uinput_create_from_device(dev, LIBEVDEV_UINPUT_OPEN_MANAGED, &uidev);

// move + click
libevdev_uinput_write_event(uidev, EV_REL, REL_X, dx);
libevdev_uinput_write_event(uidev, EV_REL, REL_Y, dy);
libevdev_uinput_write_event(uidev, EV_KEY, BTN_LEFT, 1);
libevdev_uinput_write_event(uidev, EV_SYN, SYN_REPORT, 0);
```

This is essentially what Sunshine does in `src/input.cpp` (LizardByte/Sunshine).

### 2.2 libei + libeis — Wayland-native path

UNIX-socket protocol between EI *sender* (us) and EIS *implementation* (compositor — Mutter ≥45, KWin ≥6). Compositor injects into its own pipeline, so events route to the focused surface correctly even for Snap/Flatpak. Used by GNOME Remote Desktop, RustDesk, Solaar.

Handshake:
1. DBus → `org.freedesktop.portal.RemoteDesktop`: `CreateSession` → `SelectDevices(KEYBOARD|POINTER|TOUCHSCREEN)` → `Start` (user clicks Allow; persistable via restore token).
2. `ConnectToEIS` returns a Unix fd.
3. `ei_setup_backend_fd(ctx, fd)`, pump `ei_dispatch`.
4. After `EI_EVENT_DEVICE_ADDED`, call `ei_device_pointer_motion`, `_keyboard_key`, `_touch_down`, etc.

Pros: portal-gated, sandbox-correct, no root, supports touchscreen (iPad multi-touch passthrough).
Cons: needs GNOME 45+ / Plasma 6+; user must Allow once; API still maturing.

Code skeleton (C):

```c
struct ei *ei = ei_new_sender(NULL);
ei_setup_backend_fd(ei, fd_from_portal);
ei_configure_name(ei, "lescreen");

while (running) {
    ei_dispatch(ei);
    struct ei_event *e;
    while ((e = ei_get_event(ei))) {
        switch (ei_event_get_type(e)) {
            case EI_EVENT_DEVICE_ADDED:
                /* cache pointer/keyboard/touch device handles */
                break;
            /* … */
        }
        ei_event_unref(e);
    }
    /* ... when client sends an event ... */
    ei_device_pointer_motion(ptr_dev, dx, dy);
    ei_device_frame(ptr_dev, now_us());
}
```

`liboeffis` automates the portal dance and hands back the fd.

### 2.3 XTest — X11 only, simple, legacy

`XTestFakeKeyEvent`, `XTestFakeButtonEvent`, `XTestFakeMotionEvent`. One-liner per event. Posts to whatever has focus (no per-window targeting). Useless on Wayland. Keep it as the X11 fallback when the EI path is unavailable.

### 2.4 Focused-window edge cases

- **uinput**: events go through the kernel → compositor → focused surface. Always correct, including Snap/Flatpak.
- **libei**: compositor routes by focus — correct for sandboxed apps.
- **XTest**: routes by X focus only; sandboxed Snap/Flatpak with their own confinement may not see events (Wayland-on-X11 bridging).
- IME: under fcitx/ibus, typing keysyms via `ei_device_keyboard_key` works; uinput keycodes work; XTest keysym is broken when modifier groups are in use. Always prefer the compositor-aware path for IME.

### 2.5 Recommended Linux strategy

Detection order at startup:
1. If session is Wayland and `org.freedesktop.portal.RemoteDesktop` is reachable → **libei via portal**. This is the production path.
2. Else if `$DISPLAY` is set → **XTest**. Legacy X11.
3. Else (or always, as a second virtual device) → **uinput**. Headless servers, console, lock screen, GDM greeter.

Ship all three; runtime-pick.

---

## 3. Cross-cutting

### 3.1 Latency budget

Target: **client event → OS dispatch ≤ 5 ms** server-side (network excluded).

- macOS CGEvent: ~50–200 µs/event on Apple Silicon.
- Linux uinput: sub-ms (kernel-direct).
- libei: ~1–2 ms (extra socket hop to compositor).

Risks: don't batch motion (every delay is felt); `TCP_NODELAY` + immediate post; lock-free SPSC ring net→input thread; cache one `CGEventSource` per sender on macOS.

### 3.2 Coordinate space mapping

Server: 3840×2160 logical (5120×2880 retina). Client: iPhone 1170×2532, iPad 2048×2732.

- **Absolute** (tap-to-position): client sends normalized `(x,y) ∈ [0,1]²` + monitor id; server multiplies by target monitor's pixels. Hides HiDPI/multi-monitor from client.
- **Relative** (trackpad, pointer locked): client sends `(dx,dy)` in client points; server applies sensitivity + system acceleration (server knows the DPI/accel setting).
- **Scroll**: send both lines and pixels; server picks per platform (macOS = continuous + phase; Linux uinput = `REL_WHEEL_HI_RES`).

```
{ "kind": "pointer.absolute", "monitor": 0, "x": 0.512, "y": 0.337 }
{ "kind": "pointer.delta",    "dx": 14.3, "dy": -2.1 }
```

### 3.3 Modifier-key state machines

Three traps:
1. **Stuck modifiers** on disconnect. Fix: client sends a modifier-mask heartbeat every N seconds; server releases any modifier the client says is up.
2. **Dead keys / IME**: never translate keycap→keycode on the client. Send raw key plus a text-commit message. macOS uses `keyboardSetUnicodeString`; Linux uses libei keysyms.
3. **Caps Lock divergence**: macOS = state-bit on flags; Linux = sticky press. Track separately.

Server state machine `{shift, ctrl, alt, meta, capsLock, fn} × {up, down}`; diff against client state every message and synthesize make/break.

---

## 4. License & risk summary

| Component | License | Risk |
|---|---|---|
| CGEvent (macOS public) | Apple SDK | None |
| MultitouchSupport / private gesture events | Private API | Apple can break per-release; no App Store; works in notarized direct-distribution apps. Defer to v2. |
| libei / liboeffis | MIT | None |
| libevdev / uinput | LGPL-2.1 (libevdev), kernel ABI | LGPL — link dynamically, ship source on request. Trivial. |
| XTest (libXtst) | MIT-style | None |
| Sunshine source (reference only — do not vendor) | GPL-3.0 | Read for ideas; do not copy. |
| BetterTouchTool / Karabiner | proprietary / closed | Reverse-engineering reference only; don't redistribute their code. |

---

## 5. Recommended v1 implementation plan

1. **Wire protocol**: define `InputEvent` enum (pointer.delta, pointer.absolute, button, scroll, key, text, gesture-hint) decoupled from any platform.
2. **macOS server**: split into LaunchAgent (network, capture) + LaunchDaemon (input injection) communicating via XPC. Use CGEvent for all input. Use `keyboardSetUnicodeString` for IME-safe text. Translate iPad multi-touch to scroll/⌘±/ctrl-arrow per the table in 1.4.
3. **Linux server**: ship libei (Wayland + portal) + uinput (fallback) + XTest (X11 fallback); auto-detect.
4. **Permissions**: ship MDM PPPC payload templates for Accessibility + Screen Capture. Standalone first-run wizard deep-links into Settings.
5. **Lock-screen**: macOS via root daemon + HID tap; Linux via uinput.
6. **Telemetry**: log per-event injection latency to a ring buffer; surface p99 in dev builds.
7. **Defer**: trackpad-gesture private API on macOS (v2), Wayland touchscreen passthrough via libei (v1.5 once portal API is stable across distros).

---

## Sources

- [CGEvent — Apple Developer](https://developer.apple.com/documentation/coregraphics/cgevent)
- [CGEvent.tapCreate — Apple Developer](https://developer.apple.com/documentation/coregraphics/cgevent/tapcreate(tap:place:options:eventsofinterest:callback:userinfo:))
- [CGEventCreateScrollWheelEvent — Apple Developer](https://developer.apple.com/documentation/coregraphics/cgeventcreatescrollwheelevent)
- [NSEvent.momentumPhase — Apple Developer](https://developer.apple.com/documentation/appkit/nsevent/1525439-momentumphase)
- [Handling Trackpad Events — Apple Archive](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/EventOverview/HandlingTouchEvents/HandlingTouchEvents.html)
- [Touching Apple's Private Multitouch Framework — Ryan Hanson](https://medium.com/ryan-hanson/touching-apples-private-multitouch-framework-64f87611cfc9)
- [PPPC payload — Apple deployment guide](https://support.apple.com/guide/deployment/privacy-preferences-policy-control-payload-dep38df53c2a/web)
- [PPPC for Standard Users — Addigy](https://support.addigy.com/hc/en-us/articles/4403549601043-Privacy-Preferences-Policy-Control-PPPC-for-Standard-Users)
- [Customizing Login and Logout — Apple Archive](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CustomLogin.html)
- [libei — EI client API](https://libinput.pages.freedesktop.org/libei/api/group__libei.html)
- [libei — EIS server API](https://libinput.pages.freedesktop.org/libei/api/group__libeis.html)
- [libei — protocol overview](https://libinput.pages.freedesktop.org/libei/index.html)
- [liboeffis — RemoteDesktop portal wrapper](https://libinput.pages.freedesktop.org/libei/api/group__liboeffis.html)
- [XDG RemoteDesktop portal docs](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html)
- [RustDesk — input emulation on Wayland via libei](https://github.com/rustdesk/rustdesk/discussions/4515)
- [GNOME 45 — libei adoption (Phoronix)](https://www.phoronix.com/news/GNOME-45-rc)
- [Sunshine input system — DeepWiki](https://deepwiki.com/LizardByte/Sunshine/7-input-system)
- [Sunshine src/input.cpp](https://github.com/LizardByte/Sunshine/blob/master/src/input.cpp)
- [Sunshine setup — udev rule for /dev/uinput](https://docs.lizardbyte.dev/projects/sunshine/v0.22.1/about/setup.html)
- [Solaar Wayland uinput rule discussion](https://github.com/pwr-Solaar/Solaar/issues/2294)
- [XTestFakeKeyEvent — man page](https://linux.die.net/man/3/xtestfakekeyevent)
- [XTEST extension library — X.Org](https://www.x.org/releases/X11R7.7/doc/libXtst/xtestlib.html)
