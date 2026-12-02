# Enterprise auto-link (local-only, flag-gated)

When you are signed in to Backplane Enterprise on the desktop, the desktop hub links itself to your account: it registers as
a machine assigned to you, starts its tunnel and shows as connected in `Workspace -> Machines` and in Settings. No enrollment
token, no environment variables for the tunnel, no `Enroll` / `Wake` / `Connect` step. Signing out unlinks it.

This is off in every release and nightly build. It is for local development only for now.

## Turn it on locally

Hub (from `native/host`):

    BACKPLANE_ENTERPRISE_AUTOLINK=1 cargo run --features enterprise-autolink --bin backplane-hub

Enterprise server (from the `backplane-enterprise` checkout): add `BP_ENT_DESKTOP_AUTOLINK=1` to the environment of `bp-ent-api serve`
(and `BP_RELAY_MTLS_PUBLIC_URL=wss://<host>:<port>/v1/relay/boat/connect` if it is not already set).

Then sign in to Enterprise in Settings -> Accounts. Nothing else.

## The flag

Three switches, all off by default; all three are needed.

| Where | Switch | Off means |
| --- | --- | --- |
| hub, compile time | cargo feature `enterprise-autolink` | the code is not in the binary |
| hub, run time | `BACKPLANE_ENTERPRISE_AUTOLINK=1` | a feature build does nothing (also off under `BACKPLANE_COPY=1`) |
| server | `BP_ENT_DESKTOP_AUTOLINK=1` | `POST /v1/machines/desktop/link` and `/unlink` are 404; `GET /v1/vms` keeps its old shape |

The desktop app and the web client have no switch of their own: they draw the auto-link row only when the hub publishes
`autolink` in `hub.info["enterprise"]`, which only a feature build with the run-time switch does.

## Why a release cannot ship it

- `release.yml` (which `nightly.yml` calls) builds the hub with plain `cargo build --release`: no features.
- The feature's code carries the mark `backplane-enterprise-autolink-enabled`. After the build, `release.yml` runs
  `scripts/enterprise-autolink-gate.sh` on the hub and the guard and fails if either contains it.
- `scripts/enterprise-autolink-gate.sh --repo` fails if any crate turns the feature on by default or through another feature, or
  if any workflow, packaging script or deploy file names the feature or the run-time switch.

## How it works

1. On sign-in (from Settings -> Accounts or Settings -> Machines), and at hub start when already signed in, the hub starts and
   supervises `backplane cloud link --json` (the `backplane` beside it; `docs/cloud-cli.md`) with `--token-file <home>/secrets/enterprise.json`
   and a state directory it owns. No other program has to be installed or on `PATH`.
2. That process makes a device id and a key pair, sends a certificate request to `POST /v1/machines/desktop/link` with the
   signed-in user's bearer, and gets back a short-lived certificate. The private key never leaves the desktop. There is no
   enrollment token in this flow.
3. It opens the mTLS tunnel and reports `linking`, `linked`, `connected`, `disconnected`, `error`, `stopped` on stdout; the hub
   turns those into `autolink.state` for the UI.
4. Restart: the same device id links onto the same machine row. Certificate near expiry, revoked, or a server CA change: it
   links again by itself. Sign-out: the hub runs `backplane cloud unlink` (certificates revoked, machine ended), stops the process and
   the key and certificate are deleted. A sign-in revoked on the server stops the link with `auth_expired`.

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
the hub's own tests (`cargo test --features enterprise-autolink enterprise`) cover the supervisor.

Cross-repo E2E with real processes (hub, the Enterprise server and its relay, Postgres, OIDC), from the `backplane-enterprise` checkout.
It sets `BP_ENT_RELAY_BIN` to the Enterprise repo's own relay client, which the hub then runs with that program's command names
(`desktop-link`, `desktop-unlink`, `desktop-bridge`) in place of `backplane cloud`:

    BP_TEST_ADMIN_DATABASE_URL=postgres://... \
    BP_HUB_BIN=<default hub build> BP_HUB_BIN_AUTOLINK=<hub built with the feature> \
      node e2e/desktop-autolink/run.mjs

It first proves the off state (default build even with the run-time switch set; feature build without the switch; feature
build against a server with the flag off), then the on state (sign-in alone links, restart, certificate replacement,
isolation, sign-out, re-link, revoked sign-in, no leaked secrets). See `e2e/desktop-autolink/README.md` there.
