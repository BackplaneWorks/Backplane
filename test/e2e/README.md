# e2e journeys for the final gate (docs/final-gate.json)

Scripted end-to-end journeys for GPUI, iOS and Android against the Rust hub, with frame measurements.

- `journeys.json`: the 12 gate journeys, client-agnostic steps; `ios/` drives them on the simulator.
- `CONTRACT.md`: step vocabulary, how every measurement is defined, and the GPUI client's hooks (G1-G5).
- `lib/hubfx.mjs`: a seeded fixture hub with stand-in agents only.

Rules: nothing runs on the desktop (no Xvfb, hub or client) without the person's word; simulated agents only.

## Hub-level rows (any platform with bun and a built hub)
- `settings-walk.mjs HUB OUT [port]` — the Settings walk (S01-S14): every chip and form on every page the hub lists, applied, persisted over a hub restart. Writes `OUT/settings-walk.json`. The macOS and Windows lanes rerun it as is.
- `f-rows.mjs HUB OUT [port]` — F01-F04 through the data/1 socket.
- `linux-f-rows.mjs HUB OUT [port]` — F05-F22 hub side: a stand-in `claude` (`lib/standin_rows.py`) that asks, plans, calls hub MCP tools and echoes, plus a stand-in order server; approvals, questions, plans, held queue, fork and back, attachments, outbox, long session, the order flow up to the quote. Writes `OUT/rows.json`.
- `gpui-f-rows.py CLIENT HUB ASSETS OUT [port] [display] [rows...]` — the client halves of F06-F21 (paste, approval/question/plan cards, keybindings, viewers with wheel and drag, meter, drafts, terminal, reconnect): GPUI on a private Xvfb with its own i3, real X input from `test/cef/xinput.py`, a real clipboard; rows judged by hub events, client metrics and changed pixels, never by frame budgets (llvmpipe). Needs `Xvfb` unpacked at `~/.cache/xvfb-root` (or `XVFB`/`XVFB_LIB`), `i3`, `xclip`, ImageMagick `import`, Pillow, and `libcef.so` beside the client.
- `hidden-window.py CLIENT HUB ASSETS [port] [display]` — the client's window on another i3 workspace while an agent works: about one frame a second is built, and it is painted again on return (CLIENT is a dev-profile build, whose snapshots count the frames).
- `cad-rows.mjs HUB OUT [port]` — C02: `kicad.path`, the CAD page, ERC/DRC and exports run by the hub (needs KiCad 10; set `KICAD_CLI`).
- `provider-smoke.mjs HUB OUT [port] [provider ...]` — every agent provider on its REAL CLI and the login it already has (a few cheap model turns each; run before a release on each hub platform, with the person's go): a turn starts and streams, a shell tool writes a marker file, the agent calls Backplane's MCP `thread_update`, usage is recorded, Stop interrupts a running `sleep`, the word from the first turn survives a hub restart, and a second catalog model reaches the CLI (the turn's usage names it). A CLI that is missing or signed out is `n/a` with the reason, never a pass. Writes `OUT/smoke.json`. Windows: bun and Git for Windows on PATH.
- `codex-speed.mjs HUB OUT [port]` — the speed chosen in a Codex conversation is the one its next turn runs at (#3930): the REAL codex CLI against a model provider made up on 127.0.0.1 (no account, no model turn), all six changes between Normal, Fast and UltraFast, judged by what the provider was sent and the usage recorded. Run it when the supported codex CLI changes.
- `rig-hub.mjs HUB ROOT PORT` — a seeded fixture hub that stays up. The GPUI client needs a window manager (i3) on a bare Xvfb to present a frame.
All run with `NO_SCOPE=1 PERF_REPO=<repo root>` and bun.
