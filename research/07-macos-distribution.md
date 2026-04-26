# 07 — macOS Distribution & TCC for `lescreen`

> Research target: a one-click `.dmg`/`.pkg` setup app that turns a fresh Mac into a fully-permissioned `lescreen` host with **zero terminal commands**. Sample bundle ID throughout: `com.lesearch.lescreen` (app), `com.lesearch.lescreen.helper` (root daemon), `com.lesearch.lescreen.agent` (user agent).

Carried-in constraints: ScreenCaptureKit on macOS 14+; `com.apple.developer.persistent-content-capture` is gated; MDM cannot auto-grant Screen Recording; PPPC can auto-grant Accessibility; lock-screen input requires a root LaunchDaemon; ship Developer ID + notarized, not App Store.

---

## 1. First-launch UX flow (SwiftUI setup app)

The setup app (`lescreen-setup.app`) is a SwiftUI single-window onboarding wizard. Each step has a state machine: `unknown -> requested -> granted | denied`, polled every 1 s while that step is active. We **never** rely on the TCC prompt result return value (it lies after the first denial); we poll the actual TCC state.

### State detection primitives

| Permission | Detection API |
|---|---|
| Screen Recording | `CGPreflightScreenCaptureAccess()` (probe), `CGRequestScreenCaptureAccess()` (request) |
| Accessibility | `AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt: true])` |
| Input Monitoring | `IOHIDCheckAccess(kIOHIDRequestTypeListenEvent)` |
| Full Disk Access | attempt read of `~/Library/Safari/Bookmarks.plist`, catch EPERM |
| Microphone (optional) | `AVCaptureDevice.authorizationStatus(for: .audio)` |
| LaunchDaemon health | `SMAppService.daemon(plistName:).status == .enabled` |
| LaunchAgent health | `SMAppService.agent(plistName:).status == .enabled` |

### Steps (numbered list at end of doc)

See bottom of file.

---

## 2. Deep-link URLs (Sequoia 15.x → Tahoe 16.x)

Apple shipped two URL prefixes that both work on current macOS. The **legacy** one (`com.apple.preference.security`) still works in Sequoia/Tahoe; the **modern** one (`com.apple.settings.PrivacySecurity.extension`) is preferred from 13+ onwards. Ship both, fall back if the first errors.

```swift
enum PrivacyPane: String {
    case screenCapture   = "Privacy_ScreenCapture"
    case accessibility   = "Privacy_Accessibility"
    case fullDisk        = "Privacy_AllFiles"
    case inputMonitoring = "Privacy_ListenEvent"   // new in 13+
    case microphone      = "Privacy_Microphone"
    case automation      = "Privacy_Automation"

    var url: URL {
        // Modern (Ventura+)
        URL(string: "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?\(rawValue)")!
    }
    var legacyURL: URL {
        URL(string: "x-apple.systempreferences:com.apple.preference.security?\(rawValue)")!
    }
}
NSWorkspace.shared.open(PrivacyPane.screenCapture.url)
```

Caveat: `Privacy_ListenEvent` (Input Monitoring) is undocumented and has been observed to no-op on some 15.x point releases — fall back to opening the parent pane (`com.apple.settings.PrivacySecurity.extension`) and showing an arrow callout. Apple's `Privacy_AllFiles` anchor is what Settings.app uses internally, despite the user-facing name being "Full Disk Access".

Sources: [rmcdongit gist](https://gist.github.com/rmcdongit/f66ff91e0dad78d4d6346a75ded4b751), [bvanpeski SystemPreferences](https://github.com/bvanpeski/SystemPreferences/blob/main/macos_preferencepanes-Ventura.md).

---

## 3. LaunchDaemon plist (root input-injection helper)

Path inside bundle: `Contents/Library/LaunchDaemons/com.lesearch.lescreen.helper.plist`. Registered via `SMAppService.daemon(plistName: "com.lesearch.lescreen.helper.plist")`. The daemon binary lives at `Contents/MacOS/lescreen-helper`.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.lesearch.lescreen.helper</string>

    <key>BundleProgram</key>
    <string>Contents/MacOS/lescreen-helper</string>

    <key>MachServices</key>
    <dict>
        <key>com.lesearch.lescreen.helper.xpc</key>
        <true/>
    </dict>

    <key>RunAtLoad</key>
    <true/>

    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
        <key>Crashed</key>
        <true/>
    </dict>

    <key>ProcessType</key>
    <string>Interactive</string>

    <key>EnvironmentVariables</key>
    <dict>
        <key>LESCREEN_ROLE</key>
        <string>helper-root</string>
    </dict>

    <key>StandardOutPath</key>
    <string>/Library/Logs/lescreen/helper.out.log</string>
    <key>StandardErrorPath</key>
    <string>/Library/Logs/lescreen/helper.err.log</string>

    <key>AssociatedBundleIdentifiers</key>
    <array>
        <string>com.lesearch.lescreen</string>
    </array>
</dict>
</plist>
```

Notes: `BundleProgram` (relative) is the **SMAppService form**; if you ship via PKG outside SMAppService, swap to `ProgramArguments` with absolute path `/Library/PrivilegedHelperTools/com.lesearch.lescreen.helper`. `MachServices` exposes the XPC endpoint the user-agent connects to. `ProcessType=Interactive` is required so `CGEvent`/`CGEventPost` calls don't get rate-limited at lock screen.

Sources: [SMAppService notes](https://theevilbit.github.io/posts/smappservice/), [Apple Launchd docs](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html), [forum thread on PKG install](https://developer.apple.com/forums/thread/771162).

---

## 4. LaunchAgent plist (user-session capture+stream)

Path: `Contents/Library/LaunchAgents/com.lesearch.lescreen.agent.plist`. Registered via `SMAppService.agent(plistName:)`.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.lesearch.lescreen.agent</string>

    <key>BundleProgram</key>
    <string>Contents/MacOS/lescreen-agent</string>

    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>

    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>

    <key>ProcessType</key>
    <string>Interactive</string>

    <key>EnableTransactions</key>
    <true/>

    <key>StandardOutPath</key>
    <string>/tmp/lescreen-agent.out.log</string>
    <key>StandardErrorPath</key>
    <string>/tmp/lescreen-agent.err.log</string>

    <key>AssociatedBundleIdentifiers</key>
    <array>
        <string>com.lesearch.lescreen</string>
    </array>
</dict>
</plist>
```

`LimitLoadToSessionType=Aqua` ensures the agent only spawns inside a logged-in GUI session — capture isn't useful at the login window (the daemon handles that case via `persistent-content-capture` if you've been entitled). `KeepAlive=true` plus `EnableTransactions` lets it cleanly suspend/resume across FUS.

---

## 5. Hardened Runtime entitlements

File: `lescreen.entitlements`. Reasoning per key:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <!-- Network -->
    <key>com.apple.security.network.client</key>
    <true/>
    <key>com.apple.security.network.server</key>
    <true/>

    <!-- Audio (host capture audio loopback for the iOS client) -->
    <key>com.apple.security.device.audio-input</key>
    <true/>

    <!-- DO NOT enable unless you actually JIT something. WebRTC native does NOT need this. -->
    <!-- <key>com.apple.security.cs.allow-jit</key><true/> -->

    <!-- Library validation: leave OFF unless loading 3rd-party plugins. We do not. -->
    <!-- Adding it weakens hardened runtime and Apple flags it in notarization warnings. -->
    <!-- <key>com.apple.security.cs.disable-library-validation</key><true/> -->

    <!-- Required for the SMAppService daemon registration flow when daemon embeds frameworks
         signed by a *different* Team ID than the app. We sign everything ourselves so we
         can leave this off. -->

    <!-- Apple Events (only if controlling other apps) -->
    <!-- <key>com.apple.security.automation.apple-events</key><true/> -->

    <!-- Login window capture — gated, request via developer.apple.com/contact form -->
    <key>com.apple.developer.persistent-content-capture</key>
    <true/>

    <!-- ScreenCaptureKit doesn't need a separate entitlement, just TCC -->
</dict>
</plist>
```

**Rationale dump:**

- `disable-library-validation`: **no.** Triggers a notarization warning, weakens runtime, abused in the 2024 Microsoft Office 0-day. Only enable to load third-party plug-ins (we don't).
- `allow-jit`: no. WebRTC, ScreenCaptureKit, VideoToolbox, CoreAudio — none JIT.
- `device.audio-input`: yes if piping system audio to the iOS client.
- `network.client` + `network.server`: yes for WebRTC/QUIC transport.
- `persistent-content-capture`: ship the entitlement; activates after Apple approves the gated request.

Daemon entitlements are a **subset** — drop `audio-input` for the helper, keep minimal.

Sources: [Apple: Disable Library Validation](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.disable-library-validation), [Eclectic Light: Hardened Runtime](https://eclecticlight.co/2021/01/07/notarization-the-hardened-runtime/), [AFINE: Microsoft 0-day](https://afine.com/breaking-hardened-runtime-the-0-day-microsoft-delivered-to-macos).

---

## 6. Notarization workflow

### One-time setup (developer machine)

```bash
# Recommended: ASC API key (rotates without breaking on Apple ID password change)
xcrun notarytool store-credentials "lescreen-notary" \
    --key ~/private/AuthKey_ABCD123456.p8 \
    --key-id ABCD123456 \
    --issuer 11111111-2222-3333-4444-555555555555

# OR app-specific password (simpler, but tied to Apple ID)
xcrun notarytool store-credentials "lescreen-notary" \
    --apple-id you@example.com \
    --team-id TEAMID12AB \
    --password abcd-efgh-ijkl-mnop
```

### Per-release build

```bash
# 1. Sign every Mach-O bottom-up (helpers, frameworks, dylibs, then app)
codesign --force --options runtime --timestamp \
    --sign "Developer ID Application: LeSearch Inc (TEAMID12AB)" \
    --entitlements lescreen-helper.entitlements \
    lescreen.app/Contents/Library/LaunchDaemons/lescreen-helper

codesign --force --options runtime --timestamp \
    --sign "Developer ID Application: LeSearch Inc (TEAMID12AB)" \
    --entitlements lescreen.entitlements \
    lescreen.app

# 2. Verify before upload (cheap, saves a 30 min round trip)
codesign --verify --deep --strict --verbose=4 lescreen.app
spctl --assess --type execute --verbose lescreen.app

# 3. Zip (notarytool wants .zip, .pkg, or .dmg)
ditto -c -k --keepParent lescreen.app lescreen.zip

# 4. Submit + wait
xcrun notarytool submit lescreen.zip --keychain-profile "lescreen-notary" --wait

# 5. Staple
xcrun stapler staple lescreen.app
xcrun stapler validate lescreen.app
```

### What fails most often

1. **Embedded helper missing `--options runtime`.** Notary rejects with "signature of the binary is invalid". Re-sign every embedded Mach-O with `--options runtime --timestamp`.
2. **Missing secure timestamp** when offline. Always pass `--timestamp`.
3. **Sparkle's `Autoupdate` / `Updater.app` not re-signed** before signing the outer app.
4. **Daemon Team ID mismatch** with `SMAuthorizedClients` / `SMPrivilegedExecutables` entries.

Sources: [TN3147 Migrating to notarytool](https://developer.apple.com/documentation/technotes/tn3147-migrating-to-the-latest-notarization-tool), [scriptingosx notarytool guide](https://scriptingosx.com/2021/07/notarize-a-command-line-tool-with-notarytool/).

---

## 7. Sparkle 2 with EdDSA

```bash
# Generate keys (once, store private in login keychain — never commit)
./Sparkle-2.x.y/bin/generate_keys
# Prints public key like: aGVsbG8gd29ybGQgZWQyNTUxOSBwdWJsaWMga2V5
```

**Info.plist additions** (lescreen.app):

```xml
<key>SUFeedURL</key>
<string>https://github.com/lesearch/lescreen/releases/latest/download/appcast.xml</string>
<key>SUPublicEDKey</key>
<string>aGVsbG8gd29ybGQgZWQyNTUxOSBwdWJsaWMga2V5</string>
<key>SUEnableAutomaticChecks</key>
<true/>
<key>SUScheduledCheckInterval</key>
<integer>86400</integer>
```

**Generate appcast on release:**

```bash
./Sparkle/bin/generate_appcast ./Releases/
# Reads every .zip/.dmg in ./Releases/, signs with private EdDSA from keychain,
# emits appcast.xml + delta updates.
```

**Sample appcast.xml:**

```xml
<?xml version="1.0" encoding="utf-8"?>
<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle" version="2.0">
  <channel>
    <title>lescreen</title>
    <item>
      <title>0.3.0</title>
      <pubDate>Sat, 26 Apr 2026 12:00:00 +0000</pubDate>
      <sparkle:version>30</sparkle:version>
      <sparkle:shortVersionString>0.3.0</sparkle:shortVersionString>
      <sparkle:minimumSystemVersion>14.0</sparkle:minimumSystemVersion>
      <enclosure
        url="https://github.com/lesearch/lescreen/releases/download/v0.3.0/lescreen-0.3.0.dmg"
        sparkle:edSignature="MEUCIQD...base64..."
        length="48211223"
        type="application/octet-stream" />
    </item>
  </channel>
</rss>
```

GitHub Releases hosting works fine — Sparkle just needs HTTPS GET. Pin the appcast URL to `releases/latest/download/appcast.xml` so it auto-resolves.

Sources: [Sparkle docs](https://sparkle-project.org/documentation/), [EdDSA migration](https://sparkle-project.org/documentation/eddsa-migration/), [GitHub Actions automation](https://medium.com/@alex.pera/automating-xcode-sparkle-releases-with-github-actions-bd14f3ca92aa).

---

## 8. DMG vs PKG

**Recommendation: ship a PKG inside a DMG.** The DMG is a beautiful drag-to-Applications experience for the 80% case (no daemon, just user-mode capture); the embedded `Install lescreen helper.pkg` runs only when the user clicks "Enable login-screen / lock-screen control" in the setup app. PKG is required because the postinstall must `chown root:wheel` the helper and place it at `/Library/PrivilegedHelperTools/`.

### Build PKG with postinstall

```bash
# 1. Build the component pkg
pkgbuild \
  --root ./payload \
  --identifier com.lesearch.lescreen.helper.pkg \
  --version 0.3.0 \
  --install-location / \
  --scripts ./scripts \
  lescreen-helper-component.pkg

# 2. Synthesize Distribution.xml
productbuild --synthesize \
  --package lescreen-helper-component.pkg \
  Distribution.xml

# 3. Build distribution pkg, signed
productbuild \
  --distribution Distribution.xml \
  --package-path . \
  --sign "Developer ID Installer: LeSearch Inc (TEAMID12AB)" \
  lescreen-helper-0.3.0.pkg

# 4. Notarize the PKG
xcrun notarytool submit lescreen-helper-0.3.0.pkg \
  --keychain-profile "lescreen-notary" --wait
xcrun stapler staple lescreen-helper-0.3.0.pkg
```

### `Distribution.xml` skeleton

```xml
<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="2">
    <title>lescreen Helper</title>
    <organization>com.lesearch</organization>
    <domains enable_localSystem="true"/>
    <options customize="never" require-scripts="true" hostArchitectures="arm64,x86_64"/>
    <volume-check>
        <allowed-os-versions>
            <os-version min="14.0"/>
        </allowed-os-versions>
    </volume-check>
    <choices-outline>
        <line choice="default">
            <line choice="com.lesearch.lescreen.helper.pkg"/>
        </line>
    </choices-outline>
    <choice id="default"/>
    <choice id="com.lesearch.lescreen.helper.pkg" visible="false">
        <pkg-ref id="com.lesearch.lescreen.helper.pkg"/>
    </choice>
    <pkg-ref id="com.lesearch.lescreen.helper.pkg"
             version="0.3.0"
             onConclusion="none">lescreen-helper-component.pkg</pkg-ref>
</installer-gui-script>
```

### `scripts/postinstall`

```bash
#!/bin/bash
set -e
LABEL="com.lesearch.lescreen.helper"
PLIST="/Library/LaunchDaemons/${LABEL}.plist"

# Move helper into place
install -m 755 -o root -g wheel \
    /Library/PrivilegedHelperTools/${LABEL} \
    /Library/PrivilegedHelperTools/${LABEL}

# Install plist
install -m 644 -o root -g wheel \
    "/tmp/lescreen-install/${LABEL}.plist" \
    "${PLIST}"

# Boot it
launchctl bootstrap system "${PLIST}" || launchctl load "${PLIST}"
launchctl enable system/${LABEL}

exit 0
```

Sources: [scriptingosx packaging](https://scriptingosx.com/category/packaging/), [bep/buildpkg](https://github.com/bep/buildpkg), [Secure Bash for macOS Ch.16](https://bash.itsecurity.network/part3_real_world_projects/16_signed_notarized_installer_packages_gui/).

---

## 9. PPPC profile (managed Macs only — auto-grant Accessibility)

Generated easiest with [Jamf PPPC-Utility](https://github.com/jamf/PPPC-Utility). The profile must be **MDM-installed** — manual install does not auto-grant. It must be signed by an MDM CA. Skeleton XML:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>PayloadType</key>
    <string>Configuration</string>
    <key>PayloadIdentifier</key>
    <string>com.lesearch.lescreen.pppc</string>
    <key>PayloadUUID</key>
    <string>11111111-AAAA-BBBB-CCCC-DDDDDDDDDDDD</string>
    <key>PayloadVersion</key>
    <integer>1</integer>
    <key>PayloadDisplayName</key>
    <string>lescreen TCC</string>
    <key>PayloadScope</key>
    <string>System</string>
    <key>PayloadContent</key>
    <array>
        <dict>
            <key>PayloadType</key>
            <string>com.apple.TCC.configuration-profile-policy</string>
            <key>PayloadIdentifier</key>
            <string>com.lesearch.lescreen.pppc.tcc</string>
            <key>PayloadUUID</key>
            <string>22222222-AAAA-BBBB-CCCC-DDDDDDDDDDDD</string>
            <key>PayloadVersion</key>
            <integer>1</integer>
            <key>Services</key>
            <dict>
                <key>Accessibility</key>
                <array>
                    <dict>
                        <key>Identifier</key>
                        <string>com.lesearch.lescreen.helper</string>
                        <key>IdentifierType</key>
                        <string>bundleID</string>
                        <key>CodeRequirement</key>
                        <string>identifier "com.lesearch.lescreen.helper" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */ and certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */ and certificate leaf[subject.OU] = "TEAMID12AB"</string>
                        <key>Authorization</key>
                        <string>Allow</string>
                        <key>StaticCode</key>
                        <false/>
                    </dict>
                </array>
                <key>PostEvent</key>
                <array>
                    <dict>
                        <key>Identifier</key>
                        <string>com.lesearch.lescreen.helper</string>
                        <key>IdentifierType</key>
                        <string>bundleID</string>
                        <key>CodeRequirement</key>
                        <string>identifier "com.lesearch.lescreen.helper" and anchor apple generic and certificate leaf[subject.OU] = "TEAMID12AB"</string>
                        <key>Authorization</key>
                        <string>Allow</string>
                    </dict>
                </array>
            </dict>
        </dict>
    </dict>
    </array>
</dict>
</plist>
```

`Services.ScreenCapture` is **not** here on purpose — Apple does not allow PPPC to auto-grant screen recording. `PostEvent` covers `kTCCServicePostEvent` (synthetic event posting at the lock screen). Generate the `CodeRequirement` string with `codesign -d -r- /path/to/helper`.

Sources: [Apple PPPC payload docs](https://support.apple.com/guide/deployment/privacy-preferences-policy-control-payload-dep38df53c2a/web), [Kandji PPPC guide](https://support.kandji.io/kb/create-a-privacy-preferences-policy-control-pppc-profile), [Jamf PPPC-Utility](https://github.com/jamf/PPPC-Utility).

---

## 10. Suppressing the macOS 15.4+ weekly/monthly screen-recording reminder

**Short answer:** for unmanaged consumer Macs you **cannot** suppress it. Apple ships this as a non-overridable user-trust signal. For MDM-managed Macs, there is a partial fix that has flickered in and out across point releases.

- macOS 15.0: weekly nag. macOS 15.1: reduced to monthly + added `forceBypassScreenCaptureAlert` key under `com.apple.applicationaccess` Restrictions payload.
- macOS 15.2: the key **stopped working when the profile was installed *after* the upgrade** — only honored when present at the time of upgrade. Bug confirmed across multiple Jamf community threads, never officially acknowledged by Apple.
- macOS 15.4 / 15.5 / Tahoe 16.0 (April 2026): no change in the public fix. The `forceBypassScreenCaptureAlert=true` profile **still requires MDM enrollment** (`allowmanualinstall=false`) and **only works reliably on supervised devices**. For unsupervised consumer installs, the prompt remains.

Profile snippet (managed only):

```xml
<dict>
    <key>PayloadType</key>
    <string>com.apple.applicationaccess</string>
    <key>forceBypassScreenCaptureAlert</key>
    <true/>
</dict>
```

The fully-unsanctioned bypass that exists today: edit `~/Library/Group Containers/group.com.apple.replayd/ScreenCaptureApprovals.plist` to push the next-prompt date to year 3024. This is what tools like `Amnesia` and `screencapture-nag-remover` do. It is **TCC-protected** and requires the user to grant Full Disk Access to the modifying tool. Do **not** do this from the setup app — it will get the app pulled from notarization on the next submission and is a Gatekeeper red flag.

**lescreen position:** ship the SCContentSharingPicker-based capture path (Apple-approved API) so the user is prompted via the system picker once and never sees the monthly nag. For full-display non-picker capture (which we need for remote control), the nag is unavoidable on unmanaged Macs; document this in the README and offer a "How to silence the monthly prompt" deep-link to a help page describing the (unsupported) `Amnesia` workaround.

Sources: [eternalstorms blog](https://blog.eternalstorms.at/2024/09/23/psa-no-more-macos-15-sequoia-monthly-screen-recording-permission-reminders/), [Der Flounder 15.1](https://derflounder.wordpress.com/2024/10/31/managing-user-notifications-for-apps-which-request-screen-access-on-macos-sequoia-15-1/), [Jamf community thread](https://community.jamf.com/t5/jamf-pro/monthly-tccc-prompts-macos-v15/m-p/328405), [luckman212/screencapture-nag-remover](https://github.com/luckman212/screencapture-nag-remover).

---

## First-launch UX flow (numbered, what the user sees)

1. **User downloads `lescreen-0.3.0.dmg`** from the GitHub Releases page. Gatekeeper does **not** prompt because the DMG is notarized + stapled.
2. **DMG opens with a blueprint background**: large `lescreen.app` on the left, `Applications` folder alias on the right, arrow between. User drags `lescreen.app` to `Applications`. (No PKG visible yet.)
3. **User launches `lescreen` from Launchpad/Applications.** App opens to a SwiftUI window: "Welcome to lescreen — let's set up remote control. About 90 seconds." Single primary button: **Start setup**.
4. **Step 1 of 5 — Screen Recording.** Card explains: "We need to see your screen to stream it." Button: **Open System Settings**. Click → `NSWorkspace.shared.open(Privacy_ScreenCapture URL)`. The app polls `CGPreflightScreenCaptureAccess()` every second. As soon as the user toggles the switch in System Settings, the card flips to a green checkmark "Granted" and auto-advances.
5. **Step 2 of 5 — Accessibility.** Card: "We need permission to send keyboard and mouse input from your iPhone." Button: **Open System Settings** → deep-link to `Privacy_Accessibility`. Polls `AXIsProcessTrusted()`. Auto-advances when granted.
6. **Step 3 of 5 (optional, gated) — Login-window control.** Card: "Want to be able to log in remotely from your iPhone if your Mac is at the lock screen? This requires installing a small system helper. (You can skip this and still use lescreen while logged in.)" Two buttons: **Install helper** | **Skip**. If Install: shows authorization prompt via `SMAppService.daemon().register()`. The system shows the standard "lescreen wants to install a helper tool" auth dialog — user types password once. Daemon registered, agent registered, both health-checked.
7. **Step 4 of 5 — Microphone (optional).** Card: "Stream system audio to your iPhone too?" Button: **Open System Settings** → `Privacy_Microphone`. Skippable.
8. **Step 5 of 5 — Pair your iPhone.** Card shows a QR code containing the host's `lescreen://pair?token=...&host=tailscale-name`. iOS app scans, paired. Setup app shows a green "All set" screen with the device name and a **Start streaming** button.
9. **Background.** Setup app stays in the menu bar as a status icon. Click it → see permission state, daemon health, last connection, "Check for updates" (Sparkle), "Open logs" (`/Library/Logs/lescreen/`). If any TCC permission is revoked later, the icon turns yellow and clicking re-opens the relevant Step card directly.
10. **First update.** When v0.3.1 ships, Sparkle 2 detects the new appcast entry, verifies the EdDSA signature against `SUPublicEDKey`, downloads the delta, and prompts: "lescreen 0.3.1 is available. Install on quit?" One click. Helper LaunchDaemon is re-registered automatically by SMAppService on next launch — no second authorization prompt unless the helper's bundle ID changes.

---

### Sources

- [Apple — Hardened Runtime](https://developer.apple.com/documentation/security/hardened-runtime)
- [Apple — Disable Library Validation entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.disable-library-validation)
- [Apple — TN3147 notarytool migration](https://developer.apple.com/documentation/technotes/tn3147-migrating-to-the-latest-notarization-tool)
- [Apple — PPPC payload reference](https://support.apple.com/guide/deployment/privacy-preferences-policy-control-payload-dep38df53c2a/web)
- [Apple — Restrictions payload](https://developer.apple.com/documentation/devicemanagement/restrictions)
- [Sparkle 2 documentation](https://sparkle-project.org/documentation/)
- [Sparkle EdDSA migration](https://sparkle-project.org/documentation/eddsa-migration/)
- [theevilbit — SMAppService notes](https://theevilbit.github.io/posts/smappservice/)
- [scriptingosx — notarytool guide](https://scriptingosx.com/2021/07/notarize-a-command-line-tool-with-notarytool/)
- [scriptingosx — packaging series](https://scriptingosx.com/category/packaging/)
- [Eclectic Light — notarization & hardened runtime](https://eclecticlight.co/2021/01/07/notarization-the-hardened-runtime/)
- [Der Flounder — managing screen access notifications 15.1](https://derflounder.wordpress.com/2024/10/31/managing-user-notifications-for-apps-which-request-screen-access-on-macos-sequoia-15-1/)
- [Jamf community — monthly TCC prompts macOS 15](https://community.jamf.com/t5/jamf-pro/monthly-tccc-prompts-macos-v15/m-p/328405)
- [luckman212/screencapture-nag-remover](https://github.com/luckman212/screencapture-nag-remover)
- [Eternal Storms — Amnesia / no more monthly nag](https://blog.eternalstorms.at/2024/09/23/psa-no-more-macos-15-sequoia-monthly-screen-recording-permission-reminders/)
- [Jamf PPPC-Utility](https://github.com/jamf/PPPC-Utility)
- [Kandji — PPPC profile creation](https://support.kandji.io/kb/create-a-privacy-preferences-policy-control-pppc-profile)
- [rmcdongit — System Preferences URL schemes](https://gist.github.com/rmcdongit/f66ff91e0dad78d4d6346a75ded4b751)
- [bvanpeski/SystemPreferences (Ventura+)](https://github.com/bvanpeski/SystemPreferences/blob/main/macos_preferencepanes-Ventura.md)
- [bep/buildpkg](https://github.com/bep/buildpkg)
- [AFINE — Microsoft Office hardened-runtime 0-day](https://afine.com/breaking-hardened-runtime-the-0-day-microsoft-delivered-to-macos)
