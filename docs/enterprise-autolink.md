# Enterprise auto-link

When you are signed in to Backplane Enterprise on the desktop, the desktop hub links itself to your account: it registers as
a machine assigned to you, starts its tunnel and shows as connected in `Workspace -> Machines` and in Settings. No enrollment
token, no environment variables, no separate program to install, no `Enroll` / `Wake` / `Connect` step. Signing out unlinks it.

It is built into every hub and on by default. Sign in to Enterprise (Settings -> Accounts, Settings -> Machines, setup, or
`backplane cloud login`). Nothing else.

## When it does not run

| Case | What happens |
| --- | --- |
| Signed out | No process is started, nothing is drawn, nothing is asked. |
| You pressed Unlink | The desktop stays unlinked, across restarts, until you press Link (the `unlinked` marker in `<home>/secrets/enterprise-autolink`). Signing out forgets it: a new sign-in links again. |
| An admin unlinked it | It stays unlinked; Link asks the server, which decides. |
| The server does not offer it | `POST /v1/machines/desktop/link` answers 404 (an Enterprise server without `BP_ENT_DESKTOP_AUTOLINK=1`). The hub tries once per sign-in or start, records `disabled_on_server` and draws no row. |
| A copy hub (`BACKPLANE_COPY=1`) | Never links (`docs/COPY-GUARD.md`). |
| `BACKPLANE_ENTERPRISE_AUTOLINK=0` (`false`, `no`, `off`) | Off for that hub process: for test rigs. No variable is needed to turn it on. |

## Where it shows

The hub publishes `autolink` in `hub.info["enterprise"]` (`state`, `machineName`, `machineId`, `certExpiresAt`, `reason`). Every
client draws that, and none decides anything:

- Desktop app and web client: the Desktop hub line on the Enterprise card (Settings -> Accounts), with Unlink, and Link (after
  an unlink) or Reconnect.
- Phones: the Desktop hub row of the hub's Machines page (`machines.page`), with the same buttons (`enterprise-autolink-unlink`,
  `enterprise-autolink-reconnect` through `machines.page.act`).

## How it works

1. On sign-in (from Settings -> Accounts or Settings -> Machines), and at hub start when already signed in, the hub starts and
   supervises `backplane cloud link --json` (the `backplane` beside it; `docs/cloud-cli.md`) with `--token-file <home>/secrets/enterprise.json`
   and a state directory it owns. No other program has to be installed or on `PATH`.
2. That process makes a device id and a key pair, sends a certificate request to `POST /v1/machines/desktop/link` with the
   signed-in user's bearer, and gets back a short-lived certificate. The private key never leaves the desktop. There is no
   enrollment token in this flow.
3. It opens the mTLS tunnel and reports `linking`, `linked`, `connected`, `disconnected`, `error`, `stopped` on stdout; the hub
   turns those into `autolink.state` for the UI.
4. Restart: the same device id links onto the same machine row. A device id that cannot be read is never replaced (a new one
   would be a second machine): the reason is shown and it tries again; a damaged one is kept beside the new one. Certificate
   near expiry, revoked, or a server CA change: it links again by itself. Sign-out: the hub runs `backplane cloud unlink`
   (certificates revoked, machine ended), stops the process and the key and certificate are deleted. A sign-in revoked on the
   server stops the link with `auth_expired`.

## Security properties (each asserted by the E2E)

- Only the signed-in user's own bearer can link, and only for themselves: the request carries no tenant or user field.
- Only the assigned user may open the relay to a desktop machine. Other members, org admins and other tenants get 404. An
  admin may unlink.
- The relay carries bytes only. The desktop hub's own pairing and token checks apply to anything that arrives over the link.
- No token, device id or private key in process arguments, logs, `hub.info`, `machines.page` or socket frames. Key material is
  0600 in a 0700 directory.
- Cloud-VM operations (wake, stop, enroll, cert) are refused on a desktop machine; it is never provisioned or metered.

## Tests

Here: `native/guard/tests/cloud_cli.rs` runs `backplane cloud link`, `connect` and `unlink` against a stand-in control plane and relay, and
the hub's own tests (`cargo test enterprise`) cover the supervisor.

Cross-repo E2E with real processes (hub, the Enterprise server and its relay, Postgres, OIDC) lives in the `backplane-enterprise`
checkout (`e2e/desktop-autolink`). It sets `BP_ENT_RELAY_BIN` to the Enterprise repo's own relay client, which the hub then runs with
that program's command names (`desktop-link`, `desktop-unlink`, `desktop-bridge`) in place of `backplane cloud`. It was written for the
flag-gated hub (a second build with a cargo feature, and a mark in the binary); both are gone, so it has to be updated there before it
runs against a current hub: one hub build, off through `BACKPLANE_ENTERPRISE_AUTOLINK=0`.
