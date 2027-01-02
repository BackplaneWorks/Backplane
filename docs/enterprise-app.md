# The app and Backplane Enterprise

How the desktop app, the web client and the phones show what an Enterprise server has. Sign-in and the machine link are in
[enterprise-autolink.md](enterprise-autolink.md).

The hub talks to the server; no client does. The sign-in's token stays in `<home>/secrets/enterprise.json` and never reaches a client, a
command line or a log.

## Asking

The `enterprise` RPC with `{"op": "<area>.<verb>", ...}`. Every answer has the same shape:

`{op, state, message, org, fetched_at, http, data}`

| `state` | Meaning | What a client draws |
| --- | --- | --- |
| `ok` | Done | `data` |
| `signed_out` | Nobody is signed in, or the sign-in has ended | The message and Sign in |
| `offline` | The server did not answer | The message, and `data` when it is not null: the last good answer, read at `fetched_at` (ms) |
| `not_allowed` | The organization does not allow this | Not allowed by `org`, and no retry |
| `not_offered` | This server does not have the feature | The message, and no retry |
| `error` | Anything else | `message` and Retry; `data` as for `offline` |

A client draws the state and decides nothing. `http` 202 is an accepted change that waits for an approval.

Lists are remembered in the hub's memory for the account that read them, never on disk. A 401, a 403 on that list, a sign-out or another
account drops them.

## Areas

Field names inside `data` are the server's own (camelCase), except in `teams.*` (snake_case).

| Op | `data` |
| --- | --- |
| `teams.overview` | `{me, org, seats, members, invitations, billing, portal}`; `members` and `invitations` are `{state, message, fetched_at, items}` |
| `orders.list` | `{orders, portal_url}`; each order as in `orders.get` |
| `orders.get` `{id}` | the order, with `portalUrl`, `stateLabel`, `approvalState` and, while it waits, `waitingOn` (`request`: nobody was asked yet, `approver`, `requester`, `payment`) and `waitingLabel`: draw these before the state |
| `orders.events` `{id}`, `orders.documents` `{id}` | a list |
| `home.get` | `{home, canCreate, refusal, canRequest, requested, billing}` |
| `home.start` | as `home.get` |
| `home.request` | as `home.get` |
| `libraries.*` | see the file |

One file each in `native/host/src/enterprise/`, over `client.rs`.

A phone or a browser may ask the hub only `teams.overview`, `orders.list`, `libraries.get` and `home.get`, with `{op}` and nothing else. A hub
that answers them lists `enterprise` in its `data/1` features.

In `permissions` of an account the server writes names with an underscore (`admin_manage`). The form with a colon is a token's scope.
