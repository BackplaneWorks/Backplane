# Settings

The hub decides Settings' pages, their order and their groups (`native/host/src/present/settings.rs`: `PAGES`, `GROUPS`); the
desktop draws what the menu rows say and sorts nothing.

| Group | Pages |
| --- | --- |
| App | General, Accounts, Enterprise, Notifications |
| Workspace | Agents, Voice, Machines, Editors |
| System | Labs, About |

Pages are by topic. Each menu row carries `group`, `words` (its rows' labels, one a line, from the page as it stands: a row the page does
not show now, such as Install FreeCAD once FreeCAD is found, is not there, nor is a heading, a label with nothing else such as Git or Web UI:
the page is found by those through `aka`), `notes` (each label's note on the same line), `also` (plain
words each row is found by on the same line, `ALSO`: what it does or was called, "night" for Quiet hours, "telemetry" for Share anonymous
usage; a test holds that every key is a row) and `aka` (other names the page is found by, one a line: what it was called before, such as
Time zone, Writing or Network and updates, or what it holds, such as Webhook, Tailscale or Paired devices). The desktop's search matches titles, aka names,
labels, notes and also words (this device's rows too, with a small table of their own). While the box holds something the page area lists
what it found ("N found", one line a setting: its label, its note on one line, its page at the right; a page found only by its name is its
own line), and the page list stays whole and in place: pages with nothing found dimmed, the others with their count. A press on a result
(or Enter, on the one Up and Down highlight) opens its page, opens Advanced if the row is under it, scrolls the row into view and lights it
for 1.5 s (Esc or another page puts the light out at once); the search text stays, and Esc or an empty box returns to the page as it was. Eight pages were folded into their
neighbours: the ids `web`, `ring`, `import`, `developer`, `timezone`, `writing`, `git` and `network` still open Devices, Voice, Setup,
Setup, Notifications, Agents, Threads and git, and About and updates (`canon`: a `settings-page` press, a saved session, a
`backplane://settings/<id>` link). A test (`settings_inventory_is_all_still_reachable`) holds the list of every setting, action and field
the pages had before they were regrouped, so none is lost. The desktop puts this computer's own settings on the page of their topic, under
"This device" above the hub's rows ("Every device", left out where the hub's part opens with a heading of its own, Notifications' Notify me for):
Language, Theme, Text size, Font, the 3D background and the layout on Appearance,
Desktop notifications on Notifications, Streamer mode on Privacy. It adds three pages of its own: Keyboard (before Mouse and trackpad;
Shortcuts to defaults first, the keys that cannot be changed under Advanced), Hubs (after Machines), both kept on this computer, and
Accounts (leading Agents). A page opens at its top. The gear opens Settings on the page it was left on while the app runs (Appearance the
first time; `settings::reopen`). Notifications puts the Time zone right after the quiet hours it governs; automatic, its note says so on a
second line (no row of its own), and set by hand a row offers going back to automatic. What the hub refuses of a press in Settings (a Pair,
a Save) is said in red on the page title's line (no row moves) until the next press, page or close, not on the thread behind; a row whose note is an error
(quiet times, a zone name, the webhook's address) has `"tone": "bad"`. The phones keep their own pages (`devices.page`, `ring.page`, `notify.page`, ...), unchanged by
the regrouping, and the web client its own dialog (`web/src/settings.ts`). The phones' `voice.page`, `notify.page` and `machines.page` replies
(and Voice's `page` frame) carry the same `adv` marks, their rows in the same order (`mark_adv`, below).

A row marked `"adv": true` is rarely needed: a client folds these under Advanced at the end of the page, and a client that does not
know the mark draws them where they are, last (the hub puts them after every other row, each part in its own order; a heading so
marked comes only before rows so marked). Under Advanced: the webhook and iPhones that hear a push while there are none (Notifications),
Short grace for read conversations and Largest attachment (Threads and git), each input of Mouse and trackpad under "Board and schematic:
each input" and "3D and STEP: each input" (the page itself shows the zoom direction and the two presets), Bots: infinite context, the
failover order and the writing model (Agents), Dictionary, Learned fixes, Pebble ring, How eager, End of turn: Jev, Jev check, Voice
commands and Send after silence (Voice), KiCad over its API, Board 3D and Open designs in (CAD), Home, Home move and This machine stays on
(Machines), and Developer (Setup). Rows are picked by label from one table (`present/settings.rs` `ADV`; whole parts such as the webhook or
Developer are marked where the page adds them) and `mark_adv` marks and orders a page's rows for the desktop and the phones alike. A row that
warns (`tone`: a home move that failed) is never folded, nor a machine's own row, whatever the person called it. The phones do not address
these rows by position, so an app that does not know the mark draws the same rows, these last.

Rows follow one pattern. A switch says On and Off (the values stay `on` and `off`); a choice's chip is capitalised the same way
(Projects, Auto, Stable, Normal, Native...; a program's name such as kicad-cli as it is), its value unchanged. A text box and its button share the row's line, the
box narrowed by the button. A field the hub says is short (`field_w`: `"w"`, about how many characters it holds; quiet hours' From and Until,
Machines' pairing code) is drawn that wide, on one line with the row's other short boxes and its buttons, at the right edge the row's chips
share; a longer box before it keeps its own line above. The phones ignore `w`. Quiet hours' Save takes the two boxes as sent: a box sent
empty (the desktop sends the one not touched empty) is the saved end, else the default's, both empty change nothing, and a typed time that
is not HH:MM or makes the two ends the same is refused (`quiet_save`, for the desktop's row and `notify.page.act` alike). A page row the hub marks `"changed": true` lights another choice than a fresh hub would (`mark_changed`: the
page built again from an empty state, rows matched by label); with `"reset": {action, value}` it says the press that puts it back, and the
desktop draws a small mark after the label and Reset beside it. This computer's rows are marked the same way against a fresh install, and a
shortcut when its key is not its default, with Reset beside it for that one (Shortcuts to defaults puts them all back). A press on a
shortcut's button waits for its keys ("Type the keys…"): the next chord with Ctrl, Alt or Cmd (or a function key) becomes the shortcut. One
that another shortcut answers to, or a key the app keeps (Enter, Esc, Tab, a plain letter), changes nothing and the row says why until the
next press; Esc (Settings stays open) or a press elsewhere ends the wait. Setup's rows, which read the disk, are not marked. A row
marked `"intro": true` is a paragraph that opens a group (Notify me for, Webhook, Standing rules, Task board, API keys, Ordering's How it
works, Provider and model for new threads): drawn as a heading with its words under it, not as a setting.

The occasional second click had a reproducible transport cause: a background
`view.update` or `view.changed` could issue a newer presentation revision while
Settings was opening or a same-target `settings-page` action was in flight.
That retired the navigation response's display authority. ThinHost now defers
those refreshes until the Settings action settles, then refreshes with the
accepted session. Existing upload deferral is preserved. Transport identity,
privacy filtering, selection changes and other action behavior are unchanged.

`test/e2e/settings-walk.mjs` checks the hub’s settings rows and persistence across a restart with stand-in agents.

Antigravity installation and sign-in controls live in Settings → Agents on
web, desktop and phones. There is no separate Antigravity category; searching
for Antigravity, Google or Gemini opens Agents. Existing Antigravity settings
links also open Agents.

Settings → General → Resume after a memory stop (`halt.resume`, off by default) lets a thread resume when shared agent memory has room again. This uses agent allowance and requires Continue after a restart.

Settings → Labs offers **Install** for experimental Backplane-eCAD. Confirm to download it alongside regular Backplane KiCad, the default. When both are installed, **Go back to** the regular version and **Use Backplane-eCAD** switch between them without downloading again. The `kicad.engine` options are `auto` (use Backplane-eCAD when installed), `blood` and `legacy` (regular KiCad).

Backplane-eCAD 18.3 packages target Linux x86_64, Apple Silicon and Windows x86_64 and include ngspice. The install prompt says where results can still differ from KiCad's.

## Suggest the next prompt

Settings → Agents → Suggest the next prompt (`agent.suggest`, on until turned
off) offers what the agent's own CLI predicts you will write next: ghost text
in the empty message box. Tab (or a press on it) puts it in the box and never
sends it; typing hides it; Esc puts it away. It goes with the thread's next
turn or message, and is not offered while an approval waits or messages are
queued.

Only a CLI's own, documented prediction is used; Backplane asks no model for
one. Today that is Claude Code 2.1.160 or later, started with
`--prompt-suggestions` (https://code.claude.com/docs/en/cli-reference). Claude
Code makes each with a background request that mostly reads the session's
prompt cache and counts toward the plan's usage, so only a
process that your own message starts is asked for them: no delegated task,
swarm member, mail run or scheduled start. The flag lasts as long as the
process: a wake-up that runs in it meanwhile gets a prediction too, and a
process that a routine started gives none until it starts again. A
`"promptSuggestionEnabled": false` in your Claude Code settings still turns
it off. The other agents have no such output:

| Agent | Why there is none |
|---|---|
| Codex | the app-server's own `thread/prediction/request` answers "not implemented yet"; `thread/sample` would be a model request Backplane makes |
| Grok | predicts for its own terminal; over ACP a client has to request each one (`x.ai/suggestPrompt`) |
| Antigravity, OpenCode, Pi, OMP | none found |

The prediction is the hub's setting `suggest.<thread>` (`present/suggest.rs`),
the view's `thread.suggest` and the thread row's `suggest` (docs/PHONE-DATA.md).

## What a thread's instructions are chosen by

Which instructions and which tool schemas an agent starts with is chosen once,
when its session starts, and kept as the hub's setting `prompt.pick.<thread>`
(`agents/pick.rs`), so that every turn begins with the same bytes and the
provider reads them from its cache. A word of hardware in
`.backplane/intent.md` brings the KiCad and CAD text, except in a project that
is plainly code: a manifest (`Cargo.toml`, `package.json`, ...) at its root or
one folder down, no design file, no `firmware`, `hardware` or `boards` folder.
The thread's own words and real design files bring it everywhere.

## Show thinking

Settings → Agents → Show thinking (`agent.thinking`, off until turned on)
asks agents for their thinking and shows it in the thread, folded under
"Thinking" and its first line. Claude is started with
`--thinking-display summarized` (without it its thinking blocks come with
no text); turning the setting either way restarts a thread's Claude
process at its next turn (the setting is part of `Agent.key`). Codex runs
with `model_reasoning_summary="detailed"` and its `reasoning` items are
kept. Pi's `thinking_end` carries a whole thought. Each finished thought is
an `ActivityLogged` of tone `thinking`, logged only while the setting is on;
turning it off hides the ones already logged (web and phones). Thoughts
arrive whole, after the model finishes thinking, not streamed. The ACP
agents (OpenCode, Grok, Oh My Pi, Antigravity) send thinking as chunks that
are not collected yet, and Muse's reasoning is not read.


## Status and empty rows

Rows without controls are informational: web and desktop draw them as plain
text with a left rule instead of another setting card. On iOS they do not
create an empty boxed section; both phone clients dim their labels. Existing
buttons and fields keep their normal treatment throughout Settings.

Voice explains how an empty dictionary and Learned fixes become populated.
Learned fixes are available now: choosing a suggested correction or using Fix
after dictation adds one, and confirming the same correction twice lets it
apply automatically. Existing fixes retain their forget controls.

Local model setup shows starting, bytes received (and a percentage when the
size is known), verification/unpacking, readiness, and errors with a retry.
Unknown model metadata offers Check availability instead of a zero-size
download. The same state and text drive the web, desktop and both phones.
The web/desktop page also has an accessible progress bar and live status.
