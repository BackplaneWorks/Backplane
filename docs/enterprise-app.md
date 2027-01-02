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

| Op | Server route | `data` |
| --- | --- | --- |
| `teams.overview` | `/v1/me`, `/v1/admin/org`, `/v1/admin/users`, `/v1/admin/invitations`, `/v1/billing/*` | `{me, org, seats, members, invitations, billing, portal}`; `members` and `invitations` are `{state, message, fetched_at, items}` |
| `orders.list` | `/v1/orders` | `{orders, portal_url}` |
| `orders.get` `{id}` | `/v1/orders/{id}`, `/events`, `/documents` | `{order, events, documents}` |
| `home.get` | `GET /v1/home` | `{home, canCreate, refusal, canRequest, requested, billing}` |
| `home.start` | `POST /v1/home` | as `home.get` |
| `home.request` | `POST /v1/home/request` | as `home.get` |
| `libraries.*` | `/v1/httplib`, `/v1/librarian` | see the file |

One file each in `native/host/src/enterprise/`, over `client.rs`.
