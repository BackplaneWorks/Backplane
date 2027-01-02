// SwarmModel (Backplane/SwarmModel.swift) against hand-made rows and the hub's swarm.get shape (native/host/src/bots/swarm.rs `board`). Compiled with
// SwarmModel.swift alone, outside the app: scripts/mobile/ios-unit-tests.sh.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }

var firstRead = SwarmFirstRead()
firstRead.failed("offline")
check(firstRead.problem == "offline" && !firstRead.loaded, "first failure offers retry")
firstRead.received()
firstRead.failed("late")
check(firstRead.loaded && firstRead.problem.isEmpty, "reconnect clears first failure and a late failure stays hidden")

check(Swarm.canPost("", images: 1) && Swarm.canPost("caption", images: 1) && !Swarm.canPost(" ", images: 0), "image-only and captioned posts")
let picture = try JSONDecoder().decode(DSwarmPost.self, from: Data(#"{"id":"p","from":"you","text":"","images":["photo.png"]}"#.utf8))
check(Swarm.isUserBubble(picture) && picture.images == ["photo.png"], "human image-only bubble")

// the project list: only this project's live swarms, in the hub's order
let rows = [DSwarmRow(id: "r3", name: "c", project: "p", state: "paused"), DSwarmRow(id: "r2", name: "b", project: "p", state: "done"),
            DSwarmRow(id: "r1", name: "a", project: "p", state: "active"), DSwarmRow(id: "r0", name: "z", project: "q", state: "active"), DSwarmRow(id: "r9", name: "s", project: "p", state: "stopped")]
check(Swarm.listed(rows, project: "p").map(\.id) == ["r3", "r1"], "listed: active and paused of the project", Swarm.listed(rows, project: "p").map(\.id))
struct T { var id: String; var swarm: String }
check(Swarm.members([T(id: "a", swarm: ""), T(id: "b", swarm: "r1"), T(id: "c", swarm: "r3")], swarm: \.swarm, id: \.id) == ["b", "c"], "members: threads with a swarm are left out")

// the hub's swarm.get, decoded forgivingly
let unchanged = (0..<100).map { DSwarmPost(id: String($0)) }
let samePosts = Swarm.merge(unchanged, [])
check(unchanged.withUnsafeBufferPointer { a in samePosts.withUnsafeBufferPointer { b in a.baseAddress == b.baseAddress } }, "status-only update shares post storage")
check(Swarm.merge(unchanged + [DSwarmPost(id: "waiting", pending: true)], []) == unchanged, "missing pending post still disappears")

let json = #"""
{"room":{"id":"r1","name":"debounce","kind":"swarm","project":"p","goal":"pick a debounce","state":"paused","reason":"circular","by":"","budget":{"posts":300},"used":{"posts":4}},
 "members":[{"member":"thread:t1","thread":"t1","name":"opus","color":"#3b82f6","role":"","provider":"claude","model":"opus","state":"working","title":"debounce · opus"},
            {"member":"bot1","thread":"","name":"Mochi","color":"#f97316","role":null,"provider":"","model":"","state":"bot","title":""}],
 "posts":[{"id":"p1","from":"opus","thread":"t1","color":"#3b82f6","text":"Idea: an integrator.","tags":["idea"],"reply":"","mentions":[],"files":[],"guard":false,"held":"","at":1700000000},
          {"id":"p2","from":"gemini","thread":"t2","color":"#f97316","text":"I take it.","tags":["claim"],"files":["src/debounce.rs"],"images":["out/plot.png"],"guard":false,"held":"","at":1700000001},
          {"id":"p3","from":"hub","thread":"","text":"The swarm paused: it went in circles.","tags":[],"guard":true,"held":"","at":1700000002},
          {"id":"p4","from":"codex","thread":"t3","text":"again the hall sensor","tags":[],"held":"circular","at":1700000003},
          {"id":"p5","from":"you","thread":"","text":"Use the integrator.","tags":["synthesis"],"at":1700000004}],
 "claims":[{"post":"p2","thread":"t2","files":["src/debounce.rs"],"state":"waiting"}]}
"""#
let b = try! JSONDecoder().decode(DSwarmBoard.self, from: Data(json.utf8))
check(b.room.state == "paused" && b.room.reason == "circular" && b.room.goal == "pick a debounce", "room", b.room)
check(b.members.count == 2 && b.members[0].thread == "t1" && b.members[1].role == "" && b.members[1].state == "bot", "members (a null role is empty)", b.members)
check(b.posts[1].images == ["out/plot.png"] && b.posts[0].images.isEmpty, "post images decoded", b.posts[1].images)
check(b.posts.map(\.id) == ["p1", "p2", "p3", "p4", "p5"], "posts in order", b.posts.map(\.id))
check(b.posts.map(Swarm.look) == [.plain, .plain, .hub, .held, .synthesis], "looks", b.posts.map(Swarm.look))
check(Swarm.labels(b.posts[4]) == [] && Swarm.labels(b.posts[0]) == ["idea"], "synthesis is drawn by its box, not a label")
check(Swarm.waiting(b.posts[1], b.claims) && Swarm.open(b.posts[1], b.claims) && !Swarm.waiting(b.posts[0], b.claims), "a claim's files wait while its claim does")
check(!Swarm.open(b.posts[1], []), "a claim a done answered is no longer open")
check(Swarm.ms(1700000000) == 1700000000000 && Swarm.ms(1700000000000) == 1700000000000 && Swarm.ms(0) == 0, "seconds to ms")

// re-reading with since: new posts at the end, a post already shown replaced in place
check(Swarm.since(b.posts) == "p5" && Swarm.since([]) == "", "since: the newest post shown")
var held = b.posts[0]; held.held = "rate"
let m = Swarm.merge(b.posts, [held, DSwarmPost(id: "p6", text: "next")])
check(m.map(\.id) == ["p1", "p2", "p3", "p4", "p5", "p6"] && m[0].held == "rate", "merge", m.map(\.id))
check(Swarm.merge([], b.posts).map(\.id) == b.posts.map(\.id), "merge into nothing")

// a swarm across machines: a member elsewhere is badged with its machine, a member here is not; the hub's lines are kept as worded
let xjson = #"""
{"room":{"id":"r1","name":"x","state":"paused","reason":"idle",
   "sync":{"role":"home","state":"offline","pending":0,"tone":"warn","title":"Runs here · 1 member on studio-mac.local (offline)","say":"studio-mac.local is offline (since 5m ago)."},
   "places":[{"label":"This machine","value":"","note":"","ok":true},{"label":"studio-mac.local","value":"l1","note":"offline","ok":false},{"label":"Desk","value":"l2","note":"","ok":true}]},
 "members":[{"member":"thread:t1","thread":"t1","name":"builder","state":"idle","machine":"","label":"builder"},
            {"member":"thread:l1~t9","thread":"l1~t9","name":"critic","state":"offline","machine":"studio-mac.local","label":"critic@studio-mac.local","reach":"offline","reachSay":"offline since 5m ago","about":"critic@studio-mac.local runs on studio-mac.local. Link: offline since 5m ago. Last heard 6m ago."}],
 "posts":[{"id":"p1","from":"builder","thread":"t1","text":"mine","tags":["claim"],"files":["a.rs"],"at":1,"machine":""},
          {"id":"p2","from":"critic","thread":"l1~t9","text":"theirs","tags":["claim"],"files":["b.rs"],"at":2,"machine":"studio-mac.local"},
          {"id":"m1","from":"you","thread":"","text":"later","at":3,"pending":true,"pendingSay":"Waiting for Bench"}],
 "claims":[{"post":"p1","thread":"t1","files":["a.rs"],"state":"held","line":"held by builder"},
           {"post":"p2","thread":"l1~t9","files":["b.rs"],"state":"held","say":"out of reach","line":"held by critic@studio-mac.local · out of reach"}]}
"""#
let xb = try! JSONDecoder().decode(DSwarmBoard.self, from: Data(xjson.utf8))
check(xb.room.sync?.state == "offline" && xb.room.sync?.tone == "warn" && xb.room.sync?.say.contains("is offline") == true, "sync: the hub's state and lines", xb.room.sync as Any)
check(b.room.sync == nil && b.room.places.isEmpty, "a swarm of one machine has no sync and offers no place")
check(Swarm.badge(xb.members[0].machine) == nil && Swarm.badge(xb.members[1].machine) == "@studio-mac.local", "badge: only a member elsewhere")
check(xb.members[1].reachSay == "offline since 5m ago" && xb.members[1].about.hasSuffix("Last heard 6m ago."), "a member elsewhere: reach and what inspecting it says")
check(Swarm.badge(xb.posts[0].machine) == nil && Swarm.badge(xb.posts[1].machine) != nil && Swarm.off(xb.posts[1], xb.members) && !Swarm.off(xb.posts[0], xb.members), "posts carry their author's machine")
check(Swarm.claimLine(xb.posts[0], xb.claims)?.line == "held by builder" && Swarm.claimLine(xb.posts[0], xb.claims)?.off == false, "claim line: whose it is")
check(Swarm.claimLine(xb.posts[1], xb.claims)?.off == true && Swarm.claimLine(b.posts[1], b.claims) == nil, "claim line: a holder out of reach; none on one machine")
check(xb.posts[2].pending && Swarm.look(xb.posts[2]) == .held && Swarm.since(xb.posts) == "p2", "a post that waits for the home is dimmed and is not the cursor")
check(Swarm.merge(xb.posts, [DSwarmPost(id: "pl1.m1", from: "you", text: "later")]).map(\.id) == ["p1", "p2", "pl1.m1"], "a waiting post leaves when the home has it")
check(xb.room.places.map(Swarm.placeLabel) == ["This machine", "studio-mac.local · offline", "Desk"] && xb.room.places[1].ok == false, "places as the picker says them")
check(Swarm.placeLabel("l2", xb.room.places) == "Desk" && Swarm.placeLabel("gone", xb.room.places) == "This machine" && Swarm.placeLabel("", []) == "", "the chosen place")
check(Swarm.member(DSwarmMemberDraft(provider: "claude", machine: "l2")) == ["provider": "claude", "machine": "l2"] && Swarm.member(DSwarmMemberDraft(provider: "claude"))["machine"] == nil, "a member on a linked machine names it")
let xl = try! JSONDecoder().decode(DSwarmList.self, from: Data(#"{"swarms":[{"id":"r1","name":"x","project":"p","state":"active","members":3,"spans":"2 on Desk · offline"}],"machines":[{"label":"This machine","value":"","note":"","ok":true},{"label":"Desk","value":"l2","note":"","ok":true}]}"#.utf8))
check(xl.swarms[0].spans == "2 on Desk · offline" && xl.machines.count == 2 && rows[0].spans == "", "the list: a row's span line, and where a new member may run")

// the state line's controls, as the desktop's room page offers them
check(Swarm.actions("active") == ["pause", "stop"] && Swarm.actions("paused") == ["resume", "stop"] && Swarm.actions("done") == [] && Swarm.actions("stopped") == [], "actions")
check(Swarm.canEditMembers("active", count: 3) == (true, true) && Swarm.canEditMembers("paused", count: 128) == (false, true) && Swarm.canEditMembers("done", count: 3) == (false, false), "members can change while it lives")

// New swarm: providers with a model the hub can run, rows, what is sent
let models = try! JSONDecoder().decode(DModelsList.self, from: Data(#"{"models":{"codex":[],"claude":[{"value":"opus","label":"Opus 5.5","ok":true,"why":""}],"grok":[{"value":"g4","label":"g4","ok":false,"why":"no CLI"}],"antigravity":[{"value":"gemini","ok":true}]}}"#.utf8)).models
check(Swarm.providers(models) == ["antigravity", "claude"], "providers: only runnable ones, by name", Swarm.providers(models))
check(models["antigravity"]?[0].label == "gemini", "a model with no label shows its id")
var pendingMember = DSwarmMemberDraft(role: "check routing", machine: "desk")
let filledMember = Swarm.draft(models, keeping: pendingMember)
pendingMember.provider = "antigravity"
check(filledMember == pendingMember, "late models preserve the role, machine and row identity")
pendingMember.provider = "claude"
check(Swarm.draft(models, keeping: pendingMember) == pendingMember, "chosen provider survives a refresh")
check(Swarm.draft(models).provider == "antigravity" && Swarm.draft([:]).provider == "", "a new row takes the first provider")
let two = [DSwarmMemberDraft(provider: "claude", model: "opus", role: " critic "), DSwarmMemberDraft(provider: "antigravity")]
check(Swarm.canCreate(topic: "debounce", members: two), "a topic and two members")
check(!Swarm.canCreate(topic: "  ", members: two) && !Swarm.canCreate(topic: "x", members: [two[0]]) && !Swarm.canCreate(topic: "x", members: Array(repeating: two[0], count: 129)), "no topic, one or too many members")
check(Swarm.canCreate(topic: "x", members: Array(repeating: two[0], count: 128)), "128 members fit")
check(!Swarm.canCreate(topic: "x", members: [two[0], DSwarmMemberDraft()]), "every member needs a provider")
let p = Swarm.createParams(project: "p", topic: " debounce ", goal: "", seed: "It bounces.", members: two)
check(p["project"] as? String == "p" && p["topic"] as? String == "debounce" && p["goal"] == nil && p["seed"] as? String == "It bounces.", "create params", p)
check((p["members"] as? [[String: String]]) == [["provider": "claude", "model": "opus", "role": "critic"], ["provider": "antigravity"]], "members: empty model and role left out", p["members"] ?? "")

// a sidebar swarm row's `need` (native/host/src/present/swarm_need.rs `Need::json`), decoded forgivingly
struct NeedRow: Decodable { var need: DSwarmNeed?
    enum CodingKeys: String, CodingKey { case need }
    init(from d: Decoder) throws { need = DSwarmNeed.of(try d.container(keyedBy: CodingKeys.self), .need) } }
func needOf(_ j: String) -> DSwarmNeed? { (try? JSONDecoder().decode(NeedRow.self, from: Data(j.utf8)))?.need }
let budget = needOf(#"{"need":{"line":"Paused: budget used (tokens)","why":"budget","actions":[{"label":"Raise budget","act":"raise","room":"hub|r1","thread":""},{"label":"Resume","act":"resume","room":"hub|r1","thread":""}]}}"#)
check(budget == DSwarmNeed(line: "Paused: budget used (tokens)", why: "budget", actions: [DSwarmNeedAct(label: "Raise budget", act: "raise", room: "hub|r1"), DSwarmNeedAct(label: "Resume", act: "resume", room: "hub|r1")]), "need: budget", String(describing: budget))
check(needOf(#"{"need":null}"#) == nil && needOf("{}") == nil && needOf(#"{"need":"x"}"#) == nil && needOf(#"{"need":{"why":"idle"}}"#) == nil, "need: null, absent, not an object, no line")
let odd = needOf(#"{"need":{"line":"opus asks you something","actions":[{"label":"Answer","act":"open","thread":"t1"},42,{"label":7}],"extra":1}}"#)
check(odd?.why == "" && odd?.actions.map(\.act) == ["open", ""] && odd?.actions[0].room == "", "need: a bad action drops itself, missing fields empty", String(describing: odd))

// a press: board and open stay in the app; the others are swarm.act {room, action, thread (left out when empty)}
check(Swarm.press(DSwarmNeedAct(label: "Read board", act: "board", room: "hub|r1"), rowRoom: "hub|r1") == .board(room: "hub|r1"), "press: board")
check(Swarm.press(DSwarmNeedAct(label: "Answer", act: "open", thread: "hub|t1"), rowRoom: "r1") == .thread("hub|t1"), "press: open the member's thread")
check(Swarm.press(DSwarmNeedAct(label: "Answer", act: "open"), rowRoom: "r1") == nil, "press: open with no thread is none")
check(Swarm.press(DSwarmNeedAct(label: "Resume", act: "resume", room: "hub|r1"), rowRoom: "r9") == .request(["room": "hub|r1", "action": "resume"]), "press: resume, no thread")
check(Swarm.press(DSwarmNeedAct(label: "Resume", act: "resume"), rowRoom: "r9") == .request(["room": "r9", "action": "resume"]), "press: no room falls back to the row's")
for a in ["raise", "retry", "move", "signin"] {
    check(Swarm.press(DSwarmNeedAct(label: a, act: a, room: "r1", thread: "t2"), rowRoom: "") == .request(["room": "r1", "action": a, "thread": "t2"]), "press: \(a) with its member")
}
check(Swarm.press(DSwarmNeedAct(label: "Fly", act: "fly", room: "r1"), rowRoom: "r1") == nil, "press: an unknown act is none")
let mixed = DSwarmNeed(line: "x", why: "failed", actions: [DSwarmNeedAct(label: "Retry", act: "retry", room: "r1", thread: "t1"), DSwarmNeedAct(label: "Fly", act: "fly"), DSwarmNeedAct(label: "", act: "board")])
check(Swarm.buttons(mixed, rowRoom: "r1").map(\.act) == ["retry"], "buttons: only known acts with a label", Swarm.buttons(mixed, rowRoom: "r1").map(\.act))

// the reply's open: an account's sign-in, or a thread with the room's hub prefix back
check(Swarm.opened("account:acc-1", room: "hub|r1") == .account("acc-1"), "opened: account")
check(Swarm.opened("thread:t5", room: "hub|r1") == .thread("hub|t5") && Swarm.opened("thread:t5", room: "r1") == .thread("t5"), "opened: thread, prefixed as the room")
check(Swarm.opened("thread:h2|t5", room: "hub|r1") == .thread("h2|t5"), "opened: an already prefixed thread kept")
check(Swarm.opened("", room: "r1") == nil && Swarm.opened("account:", room: "r1") == nil && Swarm.opened("web:x", room: "r1") == nil, "opened: nothing")
let reply = try! JSONDecoder().decode(DSwarmActReply.self, from: Data(#"{"room":"r1","thread":"t2","open":"account:a9"}"#.utf8))
let bare = try! JSONDecoder().decode(DSwarmActReply.self, from: Data(#"{"room":"r1","state":"active","budget":{"posts":4}}"#.utf8))
check(reply.open == "account:a9" && bare.open == "", "reply: open, or none")

// a room link (link.resolve) to a swarm opens its board: as the hub says, or as the list here knows it; a plain room does not
check(Swarm.opensBoard(swarm: true, room: "r7", known: []), "link: the hub says swarm")
check(Swarm.opensBoard(swarm: false, room: "r1", known: rows), "link: a swarm the list knows")
check(!Swarm.opensBoard(swarm: false, room: "r8", known: rows), "link: a plain room opens its page")

// right-aligned user bubbles for person posts in swarms and plain rooms (never guards, members, or synthesis)
check(Swarm.isUserBubble(DSwarmPost(id: "u1", from: "you", text: "hi")), "user bubble: person post")
check(Swarm.isUserBubble(DSwarmPost(id: "u2", from: "", text: "hi")), "user bubble: empty from")
check(!Swarm.isUserBubble(b.posts[0]), "user bubble: member post stays left")
check(!Swarm.isUserBubble(b.posts[2]), "user bubble: guard post stays hub notice")
check(!Swarm.isUserBubble(b.posts[4]), "user bubble: synthesis stays synthesis card")
check(Swarm.isRoomPostMine("you") && Swarm.isRoomPostMine("") && !Swarm.isRoomPostMine("Mochi"), "room post mine")

// large model lists: unfiltered preserves all options, query filters multi-word case-insensitively
let manyModels = (0..<120).map { i in
    DModelRow(value: "openrouter/model-\(i)", label: i == 88 ? "Reasoning Flagship · openrouter/model-88" : "openrouter/model-\(i)", ok: true, why: "")
}
check(Swarm.filterModels(manyModels, query: "").count == 120, "filterModels keeps all 120 models without truncation")
check(Swarm.filterModels(manyModels, query: "reasoning flagship").map(\.value) == ["openrouter/model-88"], "filterModels matches multi-word label")
check(Swarm.filterModels(manyModels, query: "model-119").map(\.value) == ["openrouter/model-119"], "filterModels finds tail models past 16")
check(Swarm.filterModels(manyModels, query: "does-not-exist").isEmpty, "filterModels returns empty on miss")
check(Swarm.matchesModelQuery("opus 5.6", fields: ["opus", "Opus 5.6 · claude-opus-5-6", ""]), "matchesModelQuery matches versioned Claude label")
check(Swarm.matchesModelQuery("opus 5.6", fields: ["", "default", "Default (recommended) · claude-opus-5-6"]), "matchesModelQuery matches hyphenated version with dot query")
check(Swarm.matchesModelQuery("opus 5-6", fields: ["opus", "Opus 5.6", ""]), "matchesModelQuery matches dotted version with hyphen query")
check(!Swarm.matchesModelQuery("opus 5.6", fields: ["opus", "Opus 5.5 · claude-opus-5-5", ""]), "matchesModelQuery rejects mismatched version")
check(!Swarm.matchesModelQuery("haiku 5.2", fields: ["haiku", "Haiku 4.5 · claude-haiku-4-5-20251001", ""]), "matchesModelQuery rejects date-boundary false positive 5.2 vs 4-5-20251001")
check(!Swarm.matchesModelQuery("haiku 5-2", fields: ["haiku", "Haiku 4.5 · claude-haiku-4-5-20251001", ""]), "matchesModelQuery rejects hyphenated 5-2 vs 4-5-20251001")
check(!Swarm.matchesModelQuery("opus 5.6", fields: ["opus", "Opus 15.6 · claude-opus-15-6", ""]), "matchesModelQuery enforces left digit boundary")
check(!Swarm.matchesModelQuery("opus 5.6", fields: ["opus", "Opus 5.60 · claude-opus-5-60", ""]), "matchesModelQuery enforces right digit boundary")
check(!Swarm.matchesModelQuery("gpt 8.07", fields: ["gpt-5-2025-08-07", "GPT-5", ""]), "matchesModelQuery does not turn ISO date into version")

let waitingMember = DSwarmMemberDraft(role: "review", machine: "far")
let afterRetry = Swarm.drafts(["p": [DModelRow(value: "model")]], keeping: [waitingMember])
check(afterRetry.count == Swarm.minMembers && afterRetry.allSatisfy { $0.provider == "p" }, "retry fills blank providers")
check(afterRetry[0].id == waitingMember.id && afterRetry[0].role == "review" && afterRetry[0].machine == "far", "retry keeps typed roles and machines")
check(Swarm.providers(["p": [DModelRow(value: "off", ok: false)]]).isEmpty, "disabled models cannot start a swarm")

// redesigned swarm chrome & layout decisions (keyboard-up chat space budget, member counts, sync inline, tag tones)
let roster = [
    DSwarmMember(member: "t1", thread: "t1", name: "opus-1", state: "working"),
    DSwarmMember(member: "t2", thread: "t2", name: "astra-1", state: "idle"),
    DSwarmMember(member: "t3", thread: "t3", name: "neon-1", state: "working"),
    DSwarmMember(member: "t4", thread: "t4", name: "old", state: "removed"),
]
check(Swarm.activeMemberCount(roster) == 3, "activeMemberCount skips removed", Swarm.activeMemberCount(roster))
check(Swarm.workingMemberCount(roster) == 2, "workingMemberCount counts working", Swarm.workingMemberCount(roster))
check(Swarm.showMemberStrip(keyboardUp: false, memberCount: 3), "member strip shows when keyboard down")
check(!Swarm.showMemberStrip(keyboardUp: true, memberCount: 3), "member strip collapses when keyboard up")
check(!Swarm.showMemberStrip(keyboardUp: false, memberCount: 0), "member strip hides when empty")
let liveSync = DSwarmSync(state: "live", title: "Runs here", say: "", tone: "ok")
let offlineSync = DSwarmSync(state: "offline", title: "Runs here", say: "Desk offline", tone: "warn")
check(Swarm.showSyncInline(liveSync, keyboardUp: false), "live sync visible when keyboard down")
check(!Swarm.showSyncInline(liveSync, keyboardUp: true), "live sync collapses when keyboard up")
check(Swarm.showSyncInline(offlineSync, keyboardUp: true), "offline sync stays visible when keyboard up")
check(!Swarm.showSyncInline(nil, keyboardUp: false), "nil sync hidden")
check(Swarm.composerLineLimit(keyboardUp: true) == 1...4 && Swarm.composerLineLimit(keyboardUp: false) == 1...6, "composer line limit tightens when keyboard up")
check(Swarm.tagTone("claim") == .claim && Swarm.tagTone("done") == .done && Swarm.tagTone("critique") == .critique && Swarm.tagTone("idea") == .idea && Swarm.tagTone("question") == .question && Swarm.tagTone("other") == .plain, "tagTone maps known tags")
check(Swarm.needsAttention(state: "paused", sync: nil) && Swarm.needsAttention(state: "active", sync: offlineSync) && !Swarm.needsAttention(state: "active", sync: liveSync), "needsAttention")

// never show raw ids ("thread:sw1") or generic "peer" when role/title/model exists
var peerMember = DSwarmMember(member: "thread:sw1", thread: "sw1", name: "peer", state: "working")
peerMember.role = "Reviewer"
var rawMember = DSwarmMember(member: "thread:sw2", thread: "sw2", name: "thread:sw2", state: "idle")
rawMember.model = "Opus 5.6"
let namelessMember = DSwarmMember(member: "thread:sw3", thread: "sw3", name: "thread:sw3", state: "idle")
check(Swarm.memberDisplayName(peerMember) == "Reviewer", "memberDisplayName prefers role over generic peer", Swarm.memberDisplayName(peerMember))
check(Swarm.memberDisplayName(rawMember) == "Opus 5.6", "memberDisplayName avoids raw thread id", Swarm.memberDisplayName(rawMember))
check(Swarm.memberDisplayName(namelessMember) == "Member", "memberDisplayName falls back to Member, never raw id", Swarm.memberDisplayName(namelessMember))
var swPost = DSwarmPost(id: "sp1", from: "thread:sw1", text: "hi")
swPost.thread = "sw1"
check(Swarm.authorDisplayName(swPost, members: [peerMember]) == "Reviewer", "authorDisplayName resolves thread:sw1 via roster", Swarm.authorDisplayName(swPost, members: [peerMember]))
let orphanRaw = DSwarmPost(id: "sp2", from: "thread:sw9", text: "hi")
check(Swarm.authorDisplayName(orphanRaw, members: []) == "Member", "authorDisplayName never leaks raw thread id", Swarm.authorDisplayName(orphanRaw, members: []))
var bareIdPost = DSwarmPost(id: "sp4", from: "t1798846266-1", text: "hi")
bareIdPost.thread = "t1798846266-1"
check(Swarm.authorDisplayName(bareIdPost, members: []) == "Member", "authorDisplayName never leaks bare thread id", Swarm.authorDisplayName(bareIdPost, members: []))
let bareIdMember = DSwarmMember(member: "m1", thread: "t1798846266-2", name: "t1798846266-2", state: "idle")
check(Swarm.memberDisplayName(bareIdMember) == "Member", "memberDisplayName never leaks bare thread id", Swarm.memberDisplayName(bareIdMember))
let unreachableRoster = [
    DSwarmMember(member: "m1", thread: "t1", name: "a", state: "offline", machine: "Desk", reachSay: "offline since 5m ago"),
    DSwarmMember(member: "m2", thread: "t2", name: "b", state: "removed", machine: "Desk", reachSay: "offline"),
    DSwarmMember(member: "m3", thread: "t3", name: "c", state: "working")
]
check(Swarm.unreachableMemberCount(unreachableRoster) == 1, "unreachableMemberCount counts only active unreachable members", Swarm.unreachableMemberCount(unreachableRoster))
check(Swarm.authorDisplayName(DSwarmPost(id: "sp3", from: "you", text: "hi"), members: []) == "", "authorDisplayName empty for person")
var coloredMember = DSwarmMember(member: "bot:m1", thread: "", name: "Mochi", state: "bot")
coloredMember.color = "#f97316"
let botPost = DSwarmPost(id: "sp5", from: "Mochi", text: "hi")
check(Swarm.authorColor(botPost, members: [coloredMember]) == "#f97316", "authorColor resolves bot member by name when post.color is empty", Swarm.authorColor(botPost, members: [coloredMember]))
check(Swarm.foldStatusIntoTitle(barAtSide: true, typing: true, accessibility: false), "foldStatusIntoTitle true on folded Duo typing")
check(!Swarm.foldStatusIntoTitle(barAtSide: true, typing: false, accessibility: false), "foldStatusIntoTitle false when keyboard down")
check(!Swarm.foldStatusIntoTitle(barAtSide: true, typing: true, accessibility: true), "foldStatusIntoTitle false at accessibility sizes")
check(!Swarm.foldStatusIntoTitle(barAtSide: false, typing: true, accessibility: false), "foldStatusIntoTitle false on regular nav bar")

print("swarm-model: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
