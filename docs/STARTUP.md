# Start-up: checkpoints, not folds

The hub used to read the whole log several times at start (the line index, the read model, the policies' state, the agents' and bots' worlds, the wake book, the command fold, the far feed and the peer table). On the 1.69M-event copy that was about 7 s to `/hello` and about 410 MB idle. Each of those is a deterministic function of the first N lines, so each is now saved with N and a fingerprint of the log at N, and a start folds only the lines past N.

## What is saved (`<home>/ckpt/`)

| file | holds | written by |
|---|---|---|
| `index.bin` | offset and length of every line (`Store`) | `Store::save_index` |
| `model.bin` | the read model: entry indexes, threads, projects, settings (`Model`) | `Model::save` |
| `state.json` | the policies' lean fold (`State`), which the native sidebar draws from | `statehost::refresh_state` |
| `agents.json`, `bots.json`, `commands.json`, `wakes.json`, `feed.json`, `peers.json` | the other folds | each module's `save`, registered with `ckpt::register` |

A checkpoint is used only when its version and its fold stamp match, it covers no more lines than the log has, and the fingerprint of the log at its line count (the count, the first line, the line it ends on; for the index, hashes of the first and last 4 KB it covers) is what it was when saved. The body has to be as written too: `index.bin` and `model.bin` hold a sum of theirs, and every JSON one starts with a sum of all that follows it (`ckpt::write_summed`; 28 ms for the 180 MB of a big home). Anything else is ignored and the fold runs over the whole log as before. Files are written beside and renamed, never in place: the guard keeps hard links to them while an update is on probation (`docs/HUB-RESILIENCE.md`). Delete `ckpt/` any time; the next start folds everything and the files come back.

## Which fold wrote a checkpoint

`ckpt::VERSION` says what a file looks like. It says nothing about what is in it: two builds with different folds read the same log differently, and a checkpoint from the other one would be trusted for ever, losing whatever that fold did not keep. So each checkpoint also carries a stamp, a hash of the code its fold is made of, and a start ignores one that does not match and folds the log again. Nobody bumps anything. `build.rs` computes the stamps from the lists in `src/fold_inputs.rs`; comments, blank lines and test modules do not count. The versions of `serde` and `serde_json` in `Cargo.lock` and the features asked of them are in every stamp (`DEPS`): they read and write every line and value.

| Checkpoint | Stamp covers (from `src/`) |
|---|---|
| `model.bin` | `model.rs` |
| `state.json` | `state/*.rs`, `shelf.rs`, `signal.rs` |
| `commands.json` | `commands/fold.rs`, `session/event_type.rs` |
| `agents.json` | `agents/world.rs`, `agents/lines.rs`, `agents/bg.rs`, `session/event_type.rs` |
| `bots.json` | `bots/world.rs`, `bots/mail/mod.rs`, `bots/mail/mailbox.rs`, `session/event_type.rs`, and all of `state.json`'s |
| `wakes.json` | `agents/wake.rs`, `session/event_type.rs` |
| `feed.json` | `net/feed.rs`, `net/far.rs` |
| `peers.json` | `net/peers.rs`, `net/machines.rs` |

`index.bin` has no stamp: it records where lines are, and no fold is in it. A stamp must cover everything its fold's output depends on, and leans towards too much, since a needless refold costs seconds and a missed one loses state. `fold_inputs::tests::every_fold_reach_is_an_input_or_written_down` walks every input and fails on any `crate::`, `super::` or `mod` reach that is neither an input nor listed in `NOT_INPUT` with its reason, so a fold cannot take on a new helper unnoticed. It follows `#[path]` too, asks about compiled-in files (`include_str!`) and about every crate an input uses. It reads paths, so what it cannot see is a change of behaviour through a reach already written down as not an input: keep those lists to code the fold really does not run.

`fold_golden` finds that case by what the folds do. It folds one fixed generated log (24,000 lines, every event a fold reads) and holds each result against `src/fold_golden.txt`, which has the stamp and the result side by side. Another result under the old stamp fails and names the gap. Another result under a new stamp fails too, and prints the line to put in the file: that is what a change to a fold looks like in a review. A new stamp with the old result passes. `index.bin`, `search.bin`, `recall.json` and `settings-sync.json` have a number somebody bumps, not a stamp; they have a row there as well, so forgetting to bump it fails. Not covered: the compiler's own version, and what a fold makes of events the log does not have.

A refold is a start without that checkpoint, and it costs what the log costs: on a copy of a real log, all folds took 1.7 s at 50 MB (113,000 lines) and 11.8 s at 1.55 GB (1.69 million lines), peaking at 533 MB. A change to one fold refolds that fold only.

## When they are written

`ckptrun::start`: 10 s after start, then every 2 minutes, a fold is written again once it is 5,000 lines (or more) past its file. The policies' state is brought forward from its own file by `fold_line`, so it is exactly what a fold of the log gives, never a copy of the live state. A start that had to fold 20,000 lines or more of state saves it at once.

## What a start does

1. `Store::open` loads the index and scans the tail. The hub records the length of the log at this point.
2. The model, agents, bots and policy state load their checkpoints concurrently. Large replays read ahead in a bounded pool and apply each batch in log order.
3. The model gives its decoded batches to the bot fold through a two-batch queue. If the bot checkpoint is behind the first batch or the reader stalls, the bot fold reads the missing suffix from the store. Before registering bot requests it catches up with any events appended during bootstrap and recovery.
4. The listener serves requests once startup registration completes. The policy fold catches up after registering the commit transform. The first workspace view waits for this state, so measure both `serving` and `policy state booted` when profiling a cold start.

## Folding before the switch (`backplane-hub --prefold`)

A new build whose folds changed rejects the checkpoints and would read the whole log before it serves. So while the old hub still runs, the new build's own binary makes the checkpoints it will want, and its start folds only the lines since (`native/host/src/prefold.rs`).

`backplane-hub --prefold --home DIR [--seconds N] [--memory MB] [--parent PID]` (defaults 1800 s, 2048 MB) is not a hub: it opens no port, takes no hub lock and starts no agents.

- **What it reads.** The log, through `Store::open_read_only`: the lines that were there when it opened, whatever the hub appends or archives after that. It opens only between two archive cutovers (no `commit.pending`, the same manifest before and after), and waits up to 30 s for that.
- **What it writes.** Only `<home>/ckpt-spare/`; on Linux Landlock holds it to that. `ckpt/` belongs to the running hub and is only read.
- **What it folds.** `agents.json`, `model.bin`, `bots.json`, `state.json`, `commands.json`, `wakes.json`, one at a time, and only those the build would reject. A spare file from an earlier run is carried on with when it passes the same checks. Each fold is saved at least four times on the way (every million lines on a short log), so a run that is ended loses little. The others are left to the start: `feed`, `peers` and `term_tasks` fold while the hub serves already and `asks` on first use, so none of them holds it up.
- **What it may use.** Idle processor and disk class, first to go when memory runs out. It ends itself (exit 75, what was saved stays) when its time or memory is used up, when the machine has under 1 GB of memory or the disk under 1 GB free, or when the build's hub has started. Its own memory is counted without the pages of files it reads, and both memory readings work on Linux, macOS and Windows (`bp-kicad-core/src/mem.rs`); one a system does not give is said in the output ("not known here") and that limit is not applied. A line that breaks a fold, or a log cut back under it, drops that file (exit 1). The disk class does nothing on a drive without an I/O scheduler (`none`, usual for NVMe).
- **How a hub takes one.** At its start, before anything loads, `prefold::take` looks at each of the six: where the file in `ckpt/` would be rejected and the spare one's version, stamp, line count and fingerprint are this build's and this log's, the two change places. The loader then checks it as it checks any other. So the build before finds its own checkpoints again if it comes back. Each file taken is also kept under a second name (`<file>.taken`, a hard link) until it has been checked.
- **How a taken file is checked.** Two minutes after a start that took any, the hub runs `--prefold --check` as a process of its own, at the same idle priority and limits: one whole fold of the log for each file, compared value by value (lists without their order, as `BACKPLANE_CKPT_CHECK` does). A file that is right loses its second name. So does one whose bytes are not as they were written (its sum is wrong): the start refused it as well and folded the log, so there is nothing to say. One that was saved whole and is not what the log says leaves `<file>.wrong` with its stamp, and an incident in the log and `guard/incidents.jsonl` says to restart the hub: `take` then deletes every checkpoint of that fold with that stamp, also where a swap put it, and the start folds the log. Until that restart the hub runs on what it loaded. A check that finds no room is tried again every 10 minutes, for two hours; a fold for a newer build ends it.
- **Starting without `ckpt/`.** When `ckpt/` holds none of the six (deleted, or set aside by the guard), the spare folder is deleted and everything is folded from the log.

`scripts/fresh-watch.sh` runs it for each new build that waits, and holds the relaunch until it ends, within the same cap (`GPUI_RELOAD_CAP`, 600 s). Restart now, Enter, the cap or a dead hub end it with SIGKILL and the relaunch goes ahead at once with what is saved; a fold that was not finished is carried on by the start. A build from before the flag prints its usage and the relaunch is as it was. `FRESH_NO_PREFOLD=1` turns it off; its output is in `<fresh dir>/prefold.log`.

**An automatic update of the hub** runs it too (`native/host/src/update/fold.rs`): once the new build is downloaded and checked, and before the look at running turns, the build folds as a process of its own while the old hub serves. The updater waits for its end, 600 s at most, then does what it always did: a turn that began meanwhile still holds the switch.

- **Update now** never waits for it: pressed before, none is started; pressed while one runs (the state is `waiting`, so the button is there), it is killed and the switch goes ahead with what is saved. Another update channel, or automatic updates switched off, ends it as well.
- **However else it ends** (a build from before the flag prints its usage, no room on the disk or in memory, a crash, a file that cannot be started, the cap), the update goes on. Nobody is told; the hub's log has one line, `update: <tag> folding the log before the switch: ...`, and `<home>/update/prefold.log` what the fold said.
- **Once per staged build** in a hub's life. A hub that stops takes the fold with it (Linux: the parent-death signal; Windows: its Job Object; everywhere on Unix: `--parent PID`, looked at every 100 ms); what was saved is carried on with by the next one.
- **A build that waits for the person** (`ready`: automatic updates are off, or they said Later) folds too, so Update now finds it done (`Updates::early`): once for each, after the hub has been up for five minutes, and not while a fold or a check runs or a check is still to come. The state stays `ready`. Update now ends it, as does whatever takes the build out of `ready`; what is saved stays, and the next fold for that build, an automatic update's too, goes on from there. Like the automatic one it looks at memory, disk and time, and not at a battery: the hub has no reading of that.
- **Going back.** The guard puts `ckpt/` back as it was before the update when the new build fails its start, so the old build finds its own checkpoints; the spare folder is not part of that.
- **It helps from the second update on.** The hub that is running does the update, so the first one with this is the one after the release that brings it.
- `BACKPLANE_NO_PREFOLD=1` in the hub's environment turns it off.

The spare folder takes about as much disk as those six files in `ckpt/`.

Tests: `prefold::tests`, `update::svc::tests` (the updater, with stand-ins), `test/update/feed.sh BIN good` (a real update), `store::tests` (read only), `test/fresh-watch-prefold.sh` (the watcher, with stand-ins), `test/switch/fresh_prefold_e2e.sh OLD NEW LOG` (the real watcher, guard, hub and window on a folder of its own; it refuses a live folder or port). On a copy of a home: `PREFOLD_HOME=<copy> cargo test a_homes_spare -- --ignored --nocapture` compares its spare folder with a plain fold, and `BACKPLANE_CKPT_CHECK=1` does the same at a start.

## Proof and measurement

- `BACKPLANE_CKPT_CHECK=1`: after each checkpoint loads (and its tail is folded), the whole log is folded the old way too and the two are compared; the log says `ckpt-check <name>: equal` or names what differs. Run on a truncated copy so the tail is 391,000 lines: model, policy state, agents world, bots world, command fold and wake book all equal.
- Every start prints `startup: +<ms> <phase> (rss <MB>)` lines.
- Tests: `store::tests::a_saved_index_*`, `model::tests::a_saved_model_loads_and_takes_the_tail`.

## Numbers (1.69M-event copy of the real log, 3.7 GiB cap)

See the report that came with this change; run `scripts/startup-bench.sh HUB_BIN HOME` for your own.

## Timing the window

`CLIENT_BIN=.../backplane-gpui scripts/startup-bench.sh HUB HOME` also opens the window on a private Xvfb display and prints the client's own `first_frame` and `usable` metrics (ms from its process start) and checks a screenshot is not blank. The old "blank window" was a missing window manager: GPUI on X11 gets no frame callback without one (no `first_frame`, nothing painted). The harness starts an empty-config `i3`. Lavapipe (`llvmpipe`, `VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json`), scale factor 1 and the bundled JetBrains Mono load correctly (`GPUI_LOG font loaded`).

## Actions (click to first paint) and this device's settings

Measured on the throwaway copy with `BACKPLANE_GPUI_SCRIPT=test/perf/actions-switch.json` (20 threads opened, then again) and `python3 test/perf/actions-stats.py` over the client's log, software Vulkan (each frame on llvmpipe is 16-32 ms, so these are upper bounds):

| action | before | after |
|---|---|---|
| open a thread, first time (hub round trip, reply 50-135 KB) | 18 of 20 threads refused ("not ported: row.malformed-or-foreign"); the 2 that opened: 86-128 ms | all 20 open; p50 96 ms, p95 128 ms |
| back to a thread seen before | p50 96 ms, p95 112-128 ms (the cache held 12 threads, and a thread was cached only when left) | p50 32 ms, p95 32 ms (32 threads kept) |
| send: message on screen | 212 ms (waits for the hub's picture) | 20 ms (drawn at once; the hub's picture replaces it, never doubles it) |
| fold/unfold sidebar, Files/Board tab | 16-43 ms | same |
| new thread, pin (hub actions) | 68-83 ms | same |
| older page after scrolling to the top | first rows in about 60 ms, next pages every 50-100 ms | same |

The 18 refusals were `ents()` returning "foreign" for a thread that had sent messages into other threads (most threads on a real log). Such rows are now left out of that thread's page instead of refusing the screen.

Not done: prefetch on hover (the protocol has one open view per connection, so a prefetch would move the hub's shown view; it needs a second connection), and the hub's project page, bots, rooms, settings pages and the `/` popup, which the hub still answers "not ported" (they are the presenter lanes').

### This device (`native/gpui/src/local.rs`)

Per-device settings live in `$XDG_CONFIG_HOME/backplane-gpui/local-settings.json` (`BACKPLANE_GPUI_LOCAL` overrides): theme (follow the hub, dark, light), text size, font, sidebar width, sidebar folded or open, default view (where I left off, or the thread list), notifications (kept; the client draws no alerts yet), and keyboard shortcuts (send, close a popup, fold the sidebar, search). They are read at start, applied at once and written when they change; `local.rs` builds no hub command (a test reads its source for that), so they never round-trip. The gear opens the dialog with "THIS DEVICE" first, marked "Kept on this computer only", and the hub's pages under "ALL DEVICES (HUB)", marked "Stored in the hub: the same on all your devices". With no hub pages, the device page opens alone. The two-pane layout (nav with icons and search, rows on the right) is the existing one.

## Fresh mode (`scripts/fresh.sh`)

For daily use the old store is not needed. `fresh.sh start` runs the Rust hub and the window on a new home (`~/.backplane-gpui-fresh`, port 3797): no copy, no live-store link, no stand-in agents, no side-by-side limits, so agent turns are real (nothing is stubbed). It stays apart from the running Backplane by its own home, port and token; it refuses a port or folder that is another install's, and the hub itself refuses a home that looks like a copy of a real store. New threads start on `claude:claude-sonnet-5-5` (`FRESH_AGENT`). `FRESH_TAILNET_PORT=8451` adds `--tailnet-only` (a hub build with that flag) so the phone reaches it over HTTPS on the tailnet; `stop` then removes that one `tailscale serve` entry.

Run on an empty home, with the published cut `20261105-211702-3abffa0f28` (both binaries equal a clean build of that commit), on a private display with real Claude: Add project opens in 24 ms; picking a folder adds it with its first thread open in 23 ms; a typed message paints in 20-80 ms; a real turn answered and titled the thread; with the thread set to ask (`thread.modes` runtime `approval-required`), a Bash call showed the card "Allow Bash? [Allow] [Allow for session] [Deny]", the Allow answer ran the command (the file was made) and the turn finished. Improvements was only opened (a click, 31 ms); nothing was sent through it. `FRESH_TAILNET_PORT=8451` printed "Backplane over HTTPS on your tailnet: https://<machine>.<tailnet>.ts.net:8451" and served that one entry (removed again by `stop`); a phone was not paired (the iOS lane's). Not exercised: Improvements beyond opening, the hub's project page. The approval card has no registered control id yet, so the check answered it with the `answer` action rather than a click.

### Fresh-mode follow-ups
- **Project name click** opens the project's page in the main area from the sidebar's own rows (title, folder, New thread, its threads); no hub round trip. A real pointer click was checked (`test/e2e/xclick.py`).
- **Approval card** buttons have control ids `ask:<i>:<j>` with rectangles, so a harness can click them; a real click on Allow ran the command and cleared the ask.
- **Copy guard**: a log this hub did not make (no `hub.owner` marker) past 1 MiB is refused whatever it holds (`copy::UNMARKED_MAX`); a plain 3000-line head of the real log (1.5 MB, no markers) used to start and is now refused. `fresh.sh` marks its own home first. `test/hub/copy_gate.sh` covers it.
- **Stale draft**: after a send the typed text stayed in `gpui-drafts.json` (the client cleared its map before the box's own change could clear the file), so a reopened thread merged it into the next message. The file is cleared with the send now.
