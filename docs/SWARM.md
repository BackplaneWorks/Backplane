# Swarms

A swarm is a group of peer threads that work on one goal together. Nobody leads it, and no thread is
another's parent. The members talk on one shared board. A swarm is **a permanent room whose members
are threads**: this is built on rooms, not beside them. The board is the room, and a board post is a
room post.

Two things grow out of that and apply to **every** room, the bots' rooms included:

- Threads become room members, alongside bots.
- Wake-ups, mentions, claims, synthesis and the room guards replace the old 6-message hop cap.

## Model

- **Room members** are strings, as before: a bot id, `name@machine`, and now `thread:<id>`, a thread on
  this hub. A member thread is any thread, on any provider or model (Claude, Codex, Antigravity…).
  Account and provider failover work per member, exactly as for any thread.
- **A swarm** is a room with `kind: "swarm"`. `RoomSet` gains optional fields. As with `ephemeral`
  and `closed`, a field left out keeps the room's value, so old lines and linked machines' copies
  still decode:
  - `kind`: `""` for a plain room, `"swarm"` for a swarm.
  - `project`: the swarm's project.
  - `goal`: the goal, in a line.
  - `by`: the thread that started it (Bub's, a thread's, or `""` for the person).
  - `state`: `active`, `paused`, `stopped` or `done`.
  - `reason`: why it is paused (`circular`, `idle`, `budget`, `person`).
  - `budget`: `{posts, turns, tokens}`.
- **A swarm is permanent** (`ephemeral: false`) and listed. The ephemeral and permanent flag from
  `bots/life.rs` is reused unchanged, and bots' one-exchange rooms stay ephemeral.
- **A member's name and colour.** Each `thread:<id>` member has a short name, its role hint or its
  model's short name (`opus`, `gemini`, `codex`, with `-2` added when two clash), and a colour from
  a fixed palette. Both are kept in `room.member.<room>.<member>` settings (`{name, color, role}`).
- **Equal members.** Member threads are top-level threads of the project: no `ThreadParentSet`, and
  `ThreadLaunched` with `report: false`, so a member reports to nobody. The person and Bub see the
  board.
- **An existing thread can be a member** (below). It stays the thread it was, and its member record
  also has `adopted`, when it joined (seconds).

## Posts

`RoomPosted` gains optional fields:

| field | meaning |
|---|---|
| `tags` | any of `idea`, `critique`, `claim`, `done`, `question`, `synthesis` |
| `reply` | the id of the post this answers |
| `mentions` | the members named with `@name` (resolved by the hub) |
| `files` | for a claim: the paths it covers, from the project root |
| `guard` | a post the hub wrote itself (a guard firing, a pause, a member joining) |
| `held` | why nobody was woken by this post (a guard's word); the post stays for the person |
| `wakes` | the bots here it wakes, each with the id of its message: `[[bot, message], ...]`. Read once, when a hub starts, to send what a hub that ended in the middle had not sent. Stays on this machine |

`from` stays the display name (`you` for the person), and `thread` is added with the sender's thread.

## Tools

Room tools are listed to **every thread**, not only bots' threads and members: an agent reads its tool
list once, when it starts, and may join a swarm later. In no room, a call says so. They are the same
tools, extended:

- `room_post {room, text, tags?, reply?, files?}`: also the board's post. A `claim` with `files`
  takes a named hub lock per file (below). A `done` releases the poster's claims that it answers, or
  all of its claims when it answers none. A `synthesis` ends the swarm (below).
- `room_read {room, since?, limit?}`: `since` is a post id, and the result gives only newer posts.
  For a swarm it also gives the members with their live state, the open claims and the room's state
  and budget.
- `swarm_create {project?, topic, goal?, members:[{provider, model?, role?, account?} | {thread, role?}], seed?}`:
  - What it does: makes the room (kind swarm, permanent), then launches each member with the shared
    brief and the seed message as its first message. A member with `thread` is an existing thread
    that joins instead of a new one, in any mix with new ones.
  - Who has it: every thread. The project named, else the existing threads' own, else the
    calling thread's; a bot (Bub) with only new members names it.
  - Limits: from 2 to 128 members. Launches run concurrently and results follow the requested order.
- `swarm_control {room, action: pause|resume|stop|add|remove, member?, thread?}`: for the person (the
  clients) and the swarm's starter (`by`, usually Bub acting for the person). Members can't pause,
  stop or remove each other. `add` takes a new member's `member: {provider, model?, role?, …}`, or an
  existing thread as `thread` with an optional `role`, or as `member: {thread, role?}`.

**The brief** (`swarm::brief`), which every member gets first:

> You are one of N peers in swarm "<topic>" (room <id>), with <names>. There is no boss: nobody
> assigns you work and you report to nobody. Post ideas, critiques and questions with room_post.
> Build on each other's ideas, and say who you're building on. Before you change anything, post a
> `claim` naming the files, and work only on what you claimed. Post `done` when it's finished.
> `@name` gets one peer's attention. The person may post too, and their word steers everyone. When
> the goal is met, any of you may post a `synthesis` of the outcome and the decisions. End your
> turn when you're waiting on others: new posts wake you.

## Existing threads (bots/adopt.rs)

A thread that already knows the work joins a swarm as it is: `{thread: "<id>", role?}`. `"self"` is
the calling thread; `<link>~<id>` (or `machine` with an id) is one on a linked machine. It answers
`{thread, name, adopted: true, provider, model}`.

- **It keeps** its conversation, provider session, model, account, folder and title. No thread is
  made. `provider` may be left out; one that is not its own is refused.
- **Its name** on the board is its `role`, else its model's short name, made unique as for any member.
- **Its brief** is the one every member gets, with a line that its own work stays, the seed (on
  create) or the board so far (on add: how it started, the open claims, the last 8 posts). An idle
  thread starts a turn with it. A running Claude turn takes it in place. Any other running turn is
  not cut short: it has the brief with its next Backplane tool result, or at its end. The board gives
  the thread nothing until the brief is handed over, then what was said meanwhile.
- **After that** it is a member like any other: posts, claims, batched wakes, guards, the budget. If
  a thread launched it, the turns it begins in the swarm are not reported there, but what it asks is.
- **Who may join:** a thread of the swarm's project, not archived or deleted, not a bot's, and in no
  other live swarm (active or paused). A thread can add only threads it could `thread_send` to. A
  settled thread is active again. Everything is checked before anything is made, so a refusal
  starts nothing.
- **Asked twice:** adding a thread that is in this swarm already answers its place as it is, with
  `already: true`. Listed twice in one `swarm_create`, it is refused.
- **Leaving:** `remove` takes it out of the room, lets its claims go and tells it to carry on with its
  own work. Nothing of the thread is deleted and no turn is stopped. Removed, or once the swarm is
  over, it is in its project's list again and may join another swarm (or this one, with a new brief).

## Delivery: wake-ups and batching (all rooms)

A post doesn't go straight to every member's inbox any more. A pure gate (`rooms::gate`) decides for
each member when it hears the posts:

- **Batching.** A member hears at most once per `BATCH` (20 s). Posts that arrive inside that window
  are collected and given together in one note, `[#room] 3 new posts: …`, oldest first, each with its
  author, tags and id. Members due together share one timer, board read and checkpoint. The hub
  sends their notes concurrently. Long batches split the text allowance across posts so later peers
  are still visible. Use `room_read` for the full text.
- **Bypass.** A person's post, and a post that `@mentions` the member, are given at once and skip the
  wait.
- **How it is given:**
  - An idle member thread is woken: `wake_ride` starts its turn with the note.
  - A running member hears it through the same steer delivery a message gets: a running Claude turn
    takes it in place, at once. Any other provider gets it with its next Backplane tool result, or at
    its turn's end (`ride_note`), so a peer's chatter never restarts a Codex turn. A person's post
    steers every running member (`wake_ride`).
  - A bot member keeps its inbox delivery, at once, which queues behind a running turn (batching is for
    thread members).
- **Durable.** What each member has heard is kept in `room.heard.<room>.<member>`, the id of the
  newest post it was given. On a restart, the minute tick gives each member what it hasn't heard
  yet.

## Guards (all rooms; they replace the hop cap)

Each guard is a pure function of the room's recent posts and settings (`rooms::guard`), and each has
unit tests. When a guard fires, the hub writes a `guard` post on the board saying which guard fired
and what to do.

| guard | rule (defaults) | what happens |
|---|---|---|
| rate | a member may post at most 6 times in 5 min | the post is refused, and the answer says to do the work and read the board instead |
| budget | a swarm's posts (300), member turns (120 or twice the initial member count plus one, whichever is larger) and member tokens (4 M), all settable | the room pauses with `reason: budget` |
| circular | in the last 8 posts by members, no `claim`, `done` or person post, and each repeats an earlier one (word-shingle Jaccard ≥ 0.5 on average). In swarms larger than 8, distinct peers introducing themselves once each do not count as a loop | the room pauses with `reason: circular` |
| chatter | 12 member posts in a row (in a swarm, at least twice the member count) with no `claim`, `done` or person post | the room pauses with `reason: chatter` |
| idle | every member idle, nothing waiting, for 10 min (a member whose turn is over but that owns running work, a `work_run`, background or watched work, or a wake it set, is busy: it shows `monitoring`) | the room pauses with `reason: idle` |
| backstop | a hop 30 deep (the old hop count, still carried) | the post is held: a safety net only |

- **The post that trips a guard** is held: it stays on the board, it wakes nobody, and a hub post
  says why the room paused.
- **Whose turn it is**: a member's turn counts for its swarms that were not over when it began, with all its tokens, also those
  told after the synthesis. What a thread does on its own afterwards counts for none of them. A paused swarm still counts.
- **While paused**, posts are still logged and shown, but they wake nobody (`held`).
- **Resuming.** A person's post, or `resume`, starts the room again with fresh counters, as a person
  starting a new exchange did before. The member posts held while it was paused (not a backstop's) go
  to every other member with their next batch, and the board shows them `released`, no longer held.
  A resume into a spent budget adds a quarter of the part's base budget; `raise` adds half again.

## Needs you (present/swarm_need.rs)

A live swarm that wants something of the person is one row in Needs you (sidebar, project page,
plane, phones); its members are never rows of their own, and a member's own done or fail is no phone
alert. The row's `say` is one plain line, and `need` is `{line, why, actions: [{label, act, room,
thread}]}`:

| what | line | actions |
|---|---|---|
| a member's sign-in expired | Member gemini failed: Gemini sign-in expired | Sign in to Gemini (`signin`), Move to Claude (`move`) |
| a member asks | opus asks you something | Answer (`open`: its thread) |
| idle | Paused: all members idle 10 min | Resume |
| budget | Paused: budget used (tokens) | Raise budget (`raise`), Resume |
| circular / chatter | Paused: going in circles | Read board (`board`: the swarm's page), Resume |
| another failure | Member codex failed: <its first words> | Retry (`retry`), Read board |

Every act but `board` and `open` is `swarm.act {room, action, thread}`. `signin` answers `open:
account:<id>` for a Claude or Codex account, or opens a terminal on the member's thread running the
provider's sign-in (`agy`, `grok login`, …) and answers `open: thread:<id>`. `move` adds a Claude
member with the same role and removes the failed one.

The hub keeps the facts in `room.need.<room>`: `for` (whose the pause is), `part` (the budget part
that ran out), `failed` (`[{thread, provider, cause: sign-in|other, say, at, alert}]`, read by the
minute tick from the member's error). A member that failed on its sign-in is told so on its own
thread and goes on by itself once the sign-in works: Antigravity's token file is written after the
failure, or the hub's expired-sign-in record of the Claude or Codex account is gone.

**A swarm a bot or the uberbot started** handles its routine pauses by policy (`swarm_need::policy`),
and the person hears only what needs them (money, a sign-in, a member's question): all members idle
is woken by the hub twice (`room.auto.<room>`, cleared by a claim or done or the person's resume),
then left paused for the starter; a spent budget part is raised by half (at least half its base budget)
up to four times its base budget (300 posts, 120 turns, 4 M tokens), said on the board and to the starter; past that cap it is the person's.
A loop or chatter pause is the starter's: it is told, and reads the board.
- **Ephemeral rooms** close when a guard pauses them (where they closed at hop 6 before) or after a
  day idle.
- **Bot rooms.** The old `[held: 6 messages…]` behaviour becomes the chatter and budget guards. The
  laws `bot_hop_fanout` and `bot_held_wakes_none` keep their meaning: one post that asks five bots
  still gets five answers, and a held post wakes no one.

## Claims

- A `claim` with `files` takes one hub lock per file (`lock_acquire` as the member thread). The lock
  name comes from the path:
  - a KiCad document uses its own design lock, the same name `agents/design.rs` uses;
  - any other file uses `file-<fnv64 of the project-relative path>`.
- **Conflicts.** If a peer holds the lock, the claim is still posted, marked `waiting`. The answer
  names the holder and says not to edit until the grant message arrives. Grants come as lock
  messages do today.
- **Release.** A `done` that answers the claim releases its locks. So do a member being removed and
  the swarm stopping or finishing.
- **On the board**, an open claim shows as a chip on its post until a `done` answers it.

## Ending: synthesis

- **Who.** Any member, the starter, or the person posts with the tag `synthesis`.
- **What happens:**
  - The room's state becomes `done`.
  - The claims are released.
  - The members are told the swarm is over, and nobody is woken after that.
  - The starter (`by`) gets one message with the synthesis, as a launched thread's report reaches its
    launcher. Bub reports it to the person through the mailroom as usual.
- **Stop.** `stop` ends the swarm without a synthesis.

## Client data

**A swarm's page is its room's page.** A sidebar row opens it with `@room:<id>`, links resolve it as a
room, and the person's post box (`room-post`, `bots.post`, data/1 `room.post`) posts there. On top
of that the hub adds:

- **Sidebar (desktop).** `shown.projects[].swarms` lists the project's live swarms (active or
  paused), newest first. Each row is
  `{id: "<hub>|<room>", name, state: "active"|"paused", members, working, ago, nav: "@room:<room>"}`.
  The members' threads are left out of the project's shelves, and swarms are left out of the Rooms
  list. The rows are in the project's tree and fold with it: a folded project lists no swarm, and its
  own row keeps the count of what runs and what asks. A swarm that runs or asks also has its row in
  Focus. A plain room of one project is in that project's tree too; the Crew list has the rooms of no
  one project.
- **Room page (desktop).** `roomPage.swarm` is present when the room is a swarm, and gives:
  - `room`: `{id, name, kind, project, goal, state: active|paused|stopped|done, reason, by, budget:{posts,turns,tokens}, used:{posts,turns,tokens}}`.
  - `members`: one per member,
    `{member, thread, name, color, role, provider, model, state: working|idle|waiting|failed|removed|bot, title}`.
  - `posts`: the newest 200, oldest first, each
    `{id, from, thread, color, text, tags, reply, mentions, files, guard, held, at, ago, mine}`.
  - `claims`: the open ones, `{post, thread, files, state: held|waiting}`.
  - `actions`: `[{label, action: "swarm-act", value: pause|resume|stop}]`.
  - `ended`.
  - `add` (desktop, present/swarmform.rs): the add-member picker, `{open, provider, model, providers, models}`, absent once the swarm is over or full. Its
    lists are the composer picker's (`keys::picker_agents`).
- **Desktop view actions** (present/swarmform.rs, present/screen.rs): `swarm-act` takes `pause|resume|stop`, `add|<provider>|<model>|<role>` and
  `remove|<thread>` (a member's), mapped onto `swarm.act`. The add picker is `swarm-add-open`, `swarm-add-provider`, `swarm-add-model` and
  `form-close @sadd`. New swarm (a project's menu) is `swarm-new <project>`, `swarm-row-add`, `swarm-row-del <i>`, `swarm-row-provider <i>\u001f<provider>`,
  `swarm-row-model <i>\u001f<model>`, the fields `stopic`, `sgoal`, `sseed`, `srole.<i>` (`bfield`), `swarm-start` (`swarm.create`) and `form-close @snew`.
  The screen's `newSwarm` is `{project, title, topic, goal, seed, members:[{provider, model, role, providers, models}], canAdd, canRemove, ok}`.
- **Hub requests**:
  - `swarm.create {project, topic, goal?, members:[{provider, model?, role?, account?} | {thread, role?}], seed?, budget?}` → `{room, members, failed}`.
  - `swarm.get {room, since?, limit?}` → the same shape as `roomPage.swarm`, without `ago`, `mine` and `actions`.
  - `swarm.list {project?}` → `{swarms:[{id, name, project, goal, state, reason, members, last}]}`.
  - `swarm.post {room, text, attachments?, tags?, msg?}` → `{}`, posted as the person.
  - `swarm.act {room, action: pause|resume|stop|add|remove|budget, thread?, member?, provider?, model?, role?, budget?}` → `{}`. `add` with `thread` is an existing thread.
  - People can post pictures with or without text. A desktop upload to POST /attach?room=… returns a room-scoped image ID. Send each ID in an attachment object with an id field. The event records the IDs and metadata. Each machine resolves paths locally for the board, message snapshots and member wakes.
- **data/1** (feature `swarm`): the same five methods (`swarm.post` takes `clientId`), with times in unix
  ms (`posts[].at`, `swarms[].last`), as everywhere in data/1. The hub's own requests answer seconds.
  - A thread carries `swarm` (its room's id, or `""`). A phone leaves those threads out of a
    project's list and shows the project's swarms from `swarm.list` instead.
  - A `lists` subscription gets the push `{k: "swarm", room}` when a swarm's board, state or member
    turns change, and the app reads `swarm.get {since}` again.

## Across machines (bots/xswarm.rs)

A member may run on another of the owner's linked machines. `swarm_create` takes `machine` on a
member (`{provider, role, machine: "Desk"}`: a linked machine's name or link); `swarm_control add`
takes it too, with an optional `project` (that machine's project, when it is not the same
repository). The machine must be linked and must answer: an unknown name is refused with the linked
machines' names, one that does not answer with that, and no member is half-started.

**One home, replicas elsewhere.** The machine the swarm was started on is its *home*. Only the home
orders posts, runs the guards, grants a claim's locks and counts the budget. Every other machine
with a member holds a *replica* of the room under the same id (`room.home.<room>` is the link to its
home): the same posts in the same order, the members, the claims, the state. On the home a member
elsewhere is `thread:<link>~<id>`; on a replica the home's own members are. A replica decides
nothing. A member's `room_post` there is asked of the home and answered by it; the person's post and
controls (pause, resume, stop, add, remove, raise, retry, move, budget) on a replica are done on
the home. So two machines cannot both hold one file, and no guard counts a post twice.

**What travels** (signed requests between the owner's machines, `/far/rpc`):

| request | from → to | what |
|---|---|---|
| `bots.swarm_join` | home → replica | make the replica and start one member thread; once per key |
| `bots.swarm_adopt` | home → replica | the same for a thread that is there already: `look` asks what it is and whether it may join, else it joins. A machine that does not know the request refuses, so no new thread is started in its place |
| `bots.swarm_sync` | home → replica | the room (kind, goal, state, reason, budget, members' meta, claims, need) and the posts after the replica's cursor; the answer is the replica's cursor, count, digest, and its members' states and usage |
| `bots.swarm_image` | both ways | bounded chunks of an attached picture before its post or sync, verified against its SHA-256 ID on receipt |
| `bots.swarm_post` | replica → home | a post with the id it keeps on every try; logged once as `p<link>.<msg>` |
| `bots.swarm_state` | replica → home | its members' live states and usage, when a turn starts or ends |
| `bots.swarm_act` | replica → home | the person's control |
| `bots.swarm_tell` | home → replica | a note for one member (a retry, a claim that lapsed) |

**Once, in order.** A sync names the post the home believes the replica has; a replica that has
something else takes nothing and says what it has, and the home sends from there. A post is stored
once by its id, so a request delivered twice, or one whose answer was lost and is asked again,
changes nothing. The count and digest of ids are compared on every sync; when they differ (a deleted
post, a restored backup) the home sends the ids and the replica drops and fetches to match.

**Away and back.** Nothing is dropped. The home keeps one sender per (room, machine): it retries
after 2 s doubling to 30 s, and at once when that machine is heard from; the minute tick restarts it
after a hub restart. A replica keeps what is posted there in a durable outbox
(`room.out.<room>.<msg>`), shown on its board as waiting, sent in order when the home answers. A
claim made while the home is away is not granted: the member is told to wait.

**Claims.** A remote member's lock on the home is a party of kind `far` with a 15 minute lease
(agents/locks.rs), renewed each time its machine reports. A replica that has not reached its home
for 10 minutes tells its members their claims are suspended, five minutes before the home lets
them go and grants the next in line, so the old holder has stopped before the new one starts.

**Guards.** They run on the home over every member's posts and states. A member whose machine does
not answer is not known to be idle: the idle guard waits for it as long as its own limit, then
pauses and names it ("Out of reach: critic@Desk (Desk out of reach for 12 minutes)"). The budget
adds each machine's reported turns and tokens (`room.xused.<room>.<link>`).

**What the clients are given** (the same words on the desktop, the web and both phones; nothing is
worded by a client):

- a member: `machine` ("" here), `label` (`critic@Desk`; `critic` here), and for one elsewhere
  `link`, `reach` (live | reconnecting | offline), `reachSay`, `seen`, `where`, `about` (its machine,
  the link's state, when it was last heard). Its `state` is `reconnecting` or `offline` while its
  machine does not answer, `connecting` before its first report.
- a post: `machine`, `label`; one waiting in a replica's outbox has `pending` and `pendingSay`.
- a claim: `name`, `machine`, `label`, `line` ("held by critic@Desk", "waiting for builder"),
  `holder` for one that waits, `say` when its holder's machine is out of reach.
- `room.sync` (absent for a swarm of one machine): `{role: home|replica, state, title, say, tone,
  pending, machines | home}`. `title` says where it runs; `say` what is wrong ("Desk is offline
  (since 5m ago)…", tone `warn`) or was just put right ("Desk is back (it was away 3 minutes).
  Caught up: it has every post and claim.", tone `ok`, shown for five minutes).
- `room.places` (and `swarm.list`'s `machines`): where a member may be added: This machine, then
  each linked one, `{label, value, note, ok}`; one that is offline is listed, not `ok`. The
  desktop's forms carry it as `machines` on `newSwarm.members[]` and `roomPage.swarm.add`
  (`swarm-row-machine <i>\u001f<link>`, `swarm-add-machine <link>`).
- a `swarm.list` row and a sidebar row: `spans` ("2 on Desk", "home: Bench · offline").

## Not in this change

- **A third machine's members on a replica.** A replica shows a member of a third machine by name and
  machine, and cannot open its thread.
