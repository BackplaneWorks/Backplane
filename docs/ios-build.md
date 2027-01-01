# Building the iOS app

The iOS app is native SwiftUI and speaks data/1 to the paired hub (build with
`GPUI_NATIVE DATA_APP`). It has no web view, bridge or Classic screens.

The project uses Xcode 16's synchronized folders
(`PBXFileSystemSynchronizedRootGroup`): every file in `Backplane/`,
`Shared/` and `Island/` is in its target without a `project.pbxproj` entry.
Every build uses `SWIFT_ACTIVE_COMPILATION_CONDITIONS` `GPUI_NATIVE DATA_APP`
(set by `mobile/ios/build.sh`, which passes it for all modes).

## Build it (on the Mac)

Needs Xcode (the scripts use `/Applications/Xcode.app`; the minimum version is
unverified, needs a real iOS build). `mobile/ios/build.sh` has three modes:

- `sim`: a Debug build into `build/dd`, installed and launched
  (`dev.backplane.mobile`) on a booted iPhone Simulator, or the first
  available iPhone, which it boots.
- `device`: a Debug build signed for development, installed with
  `xcrun devicectl` on a connected iPhone (`DEVICE=<id>`, else the first).
  Needs `mobile/ios/signing.env` (never committed) with `TEAM_ID` and
  optionally `BUNDLE_ID` (default `dev.backplane.mobile`).
- `archive`: a signed Release archive exported and uploaded to App Store
  Connect (TestFlight). `signing.env` also needs `ASC_KEY_ID`,
  `ASC_ISSUER_ID`, `ASC_KEY_PATH`; `BUILD_NUMBER` defaults to the date and
  minute. It signs by hand with the `backplane-signing` keychain and
  `~/.bp-sign` when present, else lets Xcode sign. Before it exports, it reads
  the entitlements out of the signed app and extension and stops if either
  holds one its provisioning profile does not. `DRY_RUN=1` does all of this,
  exports to `build/export` and uploads nothing.

Every archive, including a forced upload, runs `scripts/mobile/ios-ship-gate.sh`
from the same source tree before signing. Run that script on a Mac to test
without archiving. A merge needs only its quick part (`docs/ci.md`). It requires Xcode with iPhone 17 Pro,
iPhone Duo and iPad Pro 13-inch (M4) simulators and the software keyboard.
It runs the SwiftUI policy, catalog and unit tests, checks both Debug and
optimized Release launches with a 640 KB stack ceiling, and drives the Debug
app with XCUITest. The large tablet provides a canvas for the three exact
Duo frames. Their top edge stays fixed as the keyboard covers the bottom.
Both phones also run at their native size. Missing devices,
missing results and skipped tests fail the gate. The uploaded device archive
uses the same staged sources, compiled separately for the device SDK.

From a Linux checkout, with the macOS build host (`MAC_HOST` / `~/.config/bp-ci/runners.env`) reachable through
`build/gpui/mac-ssh`:

- `scripts/ios-build.sh [clean|release]` rsyncs `mobile/ios` to
  `~/bp-gpui-ios/ios` and runs a simulator xcodebuild, ends with
  its exit code and names its whole log on the Mac (`ADHOC=1` ad-hoc signs
  the Debug build so the keychain, which holds the pairing, works; `release`
  is an optimised build with `BP_MEASURE`).
- `scripts/ios-archive.sh version|check|upload`: print the resolved version synced
  from the hub (`native/host/Cargo.toml` / release git tags; `MARKETING_VERSION`
  or `BACKPLANE_VERSION` overrides), run a no-signing Release device build to
  see that it compiles, or archive and upload to TestFlight. `mobile/ios/build.sh`
  likewise syncs `MARKETING_VERSION` / `CFBundleShortVersionString` from the hub
  version when run in a repo checkout (falling back to `project.pbxproj` when
  run standalone without env overrides).
  `scripts/ios-archive.sh builds [--max | --build N [--wait S]]` reads what
  App Store Connect holds (build number, version, Apple's processing state,
  the internal TestFlight state). An upload's build number is the Mac's date
  and minute, and always above every build Apple already holds.
- `scripts/ios-testflight-auto.sh`: TestFlight by itself. `main-build.sh`
  starts it for every new tip of `origin/main`; when the tip differs from the
  last uploaded commit under `mobile/ios` or `i18n`, it uploads that tip at
  once with `ios-archive.sh upload` under `mac-heavy`, and asks App Store
  Connect until Apple has processed the build. One upload runs at a time;
  merges that land meanwhile go up together in the next one. `status` shows
  the commit and build uploaded last, `now` uploads main's tip, changed or not,
  `TESTFLIGHT_AUTO=0` in the builder's environment turns it off. Its log is
  `~/.backplane-gpui-dev/testflight.log`.

Other `scripts/ios-*.sh` helpers (run, pair, shots, measure) exist; none is
described here.

## Widgets, the Island and Siri: how they reach the hub

The widget extension has no App Group: the App Store profiles do not hold one.
The app leaves each paired hub's address in the Keychain group
`<TEAM_ID>.<BUNDLE_ID>.shared` (`Shared/SurfaceVault.swift`), which both
profiles already allow through `<TEAM_ID>.*`. A widget, a Live Activity button,
a Control Center control and Siri each open one data/1 socket from their own
process (`Shared/HubWire.swift`), so they show live data with exactly the
Release entitlements. `BPShared` in both Info.plists names the group.

- `Backplane.entitlements`: notifications, time-sensitive alerts, Keychain groups.
- `BackplaneIsland.entitlements`: Keychain groups alone.
- `BackplaneCarPlay.entitlements`: the first, with CarPlay's voice conversation key.

- `Share.entitlements`: Keychain groups alone.

## Share to Backplane

`BackplaneShare` (bundle id `<BUNDLE_ID>.share`, `Share/`) needs its own App
Store profile. `build.sh archive` looks for
`~/.bp-sign/share.mobileprovision` each time:

- It is there, fits `<TEAM_ID>.<BUNDLE_ID>.share` and has not expired: the
  extension is signed with it, embedded and checked like the others.
- It is not: the archive is made without the extension and says why. The app
  looks for `PlugIns/BackplaneShare.appex` in itself and mentions sharing only
  when it is there.

The Simulator build always embeds it (`BP_SHARE` in the project). To turn it on:
register the App ID `<BUNDLE_ID>.share`, make an App Store profile for it with
the same distribution certificate, and save it under that name on the Mac.

## CarPlay

Apple grants CarPlay for each app, and the App Store profile does not hold it
today. `build.sh archive` looks in the profile: without
`com.apple.developer.carplay-voice-based-conversation` it signs
`Backplane.entitlements`, sets `BPCarPlay` to `NO`, and Settings says the car is
not available. The Simulator build always signs for it.

To turn it on:

1. The account holder asks at <https://developer.apple.com/contact/carplay/>
   for the voice-based conversational app category.
2. Once granted, add CarPlay to the App ID and make a new App Store profile
   with the name `build.sh` uses.
3. Put the profile on the Mac and run `DRY_RUN=1 mobile/ios/build.sh archive`. It
   prints whether it signed for CarPlay; `CARPLAY_ENTITLEMENT=0` leaves it out.

## Test on a real iPhone

Pair against a hub on the tailnet with a few threads, then check. Everything
below is unverified, needs a real iOS build:

- [ ] A fresh install pairs (scan the QR in Settings → Machines, a
      `backplane://pair` link from the Camera app, or a pasted link).
- [ ] Kill the app and open it: still paired.
- [ ] Notifications arrive when a turn ends, and tapping one opens that thread.
- [ ] Live Activity / Dynamic Island while a turn runs; a tap opens the thread.
- [ ] Keyboard: the composer stays above it; rotate to landscape and back.
- [ ] Attach a photo and a file from the composer.
- [ ] Several hubs: pair a second one and switch between them.
- [ ] Revoke this phone in Settings → Machines on the computer: the app asks
      for a new invitation.
- [ ] Dark and light appearance.
