# Apple RFB Forensics: Why RFB 003.889 Rejects Standard Clients on Sequoia/Tahoe

**Date:** 2026-04-26 · **Project:** lescreen
**Question:** Why does `screensharingd` (`RFB 003.889`/5900) reject RealVNC Viewer iOS on Sequoia/Tahoe with "incompatible protocol version", when Sonoma worked?

---

## 1. RFB 003.889 vs. standard 003.008

Apple's Screen Sharing service does not speak the IETF-standardized RFB 3.8 (RFC 6143). It announces itself as `RFB 003.889` — major version 3, minor 889. The wire format diverges in two material ways:

1. **Non-RFC security types.** After the version handshake, a standards-compliant server offers types from the IETF/IANA registry: `1` (None), `2` (VNC Authentication), `5/6` (RA2/RA2ne), `16` (Tight), `18` (TLS), `19` (VeNCrypt). Apple's `screensharingd` instead advertises types **30, 33, 35, 36** — the IANA range assigned to Apple. Confirmed in the wild by an Apple Developer Forum thread, Greenbone scanner output, and the nmap `vnc.lua` library, which encodes `MAC_OSX_SECTYPE_30 = "Apple Remote Desktop"` and `MAC_OSX_SECTYPE_35 = "Mac OS X security type"` ([nmap vnc.lua](https://github.com/nmap/nmap/blob/master/nselib/vnc.lua)).

2. **Endianness violation in `SecurityResult`.** Greenbone reverse-engineering (Aug 2024) found that on `RFB 003.889` the `SecurityResult` integer is sent **little-endian**, contradicting RFC 6143 which mandates big-endian for every multi-byte field. This breaks generic libraries that don't special-case Apple ([Greenbone forum](https://forum.greenbone.net/t/vnc-brute-force-false-positives-on-macos/17455)).

The actual auth flow under security type 30 ("Apple Remote Desktop" / "ARD") is a **Diffie-Hellman + AES-128-ECB** handshake, **not** the RFC-standard 16-byte DES challenge of type 2:

> Server sends generator (2 bytes) and key length (2 bytes), then prime modulus and server public key (each `keylen` bytes). Client performs DH, derives an AES-128 key from `MD5(shared_secret)`, encrypts a 128-byte blob (username || password, each null-padded to 64 bytes) in AES-128-ECB, and returns ciphertext + client public key. ([nmap vnc.lua `login_ard`](https://github.com/nmap/nmap/blob/master/nselib/vnc.lua))

Sometimes called "dhAES" informally; it is the *only* path Apple's stock UI exposes for "Remote Management". There is no `tightvnc`-style extension negotiation; Apple uses RFB as a transport for its own auth + framebuffer extensions ("appleAuth"), not as a multi-vendor protocol.

A client implementing only types 1, 2, 16, 19 (standard for mobile viewers) sees `[30, 33, 35, 36]` — empty intersection — and bails with "incompatible protocol version". The version string isn't the real problem; the **security-type intersection is empty**.

## 2. What Sequoia (macOS 15) actually changed

Three concrete regressions hit between Sonoma (14) and Sequoia (15) — none of them fix-by-config:

1. **Weekly screen-recording re-consent.** Sequoia introduced a TCC change requiring every app holding `kTCCServiceScreenCapture` to re-prompt the user weekly *and* on each reboot. RealVNC documents this explicitly: "When connecting to RealVNC Server for the first time, and then monthly afterwards, you will be prompted to allow `vncagent` to capture your entire screen and audio" ([RealVNC: macOS 15 Sequoia](https://help.realvnc.com/hc/en-us/articles/21657079057181)). The Slashdot/Jamf coverage confirms the cadence is per-week in the GA release ([Jamf Community thread](https://community.jamf.com/t5/jamf-pro/macos-sequoia-weekly-screen-recording-notifications/m-p/322008)).
2. **Default-bind to loopback.** Multiple Apple Community threads report that after upgrading to 15.0.1, Screen Sharing settings show **only a LAN address** and external VNC reach is silently disabled. Apple has not documented this as a setting; users discovered it only by packet-capturing the listener ([Apple Discussions 254154001](https://discussions.apple.com/thread/254154001)).
3. **Stricter handshake state machine.** TigerVNC (client) hard-freezes on Sequoia ([TigerVNC #1764](https://github.com/TigerVNC/tigervnc/issues/1764)). noVNC against Remote Management gets "Incompatible Version" with no negotiation ([noVNC #1522](https://github.com/novnc/noVNC/issues/1522)). RealVNC Server v7.15.1 and earlier won't even open its options UI on Tahoe (26) — fixed in v7.16.0 ([RealVNC Tahoe known issue](https://help.realvnc.com/hc/en-us/articles/31531518064285)). The pattern across vendors implicates a `screensharingd` change, not a client bug.

No public RE write-up of the `screensharingd` 14→15 binary diff exists; Apple ships it closed-source and not on `opensource.apple.com`. The classic quirks (no SecurityResult on `None`, ServerInit ordering) were documented in 2010 ([LibVNCServer patch #11](https://sourceforge.net/p/libvncserver/patches/11/)); Sequoia tightens them.

## 3. Client compatibility matrix (late 2025 / early 2026)

| Client | Sequoia 15.x | Tahoe 26.x | Notes |
|---|---|---|---|
| **Apple Screen Sharing.app** (built-in) | works | works | speaks Apple-native auth (type 30) end-to-end |
| **Apple Remote Desktop 3.10** | works | works | requires Sequoia 15.5+; updated Oct 2025 ([What's new in ARD](https://support.apple.com/en-us/103270)) |
| **RealVNC Viewer (paired with RealVNC Server)** | works (with monthly prompt) | works (need Server v7.16.0+) | does *not* connect to `screensharingd`; uses RealVNC Server instead |
| **RealVNC Viewer iOS → Apple `screensharingd`** | **broken** | **broken** | the failure case in this report — "incompatible protocol version" |
| **TigerVNC Viewer** | broken (client freezes) | broken | [#1764](https://github.com/TigerVNC/tigervnc/issues/1764), closed "not planned" |
| **noVNC** | broken | broken | "Incompatible Version" against Remote Management ([#1522](https://github.com/novnc/noVNC/issues/1522)) |
| **Jump Desktop (Fluid)** | works | works | Jump Connect 5.0+ dropped automatic VNC config in favor of their proprietary Fluid protocol ([Jump Sequoia issue](https://support.jumpdesktop.com/hc/en-us/community/posts/32007238668429)) |
| **Jump Desktop (VNC mode) → `screensharingd`** | flaky on 15.1 | flaky | login window ignores credentials ([same thread](https://support.jumpdesktop.com/hc/en-us/community/posts/32007238668429)) |
| **Screens 5** | works | works (anecdotal) | has Apple-auth code path; explicitly recommended on MacRumors thread ([2390130](https://forums.macrumors.com/threads/vnc-not-working-from-iphone.2390130/)) |
| **VNC Lite (iOS)** | works | unknown | accepts username + password separately, satisfying ARD type 30 |
| **Microsoft Remote Desktop on Mac** | n/a | n/a | RDP client only; not a VNC client |

The pattern is clear: clients survive only if they implement Apple's DH/AES type-30 path. Clients that only ship RFC 6143 types are dead on arrival.

## 4. The "VNC viewers may control screen with password" checkbox

Historical behavior (≤ Sonoma): toggling it enabled **security type 2** (DES challenge, ≤8-character password truncation) as a parallel auth path on `screensharingd`. This is the legacy "bridge" that mobile VNC viewers traditionally used.

Observed behavior on Sequoia/Tahoe: the checkbox is still surfaced in `System Settings → General → Sharing → Screen Sharing → Computer Settings…`, but multiple community reports describe it as either non-functional or downgraded. The U. of Utah security guide had warned for years that this path is "less secure than using Apple Remote Desktop" because keystrokes go in the clear and the stored hash is recoverable ([Marriott Library guide](https://apple.lib.utah.edu/ard-admin-client-vnc-security/)). Sequoia appears to have reduced the type-2 fallback to either-disabled-by-default or only-honored-when-paired-with-additional-DH — confirmed indirectly because RealVNC Viewer iOS connections that worked through this checkbox on Sonoma now fail on Sequoia for the same `screensharingd` listener.

We cannot quote the source code (`screensharingd` is closed) but the user-visible contract changed: **type 2 is no longer reliably advertised** even when the checkbox is on. That is consistent with Apple's stated direction in the WWDC 2024 "Privacy" track around screen-capture consent and with the IANA-only-Apple security types list `screensharingd` now returns.

## 5. Workarounds people are shipping

- **Replace the listener entirely.** Install **RealVNC Server** (closed-source) or **Vine Server / OSXvnc** (open-source, last release supports macOS ≥ 10.15) on a non-default port, disable Apple's Remote Management, and connect with any RFC-compliant viewer. Vine Server is on Homebrew (`brew install --cask vine-server`) and MacPorts ([Vine Server / OSXvnc](https://github.com/stweil/OSXvnc)).
- **`macVNC`** — minimal LibVNCServer-based replacement, useful as a reference implementation ([LibVNC/macVNC](https://github.com/LibVNC/macVNC)).
- **HDMI dummy plug.** For the Broken-Pipe / headless reconnect storm on Sequoia, plugging in a `$5` HDMI dummy gives `WindowServer` a real framebuffer and stabilizes the session. Documented across the RealVNC community thread.
- **`defaults write` magic.** No reliable, durable defaults key has been published for re-enabling type-2 on Sequoia. Older recipes (`sudo /System/Library/CoreServices/RemoteManagement/ARDAgent.app/Contents/Resources/kickstart …`) still register the daemon but do not restore the legacy auth path.
- **Use Fluid / RDP / Tailscale-tunneled SSH-X** instead of trying to fix RFB.

## 6. Does the macOS 15.4+ weekly screen-recording reminder interfere?

Yes, but it is a *symptom layer*, not the root cause of the `RFB 003.889` rejection. The weekly TCC re-consent only affects apps that already authenticated and are now trying to *capture* the screen. The "incompatible protocol version" error happens **before** any framebuffer is sent, during the security-type negotiation, so it cannot be the TCC prompt. Fixing TCC does not fix the handshake. This is important for our scope: even if we solve TCC perfectly, we still cannot rely on Apple's listener.

## 7. Is Apple deliberately deprecating standard VNC?

Reading the evidence:

- ARD 3.10 ships in October 2025 with new Sequoia 15.5+ features, so Apple is *not* deprecating ARD itself.
- But Apple has progressively narrowed `screensharingd`'s third-party-friendly surface: type 2 becomes unreliable, default-bind to LAN, weekly TCC pressure, ServerInit ordering quirks that break libraries.
- WWDC 2024 explicitly framed screen-capture as a privacy primitive that should re-prompt; there is no reciprocal session about "third-party VNC server compatibility."
- Apple has never published an RFB extension spec for type 30/33/35/36, despite owning the IANA range since 2007.

This is best characterized not as deprecation but as **soft enclosure**: Apple keeps the port open and the version string honest, but the negotiated path is increasingly Apple-only. Third-party clients that don't pay the engineering cost to implement DH-AES type 30 are squeezed out by attrition.

---

## (a) What we won't do

- **Ship Apple's broken auth handshake.** No `RFB 003.889` version string. No security types 30/33/35/36. No DH-then-AES-ECB-then-MD5 ladder. No little-endian SecurityResult quirk. No silent ServerInit-before-ClientInit ordering.
- **Try to be a drop-in for `screensharingd`.** Reverse-engineering a closed-source moving target whose behavior changes per minor macOS release is a treadmill (see TigerVNC, noVNC, RealVNC Server v7.15.1).
- **Pretend the legacy "VNC viewers may control screen with password" path is durable.** It is being phased out de facto.
- **Layer DES-challenge type-2 auth.** ≤8-character password truncation is indefensible in 2026.
- **Bind to `:5900` by default.** Apple owns that port culturally and operationally; collision means support tickets we don't want.

## (b) What we'll do instead

- **Skip RFB on the wire.** Build a clean WebRTC- or QUIC-based session protocol: H.264/AV1 video tracks, a data channel for input events, a control channel for clipboard and file transfer. Authenticate with modern primitives (Noise XX or TLS 1.3 + device certificates), session keys via X25519, AEAD with ChaCha20-Poly1305.
- **Standards we will follow:** RFC 9000 (QUIC), RFC 7748 (Curve25519), RFC 8446 (TLS 1.3), libdatachannel for WebRTC. None of RFC 6143.
- **Capture path:** `ScreenCaptureKit` (Sequoia+ first-class API), VideoToolbox H.264/HEVC hardware encode. This is the path Apple itself uses for AirPlay / Continuity, so it survives OS updates.
- **Optional RFB 3.8 *bridge*** (RFC 6143-compliant, security types 1 + 19/VeNCrypt only) shipped as a separate `lescreen-rfb-bridge` binary on a non-default port, for users who must connect a stock RealVNC Viewer. Not the primary path. Documented as best-effort.
- **No port 5900.** Default to 5901 or a dynamic port advertised via Bonjour `_lescreen._tcp`.
- **TCC strategy:** request `kTCCServiceScreenCapture` once via the `ScreenCaptureKit` flow; document the weekly re-prompt as an Apple-imposed UX cost, do not try to circumvent it.

The forensic takeaway is that Apple's `RFB 003.889` is not a "VNC server" in any RFC sense — it is a private protocol that happens to begin with seven characters of RFB compatibility. Building on top of it is a losing bet. Building beside it, with a clean modern transport and an optional RFC-clean bridge, is what `lescreen` should do.

---

### Sources

- [RealVNC: VNC issues with macOS 15 Sequoia](https://help.realvnc.com/hc/en-us/community/posts/21830872041245)
- [RealVNC: macOS Tahoe (26) and RealVNC Server v7 - Known Issue](https://help.realvnc.com/hc/en-us/articles/31531518064285)
- [RealVNC: RealVNC Connect and macOS 15 Sequoia](https://help.realvnc.com/hc/en-us/articles/21657079057181)
- [noVNC #58 — RFB 3.889 incompatibility](https://github.com/novnc/noVNC/issues/58)
- [noVNC #1522 — Remote Management on Big Sur+](https://github.com/novnc/noVNC/issues/1522)
- [TigerVNC #1764 — client freezes on Sequoia](https://github.com/TigerVNC/tigervnc/issues/1764)
- [nmap nselib/vnc.lua — Apple types and ARD login](https://github.com/nmap/nmap/blob/master/nselib/vnc.lua)
- [Greenbone forum — little-endian SecurityResult on macOS](https://forum.greenbone.net/t/vnc-brute-force-false-positives-on-macos/17455)
- [LibVNCServer patch #11 — Mac client ServerInit quirk](https://sourceforge.net/p/libvncserver/patches/11/)
- [Apple Discussions 254154001 — Sequoia VNC unusable](https://discussions.apple.com/thread/254154001)
- [Apple Discussions 255807356 — Sequoia screen sharing](https://discussions.apple.com/thread/255807356)
- [MacRumors 2390130 — VNC not working from iPhone](https://forums.macrumors.com/threads/vnc-not-working-from-iphone.2390130/)
- [Jump Desktop — VNC connections to 15.1 Sequoia](https://support.jumpdesktop.com/hc/en-us/community/posts/32007238668429)
- [Jamf Community — weekly screen recording notifications](https://community.jamf.com/t5/jamf-pro/macos-sequoia-weekly-screen-recording-notifications/m-p/322008)
- [Slashdot — Sequoia weekly permission prompt](https://apple.slashdot.org/story/24/08/08/172201/macos-sequoia-adds-weekly-permission-prompt-for-screenshot-and-screen-recording-apps)
- [What's new in Apple Remote Desktop 3.10](https://support.apple.com/en-us/103270)
- [U. of Utah — ARD/VNC security guide](https://apple.lib.utah.edu/ard-admin-client-vnc-security/)
- [Vine Server / OSXvnc fork (stweil)](https://github.com/stweil/OSXvnc)
- [LibVNC/macVNC](https://github.com/LibVNC/macVNC)
- [RFC 6143 — The Remote Framebuffer Protocol](https://datatracker.ietf.org/doc/html/rfc6143)
