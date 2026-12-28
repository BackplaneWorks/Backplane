# Teaching bots browser tasks

In the desktop Browser tab, press **Teach robot** and demonstrate the task.
The strip shows the latest actions first. Enter an instruction and choose
**Note**, **Wait for text**, or **Checkpoint**. A wait describes text the agent
should see. A checkpoint asks the person for confirmation through `task_pause`.
Click a step to edit its note. The × collapses the strip while recording
continues. Use **Stop & review**, enter a task name, and choose **Save task**.
Saving wakes the owner to refine the task. Use a new name for each recording.

The recording begins on the current page. Review ordinary text, addresses and
download names before saving. Passwords and recognized secret fields keep only
their labels. A download step describes the expected file following the action
that triggered it. Replaying it should verify the result without clicking twice.

The GPUI controls live in `native/gpui/src/viewers/browser_tools.rs`.
The hub's driver, recording rules and task format are in
`native/host/src/term/{driver,teach,task}.rs`. The driver keys a bot's
browser and tasks by bot ID, and a regular project thread's by thread ID.
When tasks exist, the agent prompt includes the owner's `<tasks>` list and
the MCP server advertises the replay tools. Paired-machine mirror tabs
do not forward teaching requests.

## Who drives the page

Each bot's page has a driver: the bot, or the person (teaching, or a take
over). While the person drives, the bot's `preview_*` calls answer "the
person has the browser" and do nothing. The Browser tab sends the person's
input as `bots.browser {bot, op, ...}` (ops `click` x/y in frame pixels,
`type`, `press`, `scroll`, `navigate`, `back`, `reload`); the hub scales
frame pixels to the viewport (`Task.scale`) and passes them to the helper.

## Recording

The helper's `record {on}` op (owner page only) turns on an in-page
recorder (`addInitScript` + `exposeBinding`). Only the person's input makes
DOM events while they drive, so the steps are theirs. Each element is
described semantically: role and accessible name, label, placeholder, text,
test id, a short stable CSS selector, nth among equal matches, frame URL,
nearest heading (`near`). No coordinates.

Secrets are masked in the page before anything leaves it: `type=password`,
autocomplete `*password`/`one-time-code`/`cc-*`, and names or labels like
card, cvv, cvc, iban, ssn, pin, otp, 2fa, security code send only
`{secret: true, label}`. No stored step ever carries a secret's value.

Notes (typed or dictated) become `note` steps. Recording ends at review, discard, 10 minutes or 200 steps.
The save RPC also accepts a description and parameter marks, and the bot is then
woken to learn the task from the recording and refine it with `task_save`.

## The task skill

Events `TaskSet{bot, slug, json, at}` / `TaskDeleted{bot, slug, at}`, folded
into the bot world; a copy goes to `<home>/bots/<id>/tasks/<slug>.json`.

```json
{"v":1,"slug":"jlcpcb-order-status","name":"Check JLCPCB order status",
 "description":"...","origin":"show","start":"https://jlcpcb.com/...",
 "params":[{"name":"order","label":"Order number","kind":"text","example":"..."}],
 "steps":[{"n":1,"do":"click",
   "target":{"role":"button","name":"Search","label":"","placeholder":"","text":"","testid":"","css":"","nth":0,"frame":"","near":""},
   "value":"{{order}}","wait":{"url":"","text":""},"url":"...","risk":"none","note":""}],
 "urls":["..."],"created":0,"updated":0}
```

`do` is one of navigate, click, type, select, press, scroll, wait, note,
check, download. `value` is a literal, `{{param}}`, or `{"secret": "<label>"}`. `risk`
is none, send, purchase, delete, submit or confirm.

Runs log to `<home>/bots/<id>/tasks/<slug>/runs/<stamp>/` (`log.jsonl`,
JPEGs at key steps, never right after a secret field); the last 20 are kept.

## Task tools

`task_list`, `task_get {slug}`, `task_save {slug, ...}`, `task_run {slug, params}`, `task_step {run, n, ok,
note, shot}`, `task_pause {run, kind, question}`, `task_end {run, status,
summary}`.

## Stuck and take over

```
Running -pause(kind,q)-> Waiting(ask) -input-> PersonDrives -20 s idle, a message or an answer-> Running
                          |  '-Continue / Confirm-> Running   '-Skip step-> Running(n+1)
                          '-Stop task-> Ended(stopped)          Running -end-> Ended(ok|failed)
```

A pause is an ask of kind `browser`; the MCP reply is parked until it
closes. A risky step goes on only by Confirm. Each pause alerts once, as
a needs-you alert.

## Protocol (hub requests, info keys, asks)

Requests (client → hub, like `bots.routine`):

- `bots.browser {bot, op, ...}`: the person's input on the bot's page.
  `click {x, y}` and `mouse {type: down|move|up, x, y}` with x, y in
  thousandths of the frame (0..1000, `Task.scale` against the viewport);
  `type {text}`; `press {key}` (Playwright key names); `scroll {dy}`;
  `navigate {url}`; `back`; `reload`; `takeover` (the person drives, until 20 s
  after their last input or their next message or answer; never during a teach);
  `handback` (the bot drives again and is woken with a message; for scripts and
  older apps). Input other than takeover is refused while the bot
  drives and no take over or teaching is on.
- `bots.teach {bot, op}`: `start` (the person drives, recording on),
  `note {text}`, `wait {text}`, `checkpoint {text}`, `edit {step,text}`, `stop` (recording off, the draft kept for review),
  `discard`, `save {name, description, params: [{step, name, label}]}`
  (each param marks step n's typed value as `{{name}}`; a TaskSet, the
  bot woken with "[taught: <name>] ...").
- `bots.task {bot, op, slug, params?}`: `run` (wakes the bot with
  "[task: <slug>] Run the task skill <slug> with {params}"), `delete`
  (TaskDeleted).

Info (hub → clients, per bot):

- `drive.<bot>`: "" (the bot drives), "teach" or "takeover".
- `teach.<bot>`: "" , `rec <start secs> <steps>` while recording, `review`
  after stop until save or discard.
- `teach.draft.<bot>`: the draft steps as a JSON array (the record steps,
  numbered from 1, notes included) while recording or in review.

Asks: a pause opens `AskOpened{kind: "browser"}` on the bot's thread, tool
`task_pause`, detail a JSON object `{bot, run, slug, n, kind, question,
risky, shot}` (`shot` the hub URL of the pause's screenshot,
`/bots/<id>/tasks/shot?run=<run>&n=<n>`), options (the ask's `options`, one
per line) `confirm`, `skip`, `stop` for a risky pause, else `continue`, `skip`,
`stop`. Answering closes it; the person may take over first (`bots.browser
takeover`), and answering also hands back.

Runs: each run's steps go to its folder, and the run is an Act of tone
`task` on the bot's thread, text a JSON object `{slug, run, status, n,
summary, shots: [urls]}`, logged at its start and end.

## Verification

Run `bun test/record.ts` and `bun test/person-download.ts` in `tools/browser`
for real Chromium coverage. Run `../../scripts/cargo-q test --offline term::driver`
in `native/host` for the stand-in helper, task export, replay and pause checks.
