# Assistant settings proposals

An agent can suggest one setting or several; the person reviews each and
accepts all, some or none. Code: `native/host/src/settings/proposal.rs` (hub),
`native/gpui/src/screens/proposal_card.rs` and `web/src/proposal-card.ts` (its
card in the thread; no client opens a dialog for it).

## What can be proposed

Every setting a person can change in Settings. `native/host/src/settings/registry.rs`
is the one list (`SPECS`): each setting's key, the label and page Settings shows,
the value an unset one behaves as, what it takes, what a change does beyond the
value, and whether a paired browser may approve it. `FAMILIES` are the settings
there is one of per project (`sandbox.project.<id>.*`, `eda.project.<id>`,
`mcp.agents.<id>`, `skills.agents.<id>`), linked machine (`bot.tools.<id>`),
phone (`notify.phone.<id>`) or shortcut (`shortcut.<id>`).

A setting the Settings pages draw that is neither in the list nor in `EXCLUDED`
(with its reason) fails `every_setting_the_pages_draw_is_registered_or_excluded_with_a_reason`
(`present/settings.rs`), and so does a label, page, value or default that
differs from Settings'. **A new setting:** add its row to Settings and its entry
to `SPECS`.

Never read or proposed, whatever the list says (`registry::blocked`):
credentials, API keys, tokens, webhooks, accounts and which one a thread uses,
Enterprise policy, and the hub's own run, session, pairing and import state. A
refusal never repeats the value it was given. Out of the list with a reason:
the task board, rules, the dictation dictionary, favourite models, and actions
(install, pair, invite, update now). What a desktop or a browser keeps to itself
(its own theme, text size, language, layout) never reaches the hub, so it cannot
be proposed either.

| Kind | Examples |
|---|---|
| Reaches the network | `web.enabled`, `web.forwarding`, `lan.listen`, `voice.engine`, `git.auto_push` |
| Runs a program or lifts a limit | `kicad.path`, `sandbox.profile`, `mcp.agents.<project>`, `limits.budgets` |
| Kept outside the log | `web.forwarding`, `lan.listen`, `blender.runtime`, `notify.phone.<phone>`, `shortcut.<shortcut>` (`settings/outside.rs`) |

These say on the card what they do ("Exposes the Web UI on your tailnet via
Tailscale HTTPS. Only paired browsers get in."). A path is a whole path or
`auto`; `lan.listen` takes only one of this computer's own local addresses.

### The Web UI on the tailnet

`web.enabled` on is Browser access; `web.forwarding` on is Settings' **Set up
private HTTPS forwarding**, and needs Browser access on, today or in the same
proposal. Once accepted, the hub waits (up to 90 s) for its own plan for
Tailscale and hands it back to `webprovision::request_setup`, as the button
does. The thread is told the address, or what Tailscale still needs. There is no
"off": turning `web.enabled` off removes the forwarding and disconnects every
browser.

## Tools

`settings_inspect {find?, project?}` lists those settings, each with its label,
Settings page, effective value now (an unset one as its default) and what it may
be set to, plus the installed models, the projects, this computer's local
addresses and how the Web UI stands. `find` keeps the ones with those words
(shortcuts are listed only then); `project` adds that project's own. It never
returns credentials; a start page is shown without its sign-in and query.

`settings_propose {reason, items: [{key, value, reason}]}` (1 to 24 items)
opens an approval ask in the requesting thread. An item whose setting already
has that value is dropped; nothing left to change is an error. The older
`{on, chain}` form still works and becomes the fallback items. The tool never
applies anything, and there is no agent-facing apply or approval tool.

## The ask

Its options are `{v: 2, reason, items: [{key, old, new, reason, of?}]}`:
the value each setting had when proposed (`old`), the one proposed, and the name
of the project, machine, phone or shortcut it is of. A 0.16
record `{old_on, old_chain, new_on, new_chain, expires}` reads as its fallback
items. The thread picture's ask card carries `proposal: {reason, from,
stale, items: [{key, label, page, current, proposed, effect, reason}]}`,
every text as the person reads it, which the card draws; `stale` is true once
any of its settings moved. Its plain `detail` lists the same for clients that
do not draw it.

Answers: `accept` (every item), `accept:<key>,<key>` (those only), `decline`
(also `deny` and `session`: a generic session permission never applies a
proposal). Accepting a key the proposal does not name changes nothing and
leaves the ask open. Proposals have no time limit, but a hub restart closes
an open one unanswered, as it does every approval, and tells the agent, who can
propose it again. Accepting when one of the
chosen settings no longer has the value it was proposed against, closes the
ask `stale` and applies nothing; settings not chosen may have moved. What is
chosen must stand alone: a default model without the provider it was proposed
with (when today's provider cannot run it), failover on without an order, or
forwarding without Browser access is refused with a sentence and the ask stays
open. A key named twice counts once. Only the chosen settings are written.

What is accepted goes through the same code as the press in Settings:
`set::prepare` (every check) and `set::applied` (every side effect: browsers
disconnected, KiCad backend switched, telemetry choice, sync to the owner's
machines and the Enterprise backup). A check that refuses one setting writes
none. What is kept outside the log is done after; one that fails is said in the
thread. An Enterprise policy that forbids the press forbids accepting it.

A paired browser cannot accept a setting its own policy (`data/webpolicy.rs`)
keeps to a desktop or a phone: web access, forwarding, local network, program
paths, Blender's choice, the start page, automatic pushes, the update channel,
telemetry, a phone's alerts, scripted-skill grants, a bot's tools, streamer
mode, and what sends speech out or keeps the microphone open. It can untick
those and accept the rest.

Any write to a proposed setting (Settings, a page's own button, another
machine's sync, a bot's tool, or an accepted proposal) closes every other open
proposal that names it as stale in the same batch, even a write that restores
the original value. The state policy does it for every batch
(`Policy::stale_proposals`, `state/policy.rs`), so no writer has to remember to.
The ask, its exact proposal and the decision are recorded in the event history.

Applying a proposal does not itself start, stop or resume a conversation. When
fallback is enabled, later provider-limit handling can switch active threads
and bots to a later eligible model, or hold work when the order is exhausted.
Never put secrets in a proposal.
