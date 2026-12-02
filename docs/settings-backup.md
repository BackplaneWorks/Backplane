# Shared settings backup (Backplane Enterprise)

The hub backs up its **shared settings** to the person's Backplane Enterprise account, so a new or reinstalled machine gets its theme, language and the rest back on its own. Code: `native/host/src/net/settings_backup.rs` (hub), `crates/bp-ent-api/src/routes/settings_backup.rs` (Enterprise).

## What is backed up

Exactly the allowlist the owner's machines already sync over the signed owner link (`net/settings_sync.rs::is_shared`, approved 2026-11-21, docs/remote-architecture.md §9):

- theme (`ui.theme`, `theme`), language (`ui.lang`, `lang`)
- quiet hours and notifications (`notify.*`)
- default and favorite models (`agent.provider`, `agent.model`, `agent.thinking`, `models.favorites`)
- project pins, icons, colors and groups (`sidebar.*` view/pin/group/fold/archived keys, `project.icon.*`, `project.color.*`, `project.pick.*`)

Folders and paths, ports, KiCad/SolidCraft pane and runtime state, builds, accounts and secrets stay on the machine. As a second fence, a key whose name reads as a credential (`secret`, `token`, `password`, `apikey`, `api_key`, `credential`) is never sent even under an allowed prefix, and the server refuses any document holding a key outside its mirror of the allowlist (HTTP 422, nothing stored, the key named in `error.message`). A key added to `is_shared` must be added to the server's `is_shared` too before it is backed up; until then the hub leaves that kind of key out (`settings_sync::family`), says so in `hub.log` and backs up the rest. Any other refusal is logged with the server's reason (`Enterprise settings backup: HTTP 422: ...`).

## The contract

Document (both directions): `{"v": 1, "entries": {"<key>": {"value": "<string>", "at": <unix seconds>}}}`. An empty `value` is a clear and is kept, so an unpin propagates. Limits: 4096 entries, keys up to 256 bytes, values up to 4096 bytes.

| Request | Does |
|---|---|
| `GET /v1/me/settings-backup` | the stored copy (`entries` empty when none), `updatedAt` |
| `PUT /v1/me/settings-backup` | merges the sent copy per key, last write wins by `at` (a tie goes to the larger value, the hubs' rule); answers the merged copy and `changed` |
| `DELETE /v1/me/settings-backup` | forgets it (204) |

Auth: a browser session or a full-scope user token; a device token or a narrowed token is 403. Rows are per `(tenant, user)` under row-level security; each change is audited (`settings_backup.saved` / `.deleted`) with counts only, never values.

## On the hub

- Configured by the machine-local `<home>/secrets/enterprise.json` (`{"url": "https://…", "token": "<user token>"}`), the same file the Enterprise push gateway uses. Without it nothing runs. The token goes to curl on stdin, never on a command line, and is never logged or answered to a client.
- One round = `PUT` this machine's copy, then merge the answer back with `settings_sync::merge` (so a newer local value is never overwritten). Rounds run 15 s after start (this is the restore on a new machine), every 6 h, and 5 s after the last of a run of shared-setting writes (`settings_sync::push_now` → `settings_backup::changed`). A restored value is a normal `SettingSet`, so it also reaches the owner's other machines.
- Clients and agents: the `settings.backup` request.
  - `{op: "status"}` (default): `{configured, last: {at, sent, restored, error} | null}`
  - `{op: "now"}`: a round now, `{sent, restored}`
  - `{op: "export"}`: the document, for a file
  - `{op: "restore", doc}`: merge a document (as from that file); never overwrites a newer local value; `{restored}`
- Never on a copy of a log (`copy::on`).
