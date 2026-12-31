# Streamer mode (desktop client)

While on, the desktop client draws no identifier of the person: for screen recordings and streams. Settings → General → Streaming → Streamer mode, the
palette ("Streamer mode"), and the top bar's mark (a click turns it off) switch it.

## What is hidden

`native/gpui/src/streamer.rs` (`Masker`), a pure function with tests, applied to every string gpui lays out (the vendored gpui's text
filter, `native/gpui/vendor/gpui/PATCH.md`), to editable fields and the terminal (same length, `*`), and to the KiCad pop-out's window title:

| What | Drawn |
|---|---|
| any email address (`git@` remotes stay) | `•••@•••` |
| any home folder: `/home/NAME`, `/Users/NAME`, `C:\Users\NAME`, and this machine's and the hub's own | `~` |
| machine and host names the hub knows (linked machines, tailnet peers, this host) and this computer's; generic names like `desktop` stay | `machine` |
| a login name (`h@` before a host; whole words when 4+ letters) | `user` |
| `*.ts.net` names | `•••.ts.net` |
| IPv4 (with `:port`; loopback stays) and IPv6 addresses | `•.•.•.•` |
| account labels (Claude/Codex profiles) | `account N` |
| key-shaped tokens (`sk-`, `ghp_`, `tskey-`, `AKIA`, `Bearer …`), a link's `token=`/`invite=`/`code=` value, a pairing or sign-in code after "code", phone numbers | `•••` |
| Settings' pairing QR code and its short code | "The code is hidden in streamer mode." |

The identifiers come from the hub (`privacy.ids`, `native/host/src/settings/privacy.rs`) and from this computer. Secret values in the vault are
masked by the hub itself before anything reaches a client (`settings/mask.rs`), streamer mode or not. Not hidden: pictures (screenshots in a
thread, the Browser tab's page, the 3D and board views) and the embedded KiCad's own window, which draws itself.

## Turning on by itself

| Platform | Seen | Not seen |
|---|---|---|
| Linux | a portal screen cast (a running PipeWire `Video/Source` with no device: GNOME, KDE, wlroots), by `pw-dump` when its monitor names a video source, every 4 s during a cast or without a monitor, and once a minute; on by default | X11 capture (OBS's XSHM Screen Capture, ffmpeg x11grab): use the recording-app check |
| all | opt-in: a known recording app running (OBS, SimpleScreenRecorder, Kazam, vokoscreen, Peek, Kooha, GPU Screen Recorder, wf-recorder, ffmpeg grabbing; Loom, ScreenFlow, CleanShot, Kap, Ecamm; Streamlabs, XSplit, Bandicam, Camtasia) | whether it is recording now |
| macOS, Windows | only the recording-app check | the OS tells no app that the screen is captured |

Turned off by hand while auto-detect sees a capture, it stays off until that capture ends or another starts.

## Phones

Use Settings → General → Streaming → Streamer mode. The badge turns it off. The two phones share
the hub's `privacy.streamer` setting. Desktop and web retain their local switches.

The data/1 hello includes a boolean `streamer`. A native phone calls `streamer.set`
with a boolean `on`. Every connected phone gets a `streamer` frame with the current
value, including before it subscribes to lists. Each phone remembers its own choice
per hub and retries an unacknowledged change at the next supported hello. Older
hubs support local masking only. An offline phone cannot change the content of
pushes already dispatched by the hub.

Both phones mask the strings displayed in their native views and cache the
identifier inventory per hub. The original data stays available for actions, links
and copying. Pairing codes, QR views and terminal surfaces have a separate
cover that can be lifted intentionally. A screen capture starting on iOS turns
the setting on. The phones suppress local notification previews and the hub
replaces push titles and bodies. iOS covers the app when inactive. Android
excludes the app from recent-task screenshots on API 33+ and uses a secure
window while paused or on older systems.

Pictures, embedded web pages and text actively being edited can still contain
personal information. Check them before sharing.

For simulator checks, run `bun test/phone/streamer-hub.ts` and pair an isolated
test device to the loopback fixture on port 4871. Use adb reverse on Android.
POST to `/on` or `/off` to exercise changes from another client. The fixture has
synthetic messages and no agent or account access.

Rig: `scripts/desktop-streamer-shot.sh CLIENT HUB ASSETS OUTDIR` shoots the thread, account menu, Settings and Accounts, off and on.
