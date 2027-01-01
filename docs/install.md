# Installation

## Linux

```sh
{ curl -fsSL https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh 2>/dev/null || wget -qO- https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh; } | sh
"$HOME/.local/bin/backplane-app"
```

The line takes curl where there is one and wget where there is not (a stock Ubuntu desktop has wget and no curl; macOS has curl and no wget); the installer downloads with whichever it finds, and so does the KiCad install.

x64 and arm64. It lays the release out for the guard (docs/deploy.md): the build in `~/.local/share/backplane/builds/<tag>/`, `CURRENT` naming the one that runs, and the guard at `~/.local/share/backplane/backplane`, linked as `backplane` in `~/.local/bin` beside `backplane-app` (the desktop app). It adds Backplane to your applications menu, on macOS as Backplane.app in `~/Applications` (`BACKPLANE_NO_DESKTOP=1` skips that). The desktop app starts its home's hub under the guard, which keeps it up to date from signed releases, takes each new build on probation and goes back when one fails (`backplane hub status`, `restart`, `rollback`). `BACKPLANE_NO_DESKTOP_APP=1` installs the hub alone and starts the guard at once (home `BACKPLANE_HOME`, default `~/.backplane/hub`; port `BACKPLANE_PORT`, default the first free from 3800); `BACKPLANE_START=1` starts it with the desktop app too. Run the installer again while the guard runs and it hands the new build to the guard, on probation. Add `~/.local/bin` to your `PATH` if asked.

A desktop app set up to use a hub on another machine runs no guard of its own, so it keeps its own build up to date. It follows the hub's update channel, checks the signed release feed at launch and every six hours, stages a newer release beside the one it runs, and offers Restart to update in the sidebar (or uses it the next time Backplane opens). The sidebar also says when the app and the hub run different versions. It makes that build the current one only once its first window frame has presented, and a build that fails to start is marked bad and never tried again; on Windows, installing a newer unpacked release over an unguarded install also runs a tracked trial so `CURRENT` advances cleanly. Settings → About shows this device's app beside the remote hub's version, with Check now and its own channel (docs/deploy.md, "A desktop app on another machine's hub"). `BACKPLANE_NO_UPDATE=1` turns it off.

## macOS (Apple silicon)

Backplane runs on Macs with Apple silicon (M1 or later) and macOS 13 or later; Intel Macs aren't supported, and the installer says so on one. The Backplane KiCad it installs needs macOS 15 or later; on an older macOS, Settings → Editors says why.

Download [`backplane-v<version>-darwin-arm64.dmg`](https://github.com/BackplaneWorks/Backplane/releases/latest), open it, and drag **Backplane** to **Applications**. Eject the disk image and open **Backplane** from Applications.

If you can’t write to Applications, drag the app to `~/Applications` instead. The first launch installs the bundled build in `~/.local/share/backplane/builds/<tag>` and adds `backplane` and `backplane-app` to `~/.local/bin`. It needs no Terminal command or administrator password. A newer disk image can upgrade this installation. The launcher follows `CURRENT` when it already names an equal or newer build. Automatic updates leave the app bundle in place so the client and its hub keep the same macOS privacy identity. The default hub home is `~/Library/Application Support/Backplane/hub`.

For a CLI or headless installation, use the [Linux installer command](#linux) above. On macOS, `install.sh` installs a small launcher in `~/Applications` unless you set `BACKPLANE_NO_DESKTOP=1`. Set `BACKPLANE_NO_DESKTOP_APP=1` for the hub alone. The installer and the disk image launcher honor `BACKPLANE_PREFIX` and `BACKPLANE_BIN`.

**Documents, Desktop and Downloads.** The first time Backplane opens one of them (a project you add there, or the folder picker going in), macOS asks whether *Backplane* may; the hub, the guard and the agents run under that answer. Allow it and the project opens. If you said Don't Allow, Backplane says so in the picker or the Files tab ("macOS hasn't given Backplane access to Documents: allow it in System Settings → Privacy & Security → Files and Folders"): turn Backplane on there, under Documents Folder, and try again. Started from a terminal (`backplane-app`), macOS asks for the terminal instead.

<details>
<summary>Gatekeeper</summary>

While Apple reviews our Developer ID organization enrollment, builds are ad-hoc signed and unnotarized. If Gatekeeper blocks a download you trust, try opening Backplane once, then choose **System Settings → Privacy & Security → Open Anyway**.

</details>

## Windows (x64, experimental)

Download `Backplane-Setup.exe` from the [latest release](https://github.com/BackplaneWorks/Backplane/releases/latest) and open it. It installs for your user, without administrator rights and with nothing to choose, then opens Backplane. The installer is not signed yet, so Windows SmartScreen warns the first time: **More info → Run anyway**. `Backplane-Setup.exe /S` installs silently and opens nothing. Git for Windows is needed (see below).

To remove it: Windows **Settings → Apps → Backplane → Uninstall**. That stops the hub and any running agents and removes Backplane with the KiCad and SolidCraft it installed. Your projects, threads and settings stay in the hub's home (below). With `BACKPLANE_PREFIX` set (below), the installer uses that folder.

### From the zip

Releases up to 0.17.5 have no installer; the zip is also what Backplane's own updates use. Download `backplane-<tag>-windows-x64-native.zip`, extract the **whole** archive into a folder, and run `backplane-gpui.exe`. The exe is not signed yet, so Windows SmartScreen warns the first time (see below). The first run asks **Install Backplane to %LOCALAPPDATA%\Backplane? (needed for updates)**: Install copies the release to `<prefix>\builds\<tag>`, puts the guard (`backplane.exe`, which updates, restarts and rolls back the hub) at `<prefix>`, adds **Backplane** to the Start menu and starts from there; the folder you extracted can then be deleted. Not now runs it from the extracted folder, without updates, and asks again next time. Git for Windows is needed (the hub's shell commands use its `sh`); use setup for agent CLIs and Settings → Editors for KiCad and FreeCAD. Closing the window leaves the hub running.

To keep Backplane's builds, updates, managed runtimes (KiCad, SolidCraft, tscircuit), managed tools, downloads, caches and desktop CEF browser profile off `C:`, set `BACKPLANE_PREFIX` to a dedicated absolute Windows folder (for example `D:\Backplane`, not a drive root or shared folder) before installing and running, or install headlessly with `backplane-gpui.exe --install D:\Backplane` and launch `D:\Backplane\backplane.exe` (passing a custom directory to `--install` skips updating the Start-menu shortcut; set `BACKPLANE_PREFIX` and run `--install` with no argument, or use the first-run Install prompt, to update the Start-menu entry too). `BACKPLANE_PREFIX` defaults to `%LOCALAPPDATA%\Backplane` when unset, and is separate from `BACKPLANE_HOME` (the hub's projects, threads, settings, and hub browser profile; default `%APPDATA%\Backplane\hub`). To relocate an existing installation, stop the running hub (`backplane.exe hub stop`), install into the new prefix (with `BACKPLANE_PREFIX` set so the Start-menu shortcut updates), and launch `<new-prefix>\backplane.exe` so the guard, updates, and managed runtimes all use the new folder.

See [Uninstall Backplane](#uninstall-backplane) before removing files.

## From 0.14

Close 0.14 and install Backplane as above. On the same computer, open **Settings → About → Setup & migration → Import from 0.14**. Choose **Count**, then **Import** to copy your work without keys or sign-ins. See [what comes across](IMPORT-0.14.md). Link your other computers again under **Settings → Machines**.

## What each platform's archive carries

Every archive holds the hub, the desktop client, the guard, `backplane-voice` (dictation), `backplane-browser` (the Browser tab's helper), `backplane-step2glb` (STEP to GLB with OpenCascade, natively: no FreeCAD needed) and `assets/` with the generated icons and cat rigs; `release.yml` fails a build that misses any. The client also has the embedded Chromium (feature `cef`) with its runtime beside it: on Linux `libcef.so`, the `.pak` files, `icudtl.dat`, `v8_context_snapshot.bin` and `locales/`; on Windows the same with `libcef.dll` and `chrome_elf.dll`; on macOS `Chromium Embedded Framework.framework` and the `Backplane Helper*.app` helper apps, beside the client. The macOS archive also holds `Backplane.app` (`Contents/MacOS/Backplane`, the launcher; `Contents/Info.plist`, bundle id `works.backplane.gpui`; `Contents/Resources/Backplane.icns`; ad hoc signed), which install.sh copies to `~/Applications`; `release.yml` checks it is there and signed, and that every Mach-O in the archive asks for macOS 13.0 at most. The Browser tab is that Chromium inside the window on every platform.

## Phones

- **iOS:** public TestFlight invitations are not open yet (TestFlight builds are currently internal-only while App Store review is pending). Until public TestFlight or App Store distribution is live, you can build and install the app on your own iPhone from source with Xcode (a free Apple account works, with 7-day re-signing, or a paid Apple Developer account) — see [docs/ios-build.md](ios-build.md).
- **Android:** download the signed APK from the release and install it.

To pair a phone or another browser, open **Settings → Machines → Add a device** and use the pairing link, the QR code or the short code. The same menu lists paired devices and revokes them.

## First run

You need at least one agent CLI (`claude`, `codex`, `grok` or `muse`; Antigravity installs from Settings), KiCad for board work and FreeCAD for mechanical work. An agent sees a schematic or a 2D board as a picture (`viewer_render`) with nothing more to install: the hub draws it. Only for a drawing the hub cannot make itself does it use an SVG converter, if one is on its `PATH`: `rsvg-convert`, `resvg`, CairoSVG for Python 3, Inkscape or ImageMagick. `BACKPLANE_SVG_BUILTIN=0` in the hub's environment uses only those.

**Anonymous usage counts.** On builds that can send them, sharing is on by default. In the first step, open **More options → Share anonymous usage → Off** to turn it off before finishing. Leaving it on when you finish setup lets sending begin, even if you never open More options. On an existing installation, sending can begin as soon as any client displays the one-time notice, before you answer it. You can turn sharing off at any time under **Settings → About → Privacy → Share anonymous usage**. See [telemetry](telemetry.md).

Treat pairing links and QR codes as credentials. Browser pairing exchanges the fragment for an HttpOnly, SameSite=Strict cookie (Secure over HTTPS), then removes the fragment; existing browser tokens migrate out of local storage after a successful exchange. Native phone clients retain their pairing-link protocol. Every client needs the pairing credential, on this machine too: the desktop app reads the hub's token from its home (`<home>/token`, readable only by your user), and a browser on this machine pairs like any other (a pairing link from Settings, or `backplane` opening it on an install without the desktop app). Full Access runs agent tools with your user’s access; choose a more restrictive thread permission mode when wanted. Pairing controls access to the hub, and does not provide OS isolation for a Full Access agent.

The hub preserves the existing `<home>/token` file byte for byte, including a symlink to a regular file. As before, surrounding whitespace is ignored for pairing. Empty, unreadable or non-regular token files stop startup with an error instead of generating a replacement. Restore the original token from backup to retain paired clients. On Unix the opened file is restricted to mode 0600; Windows access control comes from the home folder's ACL; POSIX mode bits do not establish a private Windows ACL.

A missing token is created exclusively at mode 0600, without requiring hard links. An interrupted creation keeps `token.backplane-creating` and refuses startup. Preserve both files and recover the original credential before resolving that marker; do not remove an existing token to silence the error. The normal home lock serializes startup. Filesystems must support exclusive creation and file flushing; Unix directory flushing is checked too. Windows power-loss durability, native ACL behavior and network filesystem guarantees require platform qualification.

## Uninstall Backplane

Save your work and let background jobs finish. Choose **Quit Backplane** from the tray or menu bar. Closing the window leaves the hub running. To stop a local hub from a terminal, run `backplane hub stop` before removing the program. On Windows, use `"%LOCALAPPDATA%\Backplane\backplane.exe" hub stop` in Command Prompt if installed there, or the same command with your `BACKPLANE_PREFIX` folder.

**Keep your data.** Projects stay in the folders you chose. The hub keeps threads, settings and keys in `~/.backplane/hub` (Linux), `~/Library/Application Support/Backplane/hub` (macOS), `%APPDATA%\Backplane\hub` (Windows) or your custom `BACKPLANE_HOME`. Reinstall with the same home to use those records again. Keep the window settings and drafts too, on Windows in `%APPDATA%\backplane-gpui`.

Check each location before moving files to the Trash or Recycle Bin. If a folder also contains your work or another program, remove only the items you recognise as part of this installation.

- **AUR**. Remove the package with your package manager.
- **Windows**. Installed with `Backplane-Setup.exe`: use **Settings → Apps → Backplane → Uninstall**, which keeps your data and any `altium` folder. An install from the ZIP has no entry there. Remove the shortcut `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Backplane.lnk` and the installed program files under `%LOCALAPPDATA%\Backplane` or your `BACKPLANE_PREFIX` folder. If that folder also holds unrelated files, remove only Backplane's own: `builds`, `CURRENT`, `BAD`, `app-update`, `backplane.exe`, `kicad`, `solidcraft`, `tscircuit`, `tools`, `downloads`, `altium`, `cache`, `cef-gpui-profile`, `cef-runtime`, `chrome`, `toast-icon.png`. Check the original ZIP extraction folder separately.
- **macOS**. Move Backplane.app from Applications or `~/Applications` to the Trash. This leaves the user installation described below.
- **Linux and macOS**. Check `~/.local/share/backplane` for the program and its builds, plus the launchers `~/.local/bin/backplane` and `~/.local/bin/backplane-app`. On Linux also check `~/.local/share/applications/backplane.desktop` and `~/.local/share/icons/hicolor/scalable/apps/backplane-desktop.svg`. For a custom installation look for those items under your `BACKPLANE_PREFIX`, `BACKPLANE_BIN` and `XDG_DATA_HOME` paths.

For the default Linux or macOS installation only, check that the paths below contain only files from the installer. These commands remove all installed builds. If you chose a custom folder or share any of these paths, inspect it by hand and remove only the Backplane files you recognise.

```sh
rm -rf ~/.local/share/backplane/builds
rm -f ~/.local/share/backplane/CURRENT ~/.local/share/backplane/backplane
rm -f ~/.local/bin/backplane ~/.local/bin/backplane-app
```

On Linux only, also remove the default menu entry and icon.

```sh
rm -f ~/.local/share/applications/backplane.desktop
rm -f ~/.local/share/icons/hicolor/scalable/apps/backplane-desktop.svg
```

## Troubleshooting

**Linux: agents and memory scopes.** On Linux the hub starts each agent, each `work_run` job, the embedded KiCad and the browser helper in a systemd scope of its own (`systemd-run --user --scope`), so a runaway process is killed alone and not with the hub (docs/HUB-RESILIENCE.md). At start the hub makes one test scope and keeps only the properties your systemd accepts: systemd takes `OOMPolicy` for a scope from 253, and in 252 only from a later point release (Debian 12's 252.39 has it; Ubuntu 22.04's 249, Debian 11's 247, Ubuntu 20.04's 245 and Debian 10's 241 do not, and are never asked for it), and systemd before 248 has no `ManagedOOMPreference`. The hub log says what it found, for example `memscope: agents and jobs run in scopes of their own in bpagent.slice (...; systemd 249; without OOMPolicy=continue (not supported here))`. Where no scope can be made (no `systemd-run`, no user session bus, no user systemd as in many containers and WSL, a distribution without systemd), agents start without one and the log says so once: `memscope: off (...)`. If a scoped start still fails (the user manager went away), that agent starts again without a scope, and every later one does too until the hub restarts. 0.16.0 had none of this, and on those systems every turn failed with "agent exited with code 1" or `Unknown assignment: OOMPolicy=continue`.

`BACKPLANE_NO_SCOPE=1` turns scopes off by hand (`BACKPLANE_NO_SCOPE=1 backplane-app`, or in the environment the guard starts the hub with). You should not need it any more; if you do, please report the hub log's `memscope:` lines.

Nightly builds of `main` are prereleases on the [Releases](https://github.com/BackplaneWorks/Backplane/releases) page, each with its own installer: `{ curl -fsSL https://github.com/BackplaneWorks/Backplane/releases/download/<tag>/install.sh 2>/dev/null || wget -qO- https://github.com/BackplaneWorks/Backplane/releases/download/<tag>/install.sh; } | sh`.
