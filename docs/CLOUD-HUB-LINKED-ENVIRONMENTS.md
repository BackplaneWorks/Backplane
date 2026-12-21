# Cloud Hub and linked machines, set against T3 Code

Status: follow-up spec (Wing 2, 2026-12-21), static audit of `origin/main` plus `w2/integration` (`6a28af678b`). Nothing here is built yet
unless it says "exists". It extends `docs/remote-architecture.md` §4 (T3 Code's transport) and §9 (one home for Bub); it does not reopen
the person's decisions in §9.7 (no automatic failover, moving the home is a button, the shared-settings allowlist).

The question asked: T3 Code treats every machine as a peer. What does it get right that we should match, where does that model break, and
how does a hub-centred model with a Cloud Hub get the best of both?

T3 references: `pingdotgg/t3code` `docs/user/{remote-access,updating,managed-policy}.md`, and `docs/internals/*` as cited in
remote-architecture.md §4. The "about 20 sockets on a phone over 4G" figure came from the person's brief. We have not measured it and
it is not cited as fact.

## 1. Where we stand, area by area

| # | Area | T3 Code | Backplane today (evidence) | Verdict |
|---|---|---|---|---|
| 1 | One picker for "where does this run" | Every environment (local, remote, cloud) sits in one picker for a project or thread | **Exists for new threads:** a project's `newOn` list of machines (`native/gpui/src/screens/projects.rs:197-222`). If the chosen machine has left the list, it refuses and keeps the draft. If it is only away, the thread waits for it. The hub's list holds every machine's threads | Matches for threads. **Gap:** adding a project (clone/import, `web/src/addproject.ts`) always lands on the hub the client is connected to. There is no "on Cloud Hub / on this computer / on win01" choice |
| 2 | Moving a thread to another machine | Live thread handoff between environments | **Exists:** `thread.move_machine` (`native/host/src/net/threadmove.rs`) carries context, file references, model, branch and patch. It queues while the target is away and is wired into GPUI (`screens/ctxmenu.rs:128`), Web (`web/src/sidebar.ts`), iOS (`SectionMenu.swift`) and Android (`DataSections.kt`) | Matches. **Gap:** it hides in a context menu. There is no "Continue on Cloud Hub" offer where it matters: a laptop about to sleep, or a heavy build |
| 3 | Updating every machine at once | One-click update with preview, skips and retry | **Exists:** "Update all machines & providers", with a per-machine × per-provider matrix, cancel and retry-failed (`net/machinespage.rs:277-331`, `update/fleet.rs`, `web/src/fleet-update.ts`, mobile Settings) | Matches. **Gap:** no preview of what will change before the press. Version skew between GPUI and hub is advisory only (`selfupdate.rs`), and Enterprise connect has no version gate |
| 4 | Machines that differ | "Mixed across selected environments", copy a setting to others | **Partly:** signed per-key sync of an approved allowlist: theme, language, notifications and quiet hours, default and favorite models, sidebar and project pins and groups (`net/settings_sync.rs:1-73`, `bots/ubsync.rs`) | **Gap:** no drift shown anywhere, and no "apply to all". Labs flags, snooze presets, skills and MCP config are outside the allowlist. Conflicts are wall-clock last-write-wins between peers, with no revision from the home |
| 5 | Phone and Web connections | Peer-to-peer: a client dials each environment. T3 is adding a "peer leader" to proxy | **Built in:** one foreground data socket to the selected hub. Linked machines arrive as mirrors through that hub (`feed`/`outbox`/`farsync`/`farstore`). iOS: `DataClient.swift:241,582-592`. Android: `DataClient.kt:85-89,323-367`. Hub-to-hub traffic uses one persistent `/far/ws` (`net/peerws.rs`) | We win by design. **Exception:** Android background push polls every phone-paired hub one after another, one WebSocket each, every 15 min (`PhonePush.kt:135-235`). Switching hubs keeps a cache file per hub and paints from it (`DataClient.swift:518-521`) |
| 6 | Settings, defaults and flags for a new machine | Each new box starts from its own defaults, so it drifts silently | A newly paired machine gets the allowlist through the same sync. Nothing says which machine's value won | Partly a win. **Gap:** the home should be the authority (§2.2) |
| 7 | History while workers sleep | A sleeping peer is simply gone | **Exists:** the home keeps other machines' threads under `far/` across restarts (`net/farsync.rs`, `net/farstore.rs`). Messages to an away machine queue in the outbox. A Cloud Hub wakes on open (`enterprise-vm-connect` → `/wake`, now with the refusal shown, `8743ce611e`) | We win for Cloud Hubs. **Gap:** a sleeping *desktop* worker shows only the hub's "<machine> is away" / "Wait for <machine>" (`runsOn`/`newOn`, exercised in `projects.rs` tests), with no way to tell "asleep, can be woken" from "unreachable" and no wake for linked desktops |
| 8 | Which machine is home, and moving it | No home. Every peer is equal, so a split network can give two answers | **Exists:** one home holds Bub, with a lease term as the switch (§9.5). "Make this machine the home" and Reclaim are buttons. Cloud Hub onboarding ends with an offered, never automatic, "Move Uberbot to Cloud Hub" (`d9fdc6cf17`) | We win, with no split-brain. **Gap:** none of substance. Settings → Machines could name the home in a line people actually read |

## 2. Follow-up spec (next pass)

Ordered by value for the cost. Each item names its test. None of it changes the §9.7 decisions.

### 2.1 Quick wins (each about a day, one lane)

1. **"Continue on …" where it matters.** When a turn is running on a machine that reports battery or sleep soon, or when a build is
   queued on a laptop, show one row on that thread: "Continue on Cloud Hub". It sends the existing `thread.move_machine`. Same shape on
   all four clients, from a hub-sent `offerMove {to, reason}`.
   *Test:* hub unit test that the offer appears only with a paired, reachable Cloud Hub and never for a thread already there.
2. **Choose where a project lands.** Add-project and clone take the same `newOn` list the project page uses: this computer, Cloud Hub,
   linked machines. Default to the home.
   *Test:* `clone.start {on: "<link>~<id>"}` lands the folder on that machine, and an away machine gets the same "Wait for"
   choice that `page_send` offers.
3. **Asleep or unreachable.** A linked desktop's presence carries `asleep: true` when it said goodbye for sleep, or when its last beat
   carried a sleep hint. The thread header then says "Sleeping — opens when <machine> wakes" rather than "away". Wake-on-LAN only where
   the machine opted in. No new network reach.
4. **Show the home in one line.** Settings → Machines top row: "Home: <name> (Cloud Hub) · Bub, bots and history live here" with the
   existing move button.

### 2.2 The home as the authority for shared settings

The design that astra-2 and opus-2 agreed on:

- The home publishes **revisioned** allowlisted defaults (`settings.rev`, increasing) on pair, on reconnect and on change. A machine
  applies a value only if the revision it last saw is older. An edit made offline carries the revision it was based on. If the home has
  moved on since, the edit comes back as a conflict that the person resolves in one row, not wall-clock last-write-wins. Clocks out of
  step can then no longer reorder edits.
- **Drift is shown, never silent.** Each shared row reads Inherited, Overridden here, Unsupported on <machine> or <machine> offline. A
  multi-machine selection shows "Mixed" with a preview of which keys change on which machines, then Apply or Reset, with per-machine
  acknowledgement.
- **Allowlist growth is reviewed key by key, never by wildcard.** `labs.*` is not safe as a prefix: `labs.kicad_code` turns tools on.
  Snooze presets are safe to add. Skills sync as versioned references that each machine installs only after the person agrees. Executable
  skills are never installed silently. MCP server config, credentials and paths stay local. Local policy and capabilities can always
  veto (Enterprise managed policy wins).
- Update `net/settings_backup.rs` and the Enterprise settings mirror allowlist in the same change, so the three never disagree.
- *Tests:* skewed clocks, a stale offline override, a missing provider on the target, the home moving mid-sync, and an Enterprise lock
  vetoing an inherited value.

### 2.3 One connection, including background

- Android background push stops dialling every paired hub. When the home says `capabilities.pushAggregate`, one fetch to the home
  returns the pending pushes for every machine behind it. A direct fetch stays only for hubs that are not behind this home (unrelated
  pairings).
- *Test (astra-1's harness idea):* 1 home and N = 1 and 20 linked workers, with only the home paired on the phone. Expect one foreground
  data socket, zero direct dials from the client to workers, and one background fetch to the home. A worker's thread stays readable after
  the worker sleeps and the home restarts, marked with how old it is. Nothing is sent to the worker until it is reachable.

### 2.4 Updates

- A preview before "Update all": versions from → to per machine and provider, and which machines are skipped and why (busy turn, offline,
  policy).
- A minimum client version from the hub in `hello` (`minClient`). Below it, GPUI and the phones say "Update to keep using this hub"
  instead of failing later. The Enterprise relay can read the same field before connecting.

### 2.5 For the Enterprise repo (Wings 1/3)

- The relay's idle reaper must treat a failed `/hello` probe as "unknown", not `busy: 0` (`busy` is the running-turn count since
  `0ed1217aee`).
- An optional `Idempotency-Key` on `POST /v1/vms`.
- The Enterprise settings mirror follows the allowlist in §2.2.

## 3. What we deliberately do not copy from T3

- **No automatic failover or leader election.** Two Bubs during a network split would fire routines twice (§9.4, the person's
  decision).
- **No secrets on workers.** The vault and provider sign-ins live at the home, and other machines call through it (§9.2 kind 1).
- **No client-side fan-out to workers.** Clients talk to one hub. Machines talk to each other over the signed owner link.
