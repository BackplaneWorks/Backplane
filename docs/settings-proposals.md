# Assistant settings proposals

An agent can suggest one setting or several; the person reviews each and
accepts all, some or none. Code: `native/host/src/settings/proposal.rs` (hub),
`native/gpui/src/screens/proposal_card.rs` and `web/src/proposal-card.ts` (its
card in the thread; no client opens a dialog for it).

## What can be proposed

A closed allowlist (`SPECS`), each key with the values it may take. Each
carries the label and page Settings itself shows (a test keeps them in step):

| Key | Values |
|---|---|
| `ui.theme` | `dark`, `light` |
| `notify.needs`, `notify.settled`, `notify.reminders`, `notify.all`, `notify.quiet.urgent` | `on`, `off` |
| `notify.quiet` | `off` or `HH:MM-HH:MM` |
| `agent.provider` | an installed provider id |
| `agent.model` | `default`, or a model of the default provider the proposal leaves |
| `agent.thinking`, `agent.suggest`, `fallback.on` | `on`, `off` (`fallback.on` needs an order) |
| `viewer.mech` | `solidcraft`, `backplane` |
| `labs.kicad_code` (Labs → KiCad Code Mode, Beta) | `off` (default) on every hub, `on` only on Linux x86-64 or ARM64 hubs with sandbox support |
| `files.max.mb` | 1..4000 |
| `update.channel` | `stable`, `beta`, `nightly` |
| `fallback.chain` | comma-separated installed `provider/model`, at most 16 |

Nothing else: no credential, account binding, folder, path, port, pane or
build state. A key outside the list is refused and no proposal is stored.

## Tools

`settings_inspect` lists those settings, each with its label, Settings page,
effective value now (an unset one as its default) and what it may be set to,
plus the installed models. It never returns credentials.

`settings_propose {reason, items: [{key, value, reason}]}` (1 to 24 items)
opens an approval ask in the requesting thread. An item whose setting already
has that value is dropped; nothing left to change is an error. The older
`{on, chain}` form still works and becomes the fallback items. The tool never
applies anything, and there is no agent-facing apply or approval tool.

## The ask

Its options are `{v: 2, reason, items: [{key, old, new, reason}]}`:
the value each setting had when proposed (`old`) and the one proposed. A 0.16
record `{old_on, old_chain, new_on, new_chain, expires}` reads as its fallback
items. The thread picture's ask card carries `proposal: {reason, from,
stale, items: [{key, label, page, current, proposed, reason}]}`,
every text as the person reads it, which the card draws; `stale` is true once
any of its settings moved. Its plain `detail` lists the same for clients that
do not draw it.

Answers: `accept` (every item), `accept:<key>,<key>` (those only), `decline`
(also `deny` and `session`: a generic session permission never applies a
proposal). Accepting a key the proposal does not name changes nothing and
leaves the ask open. Proposals have no time limit. Accepting when one of the
chosen settings no longer has the value it was proposed against, closes the
ask `stale` and applies nothing; settings not chosen may have moved. What is
chosen must stand alone: a default model without the provider it was proposed
with (when today's provider cannot run it), or failover on without an order,
is refused with a sentence and the ask stays open. A key named twice counts
once. Only the chosen settings are written; a shared one then syncs to the
owner's machines and the Enterprise backup as a write in Settings does.

Any write to a proposable setting (Settings, `setting.set`, or an accepted
proposal) closes every other open proposal that names that setting as stale in
the same batch, even a write that restores the original value. Every writer of
those settings must call `proposal::invalidate` on its batch. The ask, its
exact proposal and the decision are recorded in the event history.

Applying a proposal does not itself start, stop or resume a conversation. When
fallback is enabled, later provider-limit handling can switch active threads
and bots to a later eligible model, or hold work when the order is exhausted.
Never put secrets in a proposal.
