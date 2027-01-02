# Size matrix

Layout bugs (the model picker overlapping and not reflowing) passed every functional row because the rows ran at one window size. This adds a size and text-scale dimension to the e2e, with automatic layout checks, on every client.

## The matrix

`test/e2e/layout/sizes.json`.

| Client | Sizes | Text |
|---|---|---|
| Desktop (Linux, Windows, macOS) | 800×600, 1024×640, 1280×720, 1366×768, 1440×900, 1920×1080, 2560×1440, 3840×2160, hidpi 2880×1920 (scale 2: a 1440×960 window), and windows tiled on a 1080-line screen: 640×1080, 960×1080 | 80, 100, 125, 160 % (`text_pct`, this device's own setting); every size from 80 to 160 % at 1280×720 and 1920×1080 (`text_all_at`) |
| iOS simulator | iPhone SE (3rd generation), iPhone 16, iPhone 16 Pro Max, iPad (10th generation) | portrait and landscape |
| Android emulator | small 360×640 dp, regular 411×891, large 480×1040, tablet 800×1280 | portrait and landscape |

2560×1440 and 3840×2160 run on Linux only (a virtual display of that size; the Windows and macOS runners have smaller desktops). Linux runs the HiDPI case with a real scale (sway output `scale 2`, or Xft.dpi 192 on Xvfb). Windows and macOS run it at its 1440×960 logical size; the machine's own scale applies.

## What is checked

The client records every painted text run, every named box (`div().id(..)`) and every opaque box (`BACKPLANE_GPUI_AUDIT=1`, `gpui::audit`, a patch in the vendored gpui). The script step `{"audit": "<screen>"}` writes the last frame as an `audit` metric; `test/e2e/layout/check.py` judges it (pure, `python3 check.py` is its self-test):

| Rule | Fails when |
|---|---|
| `overlap` | two text runs share visible area (a run an opaque box covers is dropped first, so a modal does not overlap the timeline under it) |
| `clip-x` | a text run reaches past the left/right edge of what clips it (cut off with no ellipsis, or off the window) |
| `clip-y` | a text run reaches past the window's top or bottom outside a scroll box |
| `offscreen` | a box the screen must keep on screen (a popover) is not entirely in the window |
| `missing` | a box or text the screen must show is not painted (the model list) |
| `min-width` | a box is narrower than its screen's minimum (`picker-list` 160 px) |
| `hscroll` | a box is wider than the window |
| `void` | a message's bubble goes on under its last line: its row was given more height than it draws |
| `bubble-w` | a message's bubble is wider than its 640 px cap |
| `crushed` | a text has room for a letter or two a line: something beside it took its width |

Text inside a box that scrolls sideways is not judged by `clip-x` (`sx` in its record): its end is reached by scrolling.

Findings already in `test/e2e/layout/known.json` (`rule|text`) are reported but do not fail; anything else fails. A new platform's first run records its baseline with `--allow-known`; the list only shrinks afterwards.

Not seen by the checks: icons and boxes without text (an icon drawn over a label), and the 3D/board canvases. The screenshots and the contact sheet are for those.

## In the merge gate

`native/gpui/src/screens/size_matrix.rs` runs the same judge in the client's unit tests, so in every PR that touches the client (`scripts/land-gate.sh`), in about 30 s and with no display, GPU or hub. The whole client is laid out and painted with its real fonts into windows that draw nowhere (`gpui::enable_headless_windows`), each screen from the picture a real hub made of it (`test/e2e/layout/pictures.json`): the screens with a `gate` key in `scenarios.json`, the sidebar's fold, the model picker and the palette, at 1280×720 to 3840×2160 and halves and thirds of a screen, at 80, 125 and 160 % (every text size at 1366×768 and 960×1080). It has no baseline: a finding fails. Each screen names something it must show (`present` and `text` in `scenarios.json`, `gate_present` for this gate alone), so a fixture that no longer fills its screen fails instead of finding nothing.

- One run: `cd native/gpui && ../../scripts/cargo-q test size_matrix`. `BP_SIZE_MATRIX_KEEP=DIR` keeps the frames; `python3 -I test/e2e/layout/check.py --judge DIR/frames.jsonl` judges them again.
- The same screens are drawn in Studio by `every_screen_fits_in_studio`; its frames are `frames-studio.jsonl`, judged with `--judge-studio`.
- The hub's picture changed shape, or a screen is new: give its scenario a `gate` key and make the pictures again with `scripts/e2e-sizes.sh --sizes 1280x720 --text 100 --pictures test/e2e/layout/pictures.json OUT`. They come from a made-up home; its paths are written as `/home/user/rows`.
- `scale.rs` has a test that no text is written in plain pixels: text that does not go through `scale::tpx` keeps its 100 % size beside text that grows.

It does not see what only a running client has: the pages' own data (a board's drawing), the terminal, the native editors, menus opened by a press. Those are the matrix's.

## Screens

`scenarios.json`: home with long titles, sidebar fold, the model picker (open), the command palette, thread menu, hub picker, Improvements, Settings (every page: the hub's, Keyboard, Accounts and Hubs; Notifications and Mouse and trackpad again with Advanced open), the viewers (Board, Schematic, 3D, Mech, Files, Diff, Review, Terminal) a thread with a streaming turn, and one with short replies under long quotes, a table and code.

## Running it

- Here: `scripts/e2e-sizes.sh [--quick] [--sizes ..] [--text ..] [--only ..] [--jobs N] [OUT]` (headless sway + grim here; Xvfb + i3 + lavapipe where there is no sway, as in CI). `scripts/e2e-linux.sh` runs it as its `sizes` driver (`E2E_SHORT=1` is the quick set; `NO_SIZES=1` skips it).
- Windows, macOS: `python3 test/e2e/layout/matrix.py --platform windows|mac --client .. --hub .. --assets .. --out ..` inside the desktop session.
- CI: `.github/workflows/e2e-sizes.yml`, on main every night and by hand, not for pull requests.
- Output: `OUT/<size>-t<pct>/{shots/*.png,findings.json,audit.jsonl,client.log}`, `OUT/report.md`, `OUT/contact-<size>.png` (one sheet per size).

## The seeded bug

At 1280×720 and text 80 %, before 838cb1a7f the picker's header labels (EFFORT and ↑↓) overlapped, the ☆ buttons overlapped the model names and the model column was about 50 px wide: `overlap` and `min-width` on the `picker` screen. After the fix the screen is clean.

## Phones

The same rules, judged on the view tree (`test/e2e/layout/android_check.py`, pure, `python3 android_check.py` is its self-test; `ios_check.py` feeds the iOS accessibility tree through it with a 44 pt target instead of 48 dp). Findings have `check.py`'s shape (`rule`, `scenario`, `text`, `detail`).

| Rule | Fails when |
|---|---|
| `overlap` | two labels of one window share visible area (a merged parent and its children are one thing; a surface bigger than 30 % of the screen is not a label) |
| `clip-x` / `clip-y` | a node reaches past its parent's or the screen's edge outside a scroller / past the screen's top or bottom |
| `touch` | an enabled clickable is under 48 dp (Android) or 44 pt (iOS) in width or height |
| `hscroll` | a node wider than the screen |
| `offscreen` | a popup or dialog window is not entirely on the screen |
| `missing`, `no-frame` | text the screen must show is not in the tree; the control to reach the screen is not found, or the app has no window |

A dialog Compose draws inside the activity's window leaves the page under it in the tree with cut bounds: a scenario with `"modal": true` judges only what follows the page. Not seen: icons and canvases without a description, text cut with an ellipsis (the tree holds the full string). The screenshots and the contact sheet are for those.

### Android

The driver in `test/e2e/layout/android.py` walks the 24 screens in `android_scenarios.json`. It covers Welcome, pairing by link or code, the Crew, Focus and Projects sections of Home, a project, the hub picker, new and existing threads, model selection, menus, deletion confirmation, Viewer, streaming, the keyboard, bots, rooms and Settings. The `bench` capture follows Home down to the actual project row. The hub in `android-fixture.mjs` uses a temporary home and stand-in agents.

CI requests three pages of scrolling. The driver takes extra samples to find landmarks and verify clipped touch targets. Only a matching fully visible control on another page can clear a scroll-edge finding. The baseline in `android-known.json` only shrinks. Run `python3 test/e2e/layout/test_android.py` for offline navigation and viewport regressions.

Sizes from `sizes.json` (`wm size` and `wm density`), portrait and landscape (`user_rotation`), font scale 0.85, 1.0 and 1.3 (`font_scale`); the emulator is put back as it was.

```sh
scripts/android-emu.sh start                              # an emulator (EMU_PORT=5586: its serial is emulator-5586)
(cd mobile/android && ./gradlew assembleDebug)            # the app
python3 test/e2e/layout/android.py --out OUT --serial emulator-5586 --hub target/debug/backplane-hub --apk mobile/android/app/build/outputs/apk/debug/app-debug.apk \
    [--quick] [--sizes small,tablet] [--orient landscape] [--font 1.3] [--only thread,picker] [--shard i/n] [--pages 3]
```

Output: `OUT/<size>-<orient>-f<font>/{shots,trees,findings.json}`, `OUT/report.md`, `OUT/contact-<size>.png`. The Pixel is not used. CI: `android-build` (hub and APK once) and `android` (one shard per size and orientation, fonts inside; the quick set is regular portrait 1.0 and small portrait 1.3).

### iOS

`test/e2e/ios/UITests/LayoutTests.swift` (`LayoutAudit.testLayout`: home, thread, composer with the keyboard, model picker, a streaming turn, viewer, Settings, hubs, Accounts, pairing; each screen's element frames from the accessibility snapshot and a screenshot), `test/e2e/ios/layout.sh` (per simulator, orientation and Dynamic Type size: `simctl ui content_size`, the launch argument `UIPreferredContentSizeCategoryName`, `XCUIDevice.orientation`) and `layout/ios_check.py` (the judge). On the Mac, under the `mac-heavy` lock: `HUB_HOST=.. HUB_PORT=.. HUB_TOKEN_FILE=.. test/e2e/ios/layout.sh [--sims ..] [--orient ..] [--text L,XXXL,AX3]`. CI runs one `ios` shard per simulator. A failed XCUITest or missing Home, thread or keyboard-open composer capture fails the shard even if the remaining frames have no findings. The app controls above the keyboard are checked. Controls inside the iOS software keyboard are excluded.
