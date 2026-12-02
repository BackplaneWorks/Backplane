# `backplane cloud`

The client of Backplane's cloud service (Backplane Enterprise) is part of the one command-line program, `backplane`
(`native/guard/src/cloud`). There is no separate relay program to install.

    backplane cloud login [--url URL] [--org WORKSPACE] [--provider NAME] [--no-browser]
    backplane cloud status
    backplane cloud logout
    backplane cloud connect [--vm NAME|ID] [--pair] [--peer-listen ADDRESS]
    backplane cloud link [--name NAME] [--relink]
    backplane cloud unlink

Which hub: `--home DIR`, else `$BACKPLANE_HOME`, else the one started with `--default` (as `backplane hub` and `backplane pair`).
`backplane cloud --help` lists every flag.

| Command | What it does |
| --- | --- |
| `login` | Signs this machine's hub in through the browser (PKCE, a loopback listener on a random port that takes one request). The server address and the token go to `<home>/secrets/enterprise.json` (owner-only), the file the hub reads. `--url` defaults to `https://enterprise.backplaneworks.com`; `--org` is your workspace's name for single sign-on; `--provider` is `google`, `github`, `microsoft`, `oidc` or `saml`. |
| `status` | Who is signed in, and the hubs that sign-in can reach. |
| `logout` | Revokes the token on the server and forgets it here. |
| `connect` | Reaches your remote hub from this machine while it runs: a local address (`--peer-listen`, by default one port per remote hub, the same every run) bridged over authenticated WSS. The first connection wakes a stopped hub; reconnections do not. `--pair` then pairs this desktop's hub with it, with nobody at the remote hub. |
| `link` | Links this desktop's hub to your account and holds its outbound tunnel (TLS 1.3 with a short-lived certificate of its own; the key is made here and never leaves `<home>/secrets/enterprise-autolink`), so your other devices reach it. Reconnects, renews the certificate, and links again when the sign-in changes. Exit codes: 3 signed out or sign-in refused, 4 the server does not link desktop hubs, 5 conflict, 6 no relay address, 7 unlinked in the portal. |
| `unlink` | Unlinks it on the server and deletes its key and certificate. |

## What runs it

- A person, at a terminal.
- The hub: `backplane cloud connect --api-url ... --vm ID --token-file ...` for a remote hub chosen in Settings, and, in a build with
  the local-only auto-link feature (`docs/enterprise-autolink.md`), `backplane cloud link --json` and `backplane cloud unlink --json`.
  It runs the `backplane` beside itself, or the guard of its install (`<prefix>/backplane`). `BP_ENT_RELAY_BIN=<program>` makes the hub
  run that program instead, with the standalone relay client's command names (`desktop-bridge`, `desktop-link`, `desktop-unlink`): tests
  and the Enterprise repo's E2E use it.

## Rules it keeps

- Client side only. It dials out (HTTPS, WSS, mTLS) and listens on loopback; no server, account, billing or provisioning code is here.
- The token is read from the sign-in file and is never printed, logged, put in a URL or passed as an argument.
- Only the hub-to-hub paths cross a bridge (`/hello`, `/healthz`, `/bots/link`, `/bots/pair/*`, `/far/*`), with no query string and only
  the signature and content-type headers; nothing a request says can name another host.
- `http://` is accepted for a server on this machine only.
- More output on stderr: `BACKPLANE_CLOUD_LOG=info` (or `debug`).

## Tests

- `native/guard/src/cloud/*` unit tests: the frame and message codecs byte for byte, the allowlists, the sign-in file, the command line.
- `native/guard/tests/cloud_cli.rs`: the program itself against a stand-in control plane and relay on loopback: sign-in (PKCE), status,
  sign-out, a request carried end to end through `link` and `connect`, `connect --pair`, `unlink`, and the server's refusals.
