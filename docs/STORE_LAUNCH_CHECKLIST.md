# Store Launch & Desktop Code-Signing Readiness Checklist

Launch readiness audit and action plan for:
- **iOS App Store** (`mobile/ios/`, `scripts/ios-archive.sh`)
- **Google Play Store** (`mobile/android/`, `.github/workflows/release.yml`)
- **Windows Authenticode Code Signing** (`.github/workflows/release.yml`, Azure Trusted Signing)
- **macOS Developer ID & Notarization** (`scripts/mac-app.sh`, `scripts/cef-mac-helpers.sh`, `.github/workflows/release.yml`)

---

## Executive Summary

| Track | Current Status | Remaining P0 Blockers |
|---|---|---|
| **iOS App Store** | **Near-ready** (TestFlight pipeline live; privacy manifest & `NSLocalNetworkUsageDescription` fixed) | Reviewer demo access (public demo hub or offline demo mode); App Store Connect listing, screenshots, Privacy Policy & Support URLs; production APNs `.p8` key |
| **Google Play Store** | **Near-ready** (signed `.aab` + SHA-256 cert check already in `release.yml`; R8 rules added) | Upgrade `compileSdk`/`targetSdk` from `35` to `36` (Android 16) + AGP bump; Play Console listing, Data Safety form, Foreground Service declaration & video |
| **Windows Code Signing** | **Wired in `release.yml` (gated)** (`azure/login@v2` OIDC + `azure/trusted-signing-action@v0` + Authenticode check before `7z`) | Complete Azure Trusted Signing account + identity validation + Public Trust certificate profile; set GitHub repo vars/secrets (`AZURE_TRUSTED_SIGNING_*`, `AZURE_*`) |
| **macOS Notarization** | **Wired in `release.yml` (gated)** (hardened runtime + `deploy/mac/entitlements.plist` + inside-out signing + `notarytool` + `stapler` + `spctl`; `install.sh.in` preserves notarized bundles) | Create `Developer ID Application` cert + App Store Connect notarization API key; set GitHub repo secrets (`APPLE_DEVELOPER_ID_*`, `APPLE_NOTARY_*`) |

---

## 1. What Is Already Ready & Fixed in Code

### iOS (`mobile/ios/`)
- **Privacy manifest (`mobile/ios/Backplane/PrivacyInfo.xcprivacy`)**: Declares `NSPrivacyTracking = false`, `NSPrivacyTrackingDomains = []`, `NSPrivacyCollectedDataTypes = []`, and all three Apple Required Reason APIs used by the app (`NSPrivacyAccessedAPICategoryUserDefaults` `CA92.1`, `NSPrivacyAccessedAPICategorySystemBootTime` `35F9.1`, `NSPrivacyAccessedAPICategoryFileTimestamp` `C617.1`). Included automatically in the `Backplane` target via Xcode 16 `PBXFileSystemSynchronizedRootGroup`.
- **Usage descriptions (`mobile/ios/Info.plist` + localized `en`/`ja`/`es` `InfoPlist.strings`)**:
  - `NSCameraUsageDescription` (QR pairing scanner)
  - `NSMicrophoneUsageDescription` (voice dictation)
  - `NSPhotoLibraryAddUsageDescription` (save thread images to Photos)
  - `NSLocalNetworkUsageDescription` (added and localized across `en`, `ja`, `es` for LAN/tailnet hub connections)
  - `NSBonjourServices`: not needed (app does not use Bonjour/mDNS browsing).
- **Export compliance**: `ITSAppUsesNonExemptEncryption = false` set in `Info.plist`.
- **App icon & launch screen**:
  - `Assets.xcassets/AppIcon.appiconset/icon.png` is `1024×1024`, 8-bit indexed PNG with **no alpha channel** (`tRNS` absent).
  - `INFOPLIST_KEY_UILaunchScreen_Generation = YES` enabled in `project.pbxproj`.
  - `TARGETED_DEVICE_FAMILY = "1,2"` (iPhone + iPad), `IPHONEOS_DEPLOYMENT_TARGET = 17.0`.
- **SolidCraft Web bundle (`mobile/ios/stage-solidcraft-web.sh`, `SolidCraftLocalServer.swift`, `SolidCraftWebPolicy.swift`)**:
  - Pinned by SHA-256 at build time, pre-compressed (`.wasm.gz` / `.js.gz`), bundled locally inside `SolidCraftWeb.bundle`, served strictly from `127.0.0.1` with a locked-down CSP (`default-src 'none'; script-src 'self' 'wasm-unsafe-eval'`).
  - No dynamically downloaded executable code (compliant with App Review Guideline 2.5.2).
  - `show_donate_button`, `show_discord_button`, `check_updates`, and `usage_statistics` are all forced `false` (compliant with Guideline 3.1.1).
- **Build & TestFlight archive pipeline (`scripts/ios-archive.sh`, `mobile/ios/build.sh`)**:
  - Syncs `MARKETING_VERSION` from `native/host/Cargo.toml` / release git tags, uses monotonic `YYYYMMDDHHMM` build numbers, never sets `BP_MEASURE`, verifies both `Backplane.app` and `BackplaneIsland.appex` versions match, and uploads via App Store Connect API key (`signing.env`, never committed).
- **Zero direct mobile telemetry**: The iOS app does not send telemetry; it only displays and toggles the paired hub's telemetry setting.

### Android (`mobile/android/`)
- **Release `.aab` + signing (`mobile/android/app/build.gradle.kts`, `.github/workflows/release.yml`)**:
  - Production `applicationId`: `dev.backplane.mobile`, scheme `backplane`, launcher name `Backplane` (passed via `-Pbp.appId`, `-Pbp.scheme`, `-Pbp.appName` in `release.yml`).
  - `release.yml` runs `:app:assembleRelease :app:bundleRelease`, decodes the keystore from GitHub Secrets (`BACKPLANE_ANDROID_KEYSTORE_BASE64`, `BACKPLANE_ANDROID_KEYSTORE_PASSWORD`, `BACKPLANE_ANDROID_KEY_ALIAS`, `BACKPLANE_ANDROID_KEY_PASSWORD`) into `$RUNNER_TEMP`, verifies the release certificate SHA-256 on both `.apk` and `.aab`, uploads `backplane-$TAG-android.aab`, and deletes the keystore in `if: always()`.
  - `versionCode` uses `date -u +%Y%m%d%H` (enforced `> 2026110401` and `<= 2100000000`; safe through 2099).
- **Adaptive icons**: `mipmap-anydpi-v26/ic_launcher.xml` includes `<background>`, `<foreground>`, and `<monochrome>` (Android 13+ themed icon support).
- **Permissions (`AndroidManifest.xml`)**:
  - `INTERNET`, `ACCESS_NETWORK_STATE` (normal)
  - `RECORD_AUDIO`, `CAMERA` (runtime; `android.hardware.camera` is `required="false"` so devices without cameras are not excluded)
  - `POST_NOTIFICATIONS` (runtime Android 13+)
  - `FOREGROUND_SERVICE` + `FOREGROUND_SERVICE_DATA_SYNC` (`LiveService.kt` implements Android 15's `onTimeout(startId, fgsType)` to stop cleanly)
  - `POST_PROMOTED_NOTIFICATIONS` (Android 16 live status chip)
  - `WRITE_EXTERNAL_STORAGE` properly capped with `android:maxSdkVersion="28"`.
- **ProGuard / R8 rules (`mobile/android/app/proguard-rules.pro`)**: Added baseline keep rules (including `SourceFile` / `LineNumberTable` for Play Console deobfuscation) and wired into `buildTypes.release`. (`isMinifyEnabled` remains `false` until device-tested.)
- **16 KB memory page size compliance**: Pure Kotlin/Java dependencies (Jetpack Compose, OkHttp, ZXing, CameraX) with no bundled NDK `.so` libraries.

---

## 2. Engineering Items Before Public Store Submission

1. **P0 — App Review Demo Access (iOS Guideline 2.1 & Google Play App Access):**
   - Today `PairView.swift` (iOS) and the Android pairing screen require a live Backplane hub (QR code, pairing URL, or host + 8-character code). Apple App Review will reject under **Guideline 2.1 (App Completeness)** if reviewers cannot sign in and inspect the app.
   - Choose one before submitting for review:
     - **Fastest path (zero app code change):** Stand up a dedicated, read-only demo hub reachable over HTTPS with pre-seeded sample hardware projects/threads/board/STEP viewers, and put a long-lived pairing link + short code in **App Store Connect → App Review Information → Sign-in / Notes** and **Google Play Console → App access**.
     - **Self-contained path:** Add a "Try Demo" / offline sample workspace button on `PairView` (and Android's pairing screen) that loads canned threads, a KiCad board plot, and a bundled STEP/SolidCraft model without requiring a hub.
2. **P0 — Android `targetSdk = 36` (Android 16):**
   - `mobile/android/app/build.gradle.kts` currently sets `compileSdk = 35` and `targetSdk = 35`.
   - Google Play requires **API level 36 (Android 16)** for new apps and updates starting August 31, 2026.
   - Action: Bump `com.android.application` (AGP) in `mobile/android/build.gradle.kts` from `8.7.3` to `8.9.x+` (and Gradle wrapper if required), set `compileSdk = 36` and `targetSdk = 36`, verify edge-to-edge / Compose insets on Android 16, and test via `release.yml` with `android_only: true`.
3. **P1 — Android R8 Minification & `mapping.txt`:**
   - Once verified on a physical Android device, flip `isMinifyEnabled = true` and `isShrinkResources = true` in `mobile/android/app/build.gradle.kts`, and upload `app/build/outputs/mapping/release/mapping.txt` alongside `backplane-$TAG-android.aab` to Play Console for deobfuscated crash reports.
4. **P1 — Verify iOS `aps-environment` in App Store Archive:**
   - `mobile/ios/Backplane.entitlements` has `aps-environment = development` for local dev. Xcode overrides this to `production` from the App Store distribution provisioning profile during `xcodebuild -exportArchive`. Verify on the next `scripts/ios-archive.sh upload` that the exported IPA's embedded entitlements show `<string>production</string>`.
5. **Done — Windows Azure Trusted Signing wired into `.github/workflows/release.yml`:**
   - Signs all 7 shipped Windows PE binaries (`backplane.exe`, `backplane-hub.exe`, `backplane-gpui.exe`, `backplane-voice.exe`, `backplane-browser.exe`, `backplane-step2glb.exe`, `bp-sh.exe`) **before** `7z a -tzip` using `azure/login@v2` (OIDC, no client secret) + `azure/trusted-signing-action@v0` with RFC 3161 timestamping (`http://timestamp.acs.microsoft.com`), then verifies each binary via `Get-AuthenticodeSignature`.
   - Gracefully gated on `vars.AZURE_TRUSTED_SIGNING_ENDPOINT != ''` so release builds continue cleanly until Azure identity validation completes.
6. **Done — macOS Developer ID Signing & Notarization wired into `deploy/mac/entitlements.plist`, `scripts/mac-app.sh`, `scripts/cef-mac-helpers.sh`, `.github/workflows/release.yml`, and `deploy/install.sh.in`:**
   - Added `deploy/mac/entitlements.plist` (`com.apple.security.cs.allow-jit`, `com.apple.security.cs.allow-unsigned-executable-memory`, `com.apple.security.cs.disable-library-validation`, `com.apple.security.device.audio-input`).
   - `scripts/mac-app.sh` and `scripts/cef-mac-helpers.sh` sign with `--options runtime --timestamp --entitlements deploy/mac/entitlements.plist` when `MACOS_SIGN_IDENTITY` is set (keeping ad-hoc fallback for local dev).
   - `release.yml` imports `APPLE_DEVELOPER_ID_CERT_P12_BASE64` into a temporary keychain (cleaned up in `if: always()`), signs strictly inside-out (`Chromium Embedded Framework.framework` → `Backplane Helper*.app` → CLI binaries → `Backplane.app`), submits with `xcrun notarytool submit --wait`, staples `Backplane.app` (`xcrun stapler staple`), and verifies with `spctl --assess --type execute --verbose=4`.
   - `deploy/install.sh.in` checks whether `Backplane.app` is Developer ID signed/notarized and leaves it unmodified (no bundle mutation or ad-hoc re-signing) so the stapled notarization ticket stays intact.

---

## 3. Maintainer Portal & Account Actions

### A. Shared Web URLs (Required by Both Stores)
- [ ] Publish **Privacy Policy** at `https://backplane.works/privacy` (already referenced in `i18n/en.msg` telemetry notice; must be live HTTPS and return 200).
- [ ] Publish **Support URL** at `https://backplane.works/support` (contact email or support page; required by App Store Connect and Play Console).
- [ ] Publish **Account / Data Deletion** info (since Backplane has no hosted mobile user accounts, state clearly that all pairing tokens and local caches are deleted by unpairing or uninstalling the app).

### B. Apple App Store Connect (iOS)
- [ ] **App Record & Metadata:** Confirm bundle ID (`dev.backplane.mobile` / production ID in `signing.env`), app name (`Backplane`), primary category (`Developer Tools`), age rating (`4+`), Privacy Policy URL, and Support URL.
- [ ] **App Privacy (Nutrition Labels):** Declare **Data Not Collected** for the iOS app itself (all data stays between the phone and the user's self-hosted hub).
- [ ] **Screenshots:** Upload required screenshots for 6.9" / 6.7" iPhone and 13" iPad (since `TARGETED_DEVICE_FAMILY = "1,2"`).
- [ ] **Production APNs `.p8` Key:** In Apple Developer Portal → Keys, create or verify an **Apple Push Notifications service (APNs)** `.p8` key scoped to the production bundle ID (not restricted to another app — see `docs/phone-push.md`), and record `Key ID` and `Team ID` for hub configuration (`push.apns.key`, `push.apns.keyid`, `push.apns.team`).
- [ ] **Export Compliance:** Answer "No" to non-exempt encryption (matches `ITSAppUsesNonExemptEncryption = false`).
- [ ] **App Review Information:** Paste the demo hub pairing link/code (or demo mode instructions) and the Review Notes from Section 4 below.

### C. Google Play Console (Android)
- [ ] **App Record & Play App Signing:** Create the app under `dev.backplane.mobile` and enroll in **Play App Signing** (upload the existing release key or designate it as the upload key; keep a secure offline backup of the keystore).
- [ ] **Store Listing:** App icon (512×512 PNG), feature graphic (1024×500), phone + tablet screenshots, short/full descriptions, Privacy Policy URL, support email.
- [ ] **Data Safety Form:**
  - Does the app collect or share user data? **No** (the mobile app communicates directly with the user's own self-hosted hub over LAN/tailnet; no data is collected by the developer from the Android app).
  - If users enable optional hub-level aggregate telemetry on their desktop hub, that is disclosed in the desktop privacy policy.
- [ ] **Foreground Service Declaration (`FOREGROUND_SERVICE_DATA_SYNC`):**
  - Required by Google Play Policy before publishing any `.aab` that declares `FOREGROUND_SERVICE_DATA_SYNC`.
  - Record a short (<30 s) screen capture showing: (1) starting an agent turn on a paired hub, (2) backgrounding the app, (3) the ongoing status notification ("Working…") keeping the live hub WebSocket open so turn completion / approval alerts arrive, and (4) the notification disappearing automatically when the turn finishes.
- [ ] **App Access Declaration:** Provide demo hub pairing instructions so Play reviewers can test past the pairing screen.
- [ ] **Testing Track:** Upload `backplane-$TAG-android.aab` to Internal Testing first (note: personal Play accounts created after Nov 2023 require 12 opted-in closed testers for 14 days; organization accounts with a D-U-N-S number skip this requirement).

### D. Windows Code Signing (Azure Trusted Signing)
- [ ] **Azure Portal (existing Azure tenant):**
  1. Register the `Microsoft.CodeSigning` resource provider on the subscription.
  2. Create a **Trusted Signing Account** (Basic tier, ~$9.99/mo — includes instant Windows SmartScreen reputation with no hardware USB token).
  3. Complete **Identity Validation** (Organization / Public Trust — requires business registration / D-U-N-S / domain verification; allow 1–3 business days).
  4. Create a **Public Trust** Certificate Profile under the Trusted Signing Account.
- [ ] **Azure Entra ID + GitHub Actions OIDC:**
  1. Create an App Registration in Entra ID with a Federated Credential scoped to `repo:BackplaneWorks/Backplane:ref:refs/tags/v*` (and optionally `environment: release`).
  2. Assign the **Trusted Signing Certificate Profile Signer** RBAC role on the Trusted Signing Account to that App Registration.
  3. Add GitHub Actions **Repository Variables**:
     - `AZURE_TRUSTED_SIGNING_ENDPOINT` (e.g. `https://eus.codesigning.azure.net/` — gates the Windows signing steps in `release.yml`)
     - `AZURE_TRUSTED_SIGNING_ACCOUNT` (Trusted Signing Account name)
     - `AZURE_TRUSTED_SIGNING_CERT_PROFILE` (Public Trust Certificate Profile name)
  4. Add GitHub Actions **Repository Secrets**:
     - `AZURE_CLIENT_ID` (Entra ID App Registration client ID)
     - `AZURE_TENANT_ID` (Azure tenant ID)
     - `AZURE_SUBSCRIPTION_ID` (Azure subscription ID)

### E. macOS Developer ID & Notarization
- [ ] In Apple Developer Portal → Certificates, create a **Developer ID Application** certificate (requires Account Holder role) and export as `.p12`.
- [ ] Add GitHub Actions **Repository Secrets** for signing:
  - `APPLE_DEVELOPER_ID_CERT_P12_BASE64` (base64-encoded `.p12`; gates macOS Developer ID signing in `release.yml`)
  - `APPLE_DEVELOPER_ID_CERT_PASSWORD` (`.p12` export password)
  - `APPLE_DEVELOPER_ID_IDENTITY` (optional; e.g. `Developer ID Application: Backplane Works Inc. (TEAMID)` — auto-detected from the imported `.p12` if omitted; may also be set as a repository variable)
- [ ] Reuse or create an App Store Connect API key (`.p8`) and add GitHub Actions **Repository Secrets** for notarization (`xcrun notarytool submit --wait`):
  - `APPLE_NOTARY_KEY_P8_BASE64` (base64-encoded `.p8` key)
  - `APPLE_NOTARY_KEY_ID` (API Key ID)
  - `APPLE_NOTARY_ISSUER_ID` (App Store Connect Issuer ID)

---

## 4. Ready-to-Paste Store Review Notes

### Apple App Store Review Notes
> **Connecting to a Backplane Hub (Guideline 2.1):**
> Backplane is a companion client for a self-hosted Backplane hardware-development hub running on the user's workstation. For review, connect using the demo hub credentials provided in the Sign-in fields above (paste the pairing link or enter the host address and 8-character pairing code).
>
> **App Transport Security (`NSAllowsArbitraryLoads`):**
> Users connect to their own self-hosted Backplane hub on their private LAN (`192.168.x.x`, `10.x.x.x`) or encrypted WireGuard/Tailscale tailnet (`100.64.0.0/10`) using `http://` / `ws://` without public CA certificates. `NSAllowsArbitraryLoads` is required because iOS `NSAllowsLocalNetworking` does not cover WireGuard CGNAT (`100.64.0.0/10`) tailnet addresses.
>
> **External Checkout Link — Physical Hardware Orders (Guideline 3.1.3(e)):**
> When a user requests manufacturing of a physical PCB or mechanical part designed in their project, the Order card opens a Stripe checkout page in Safari to pay for physical fabrication, components, and shipping. No digital goods, subscriptions, or in-app features are sold through this link; it is strictly for physical hardware delivered outside the app under Guideline 3.1.3(e).
>
> **Bundled SolidCraft 3D Viewer (Guideline 2.5.2):**
> All WebAssembly and JavaScript assets for the CAD/3D viewer are bundled at build time inside `SolidCraftWeb.bundle` and served exclusively from loopback (`127.0.0.1`) with a strict Content Security Policy. No executable code is downloaded at runtime.

### Google Play Foreground Service Justification (`FOREGROUND_SERVICE_DATA_SYNC`)
> Backplane is a companion app for a self-hosted hardware-development hub. Because Android builds do not route private self-hosted hub traffic through a third-party cloud push relay, `LiveService` runs a user-visible foreground service (`dataSync`) **only while one or more AI/CAD tasks are actively running** on the user's paired hub. This keeps the local/tailnet WebSocket connection alive so the user receives real-time task completion and approval notifications, and terminates automatically (`stopForeground` + `stopSelf`, plus Android 15 `onTimeout` handling) as soon as active tasks finish.
