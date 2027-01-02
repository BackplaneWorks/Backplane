// WireJSON against the frames that crashed TestFlight 202611071658 (SIGABRT: NSJSONSerialization raised inside DataClient.push on
// {"k":"work","subs":null}). Compiled with Backplane/WireJSON.swift and Backplane/DataModels.swift (and ThreadGroups.swift, which it needs) alone: scripts/mobile/ios-unit-tests.sh.
// Before the fix each of these lines aborted the process; now each answers nil or JSON.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any) { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
func frame(_ s: String) -> [String: Any] { (try! JSONSerialization.jsonObject(with: Data(s.utf8))) as! [String: Any] }
func text(_ d: Data?) -> String { d.map { String(decoding: $0, as: UTF8.self) } ?? "nil" }

let clipA = URL(fileURLWithPath: "/a.mov"), clipB = URL(fileURLWithPath: "/b.mov")
var removedClips: [URL] = []
do {
    _ = try await BoxDraft.uploadVideos([clipA, clipB]) { clip in
        if clip == clipB { throw CocoaError(.fileWriteOutOfSpace) }
        return clip
    } remove: { removedClips.append($0) }
    check(false, "expected second upload to fail", "")
} catch { check(removedClips.isEmpty, "failed batch keeps both movies", removedClips) }
let retriedClips = await BoxDraft.uploadVideos([clipA], upload: { $0 }, remove: { removedClips.append($0) })
check(retriedClips == [clipA] && removedClips == [clipA], "successful retry releases its movie", removedClips)

var offlineQueue = Outbox()
offlineQueue.push(thread: "a", text: "first", clientId: "one")
check(offlineQueue.rows("a", going: ["one"]).isEmpty && offlineQueue.takeUnsent("one", thread: "a", going: ["one"]) == nil, "a stale press cannot edit a replay in flight", "")
check(offlineQueue.takeUnsent("one", thread: "b", going: []) == nil, "cannot edit another thread", "")
check(offlineQueue.takeUnsent("one", thread: "a", going: [])?.text == "first", "editable again after disconnect", "")

// sendOlder owns A while the reconnect flush can still send B and C.
var reconnect = Outbox()
for id in ["A", "B", "C"] { reconnect.push(thread: id, text: "send " + id, clientId: id) }
let inFlightTexts: Set<String> = ["A"]
for id in ["B", "C"] {
    let next = reconnect.next(behind: [], going: inFlightTexts)
    check(next?.thread == id, "flush passes A to send " + id, next?.thread ?? "none")
    if let next { reconnect.sent(next.clientId) }
}
check(reconnect.next(behind: [], going: inFlightTexts) == nil, "no duplicate submission of A", "")
check(reconnect.next(behind: [])?.clientId == "A", "a later flush can retry A if sendOlder lost the line", "")
reconnect.sent("A")
check(reconnect.isEmpty, "sendOlder acknowledgement removes A", "")

// the crash itself: a thread's work ended, the hub pushed subs: null
let ended = frame(#"{"t":"d","k":"work","thread":"t1","subs":null}"#)
check(WireJSON.decode(ended["subs"], as: DWork.self) == nil, "work ended: subs null is no work", "")
let working = frame(#"{"t":"d","k":"work","thread":"t1","subs":{"word":"work","live":1,"rows":[{"title":"Build","kind":"work","state":"running","doing":"cargo"}]}}"#)
check(WireJSON.decode(working["subs"], as: DWork.self)?.rows.first?.title == "Build", "work running decodes", "")
check(WireJSON.decode(frame(#"{"locks":null}"#)["locks"], as: [DLock].self) == nil, "locks null", "")
check(WireJSON.decode(nil, as: DWork.self) == nil, "key missing", "")

// every top-level kind JSONSerialization raises on
check(text(WireJSON.data(NSNull())) == "null", "null fragment", text(WireJSON.data(NSNull())))
check(text(WireJSON.data("a\"b")) == #""a\"b""#, "string fragment", text(WireJSON.data("a\"b")))
check(text(WireJSON.data(3)) == "3", "number fragment", text(WireJSON.data(3)))
check(text(WireJSON.data(true)) == "true", "bool fragment", text(WireJSON.data(true)))
check(WireJSON.data(Double.nan) == nil, "NaN", "")
check(WireJSON.data(["x": Double.infinity]) == nil, "nested infinity", "")
check(WireJSON.data(["when": Date()]) == nil, "nested non-JSON", "")
check(WireJSON.data(Date()) == nil, "top-level non-JSON", "")
check(WireJSON.decode("text", as: DWork.self) == nil, "string where an object belongs", "")
check(WireJSON.decode(7, as: [DLock].self) == nil, "number where an array belongs", "")

// what was fine stays the same: a call's request and an object result
check(text(WireJSON.data(["id": 1, "m": "thread.work", "p": ["thread": "t1"]] as [String: Any])).contains(#""m":"thread.work""#), "request", "")
check(WireJSON.data(frame(#"{"a":[1,null,"x"]}"#)) != nil, "nested null in an object", "")

// the one-time telemetry notice (feature telemetryNotice): its words as the hub sends them, null or empty is none, the act carries {token, action}
let tn = DTelemetryNotice.of(frame(#"{"token":"t1","text":"Backplane sends anonymous usage counts.","off":"Turn off","settings":"Settings"}"#))
check(tn == DTelemetryNotice(token: "t1", text: "Backplane sends anonymous usage counts.", off: "Turn off", settings: "Settings"), "telemetry notice", String(describing: tn))
check(DTelemetryNotice.of(frame(#"{"t":"telemetry.notice","notice":null}"#)["notice"]) == nil, "telemetry notice frame null", "")
check(DTelemetryNotice.of(frame(#"{"token":"","text":"x","off":"Turn off","settings":"Settings"}"#)) == nil, "telemetry notice no token", "")
check(DTelemetryNotice.of(frame(#"{"token":"t","text":"","off":"Turn off","settings":"Settings"}"#)) == nil, "telemetry notice no text", "")
check(WireJSON.decode(frame(#"{"notice":null}"#)["notice"], as: DTelemetryNotice.self) == nil, "telemetry.notice reply null", "")
check(WireJSON.decode(frame(#"{"notice":{"token":"t1","text":"x","off":"Turn off","settings":"Settings"}}"#)["notice"], as: DTelemetryNotice.self)?.valid?.settings == "Settings", "telemetry.notice reply decodes", "")
for a in ["shown", "close", "off"] {
    let p = DTelemetryNotice.act("t1", a)
    check(p.count == 2 && p["token"] as? String == "t1" && p["action"] as? String == a, "telemetry act \(a)", p)
}

// the review bar (feature reviewmode, #1305): the hub's words and the value its button sends; nothing to draw is no bar
let rb = try! JSONDecoder().decode(DReviewReply.self, from: Data(#"{"review":{"on":true,"text":"Read-only: this request looked like a review, so Backplane refuses changes to the design files.","button":"Allow edits","tip":"t","value":false}}"#.utf8)).review
check(rb == DReviewBar(on: true, text: "Read-only: this request looked like a review, so Backplane refuses changes to the design files.", button: "Allow edits", tip: "t", value: false) && rb!.drawn, "review bar on", String(describing: rb))
let ro = try! JSONDecoder().decode(DReviewReply.self, from: Data(#"{"review":{"on":false,"text":"Edits allowed","button":"Read-only again","value":true}}"#.utf8)).review
check(ro?.value == true && ro?.on == false, "review bar off: pressed again, back on", String(describing: ro))
check(try! JSONDecoder().decode(DReviewReply.self, from: Data(#"{"review":null}"#.utf8)).review == nil, "no review: no bar", "")
check(try! JSONDecoder().decode(DReviewReply.self, from: Data(#"{"review":{"on":true}}"#.utf8)).review?.drawn == false, "nothing to draw", "")

// Thread plan mode + Proposed plan ask head
let thPlan = try! JSONDecoder().decode(DThread.self, from: Data(#"{"id":"t1","project":"p","title":"T","state":"idle","updatedAt":1,"pinned":false,"pinOrder":0,"settled":false,"settledAt":0,"archived":false,"provider":"claude","model":"opus","effort":"high","runtime":"","chip":"","preview":"","waiting":0,"parent":"","history":false,"status":"","swarm":"","planMode":{"phase":"armed","interaction":"default","once":true,"scope":"once","label":"Plan (1 turn)","pending":false,"executing":false}}"#.utf8))
check(thPlan.planMode?.phase == "armed" && thPlan.planMode?.scope == "once", "DThread decodes planMode", "")
check(DPlanMode.nextCycle(for: thPlan.planMode!) == .always, "once -> always cycle", "")
let thOmitted = try! JSONDecoder().decode(DThread.self, from: Data(#"{"id":"t2","project":"p","title":"T","state":"idle","updatedAt":1,"pinned":false,"pinOrder":0,"settled":false,"settledAt":0,"archived":false,"provider":"claude","model":"opus","effort":"","runtime":"","chip":"","preview":"","waiting":0,"parent":"","history":false,"status":"","swarm":""}"#.utf8))
check(DPlanMode.effective(for: thOmitted)?.phase == "off", "Claude thread with omitted planMode defaults to off", "")
let askPlan = try! JSONDecoder().decode(DAsk.self, from: Data(#"{"id":"a1","state":"open","kind":"plan","head":"Proposed plan","question":"Do step 1","options":[],"revise":true}"#.utf8))
check(askPlan.head == "Proposed plan" && askPlan.revise && askPlan.kind == "plan", "DAsk decodes head & revise", "")

// Commerce lead_days + estimate_warnings across DOrder, DBuy, DProjectCard
let ord = try! JSONDecoder().decode(DOrder.self, from: Data(#"{"name":"Main","steps":[],"line":"Quoted","waiting":false,"total":"$27.20","customs":"","pay":"","label":"Buy now","lead_days":9,"estimate_warnings":"thin board"}"#.utf8))
check(ord.leadDays == 9 && ord.estimateWarnings == "thin board", "DOrder decodes lead_days & estimate_warnings", ord)
let ordPlain = try! JSONDecoder().decode(DOrder.self, from: Data(#"{"name":"Main","steps":[],"line":"Reply","waiting":false,"lead_days":-2}"#.utf8))
check(ordPlain.leadDays == 0 && ordPlain.estimateWarnings == "", "DOrder clamps negative/omitted fields", ordPlain)
let ordSpecs = try! JSONDecoder().decode(DOrder.self, from: Data(#"{"name":"Main","steps":[],"line":"Quoted","specs":[{"name":"Main board","rows":[{"label":"Surface finish","value":"Lead-free HASL"}]}]}"#.utf8))
check(ordSpecs.specs.count == 1 && ordSpecs.specs[0].rows[0].value == "Lead-free HASL" && ordPlain.specs.isEmpty, "DOrder decodes the boards' specs", ordSpecs)
let ordStale = try! JSONDecoder().decode(DOrder.self, from: Data(#"{"name":"Main","steps":[],"line":"This quote is for files before the latest changes.","pay":"https://example.com/q/q_1?t=x","label":"Buy now · $27.20","stale":true,"requote":true,"cancellable":true}"#.utf8))
check(ordStale.stale && ordStale.requote && ordStale.cancellable && !ordStale.dismissable && ordStale.cancelNeedsConfirm, "DOrder decodes stale, requote, cancellable", ordStale)
check(ordStale.actions == [.requote(primary: true), .pay(primary: false)], "DOrder puts Re-quote ahead of Buy when stale", ordStale.actions)
check(ordStale.requotePrompt == DOrder.requoteStaleText, "DOrder uses stale requote prompt by default", ordStale.requotePrompt)
let ordHubText = try! JSONDecoder().decode(DOrder.self, from: Data(#"{"name":"Main","requote":true,"requote_text":"Custom hub prompt"}"#.utf8))
check(ordHubText.requotePrompt == "Custom hub prompt", "DOrder prefers hub requote_text", ordHubText.requotePrompt)
let ordDismiss = try! JSONDecoder().decode(DOrder.self, from: Data(#"{"name":"Main","pay":"https://example.com/q/q_1?t=x","dismissable":true}"#.utf8))
check(ordDismiss.actions == [.pay(primary: true)] && ordDismiss.canCancelOrDismiss && !ordDismiss.cancelNeedsConfirm, "DOrder keeps Buy primary when fresh and allows non-confirmed dismiss", ordDismiss)
let buy = try! JSONDecoder().decode(DBuy.self, from: Data(#"{"label":"Buy it","tip":"t","thread":"t1","lead_days":5,"estimate_warnings":"fragile"}"#.utf8))
check(buy.leadDays == 5 && buy.estimateWarnings == "fragile", "DBuy decodes lead_days & estimate_warnings", buy)
let pcard = try! JSONDecoder().decode(DProjectCard.self, from: Data(#"{"goal":"Desk lamp","boards":["main"],"lead_days":7,"estimate_warnings":"warn1"}"#.utf8))
check(pcard.leadDays == 7 && pcard.estimateWarnings == "warn1", "DProjectCard decodes lead_days & estimate_warnings", pcard)

// a person's message with resolved words (data/1 `refs`, feature skillrefs): every kind by the word as written (docs/PHONE-DATA.md, Pills)
let said = WireJSON.decode(frame(#"{"e":{"id":"m1","kind":"user","text":"use $pdf, $made-up and &x","at":1,"refs":[{"word":"&x","kind":"model","id":"","label":"X"},{"word":"$pdf","kind":"skill","id":"","label":"pdf","name":"pk:pdf","note":"","state":"ok","desc":"Reads PDF files","path":"/home/user/.claude/skills/pdf/SKILL.md"},{"word":"$made-up","kind":"skill","id":"","label":"made-up","name":"made-up","note":"no such skill here","state":"missing","desc":"","path":""}]}}"#)["e"], as: DEntry.self)
check(said?.refs.count == 3 && said?.pills.keys.sorted() == ["$made-up", "$pdf", "&x"], "an entry's refs decode, by word", String(describing: said?.refs))
check(said?.pills["$pdf"]?.shown == "pk:pdf" && said?.pills["$pdf"]?.desc == "Reads PDF files" && said?.pills["$pdf"]?.missing == false && said?.pills["$pdf"]?.isSkill == true, "a skill ref's name, description and state", "")
check(said?.pills["$made-up"]?.missing == true, "a missing skill", "")
check(said?.pills["&x"]?.shown == "X" && said?.pills["&x"]?.opens == false && said?.pills["&x"]?.isSkill == false, "a model ref: its label, nothing to open", "")
check(WireJSON.decode(frame(#"{"e":{"id":"m2","kind":"user","text":"plain","at":1}}"#)["e"], as: DEntry.self)?.pills.isEmpty == true, "no refs: no pills", "")
check(WireJSON.decode(frame(#"{"e":{"id":"m3","kind":"user","text":"x","at":1,"refs":"no"}}"#)["e"], as: DEntry.self)?.refs.isEmpty == true, "refs that are no list: none", "")
// a code review sent from the Diff page is a note the hub marks as a card (data/1 `card`); a hub that sends none leaves it ""
check(WireJSON.decode(frame(#"{"e":{"id":"n1","kind":"note","label":"Code review · 1 comment on 1 file","text":"1. `a.rs:4`","at":1,"card":"review"}}"#)["e"], as: DEntry.self)?.card == "review", "a note's card", "")
check(WireJSON.decode(frame(#"{"e":{"id":"n2","kind":"note","label":"x","text":"y","at":1}}"#)["e"], as: DEntry.self)?.card == "" && WireJSON.decode(frame(#"{"e":{"id":"n3","kind":"note","text":"y","at":1,"card":7}}"#)["e"], as: DEntry.self)?.card == "", "no card, or one that is no word: none", "")
// the other kinds: `{word, kind, id, label, desc}`; a thread, a project, a bot and a room with an id open from their card, a model and a machine never
let carried = WireJSON.decode(frame(#"{"e":{"id":"c1","kind":"user","text":"Backplane restarted while you were working. Continue where you left off.","at":1}}"#)["e"], as: DEntry.self)
check(carried?.kind == "note" && carried?.tone == "info restart" && carried?.text == "Interrupted by a restart, picking up again", "an older hub's restart message is a note, not the person's", "\(String(describing: carried))")
let asked = WireJSON.decode(frame(#"{"e":{"id":"c2","kind":"user","text":"Backplane restarted, why?","at":1}}"#)["e"], as: DEntry.self)
check(asked?.kind == "user" && asked?.text == "Backplane restarted, why?", "the person's own words about a restart stay theirs", "")
let kinds = WireJSON.decode(frame(##"{"e":{"id":"m4","kind":"user","text":"ask @bub in #ops about >fix-the-lag of %rocket-lab on ~desk with &claude/opus, @bub","at":1,"refs":[{"word":"@bub","kind":"bot","id":"b1","label":"Bub","desc":"The uberbot"},{"word":"#ops","kind":"room","id":"r1","label":"ops","desc":""},{"word":">fix-the-lag","kind":"thread","id":"t9","label":"Fix the lag","desc":"rocket lab"},{"word":"%rocket-lab","kind":"project","id":"p1","label":"Rocket lab","desc":"/home/user/rocket"},{"word":"~desk","kind":"machine","id":"","label":"desk","desc":""},{"word":"&claude/opus","kind":"model","id":"","label":"Opus","desc":""}]}}"##)["e"], as: DEntry.self)
let byWord = kinds?.pills ?? [:]
check(byWord.count == 6 && kinds?.refs.map(\.kind) == ["bot", "room", "thread", "project", "machine", "model"], "every kind decodes, each word once", String(describing: kinds?.refs))
check(byWord[">fix-the-lag"]?.id == "t9" && byWord[">fix-the-lag"]?.shown == "Fix the lag" && byWord[">fix-the-lag"]?.desc == "rocket lab", "a thread ref's id, label and line", "")
check(["@bub", "#ops", ">fix-the-lag", "%rocket-lab"].allSatisfy { byWord[$0]?.opens == true } && ["~desk", "&claude/opus"].allSatisfy { byWord[$0]?.opens == false }, "which kinds open", "")
check(byWord.values.allSatisfy { !$0.missing && !$0.isSkill && $0.sigil == String($0.word.prefix(1)) }, "no other kind is missing or a skill", "")
check(DWordRef(word: ">gone", kind: "thread", label: "Gone").opens == false && DWordRef(word: "@x", kind: "bot").shown == "x", "a ref without an id does not open; without a label it is its word", "")
check(DWordRef(word: "$odd", kind: "thread", id: "t1", state: "missing").missing == false, "only a skill is ever missing", "")
check(["@", ">", "%", "#", "&", "~", "$", "!"].map(DWordRef.kind(sigil:)) == ["bot", "thread", "project", "room", "model", "machine", "skill", ""], "the kind a sigil names", "")
// Only a successful, empty page can clear the last post during a refresh.
check(WireJSON.decode(frame(#"{"posts":[]}"#), as: DPosts.self)?.posts.isEmpty == true, "an empty room is authoritative", "")
check(WireJSON.decode(frame(#"{"posts":[{"id":"p1","text":"hello"}]}"#), as: DPosts.self)?.posts.first?.id == "p1", "a room page", "")
for invalid in ["{}", #"{"posts":null}"#, #"{"posts":"invalid"}"#, #"{"posts":[null]}"#] {
    check(WireJSON.decode(frame(invalid), as: DPosts.self) == nil, "an invalid page cannot empty a room", invalid)
}

// the entry as the phone keeps it (its cache) carries the refs
let kept = said.flatMap { try? JSONEncoder().encode($0) }.flatMap { try? JSONDecoder().decode(DEntry.self, from: $0) }
check(kept?.refs == said?.refs && kept?.refs.isEmpty == false, "refs survive the cache", "")
check(WireJSON.decode(frame(#"{"refs":[{"word":"$pdf","kind":"skill","state":"file"},{"word":"","kind":"skill"}]}"#), as: DWordRefs.self)?.refs.map(\.word) == ["$pdf"], "mentions.resolve's reply", "")
check(WireJSON.decode(frame(#"{"refs":[{"word":">a","kind":"thread","id":"t1","label":"A","desc":""},{"word":"$pdf","kind":"skill","state":"ok"}]}"#), as: DWordRefs.self)?.refs.map(\.id) == ["t1", ""], "mentions.resolve's reply holds every kind", "")
// a row of the mention bar: the word a pick puts in the draft
let rows = WireJSON.decode(frame(#"{"items":[{"sigil":">","id":"t9","label":"Fix the lag","detail":"rocket lab","word":">fix-the-lag"},{"sigil":"@","id":"b1","label":"Bub","detail":"bot"},{"sigil":"%","id":"p1","label":"Rocket lab","detail":""}]}"#), as: DMentions.self)?.items ?? []
check(rows.map(\.written) == [">fix-the-lag", "@Bub", "%p1"], "the word a pick writes: the hub's, else as an older hub's rows were written", rows.map(\.written))

// A name can be a catalog word. Switching languages translates controls, never groups or machine names.
let machineChips = WireJSON.decode(frame(#"{"machines":[{"value":"","label":"All","hint":"Every machine"},{"value":"@here","label":"Tabs","hint":"This machine"},{"value":"All","label":"All","hint":"All"},{"value":"Tabs","label":"Tabs","away":true,"hint":"Tabs · away"},{"value":"Home","label":"Home"}]}"#)["machines"], as: [DChip].self)
for (lang, tabs, none) in [("en", "Tabs", "No group"), ("es", "Pestañas", "Sin grupo"), ("ja", "タブ", "グループなし")] {
    Tr.lang = lang
    check(Tr.t("Tabs") == tabs, "Tabs control in \(lang)", Tr.t("Tabs"))
    for name in ["Tabs", "No group", "New group…", "Quiet", "3 files changed", "Home · Cancel"] {
        for id in ["custom:lab", "owner:example.org/lab", "folder:/work/lab"] {
            check(SidebarText.section(name, id: "group:" + id) == name, "group heading in \(lang)", name)
            check(SidebarText.groupTarget(name, id: "group", value: "p\u{1f}" + id) == name, "group destination in \(lang)", name)
        }
    }
    check(SidebarText.section("Recent", id: "active") == Tr.t("Recent") && SidebarText.section("Quiet", id: "quiet") == Tr.k("sidebar.sections.quiet"), "standard sections in \(lang)", "")
    check(SidebarText.groupTarget("No group", id: "group", value: "p\u{1f}") == none, "ungroup in \(lang)", "")
    check(SidebarText.groupTarget("New group…", id: "new-group", value: "p") == Tr.k("sidebar.sections.new.group"), "create group in \(lang)", "")
    let unnamed = WireJSON.decode(frame(#"{"value":"@here","label":"This machine"}"#), as: DChip.self)
    check(unnamed?.displayLabel == Tr.k("machines.self"), "unnamed local chip in \(lang)", unnamed?.displayLabel ?? "")
    let labels = machineChips?.map(\.displayLabel)
    let hints = machineChips?.map(\.displayHint)
    check(labels == [Tr.t("All machines"), "Tabs", "All", "Tabs", "Home"], "machine labels in \(lang)", labels as Any)
    check(hints == [Tr.t("Every machine"), Tr.t("This machine"), "All", Tr.ios_machine_away(label: "Tabs"), "Home"], "machine hints in \(lang)", hints as Any)
    let remote = WireJSON.decode(frame(#"{"value":"L~p","label":"New thread on this machine"}"#), as: DNewOn.self)
    let away = WireJSON.decode(frame(#"{"value":"L~p","label":"New thread on Tabs (away)","away":true}"#), as: DNewOn.self)
    check(remote?.displayLabel == Tr.ios_newon(machine: "this machine"), "remote name in \(lang)", remote?.displayLabel ?? "")
    var online = away
    online?.away = false
    check(online?.displayLabel == Tr.ios_newon(machine: "Tabs (away)"), "literal suffix in \(lang)", online?.displayLabel ?? "")
    check(away?.displayLabel == Tr.ios_newon_away(machine: "Tabs"), "legacy away choice in \(lang)", away?.displayLabel ?? "")
    check(SidebarText.machineLine("runs on Tabs") == Tr.ios_machine_runs(machine: "Tabs"), "runs in \(lang)", "")
    check(SidebarText.machineLine("New thread on Tabs") == Tr.ios_newon(machine: "Tabs"), "new thread in \(lang)", "")
    check(SidebarText.machineLine("Wait for Tabs") == Tr.teach_step_wait(target: "Tabs"), "wait in \(lang)", "")
    check(SidebarText.machineLine("runs on this machine", local: true) == Tr.ios_machine_runs(machine: Tr.k("tz.source.machine")), "unnamed machine in \(lang)", "")
}

// what the hub hands a client to say (docs/PHONE-DATA.md): typed values, the second-machine prompt, the Cloud VM's price
Tr.lang = "en"
let typed = WireJSON.decode(frame(#"{"a":[{"k":"plan","v":"Small"},{"k":"hourly","v":1.8,"as":"money","currency":"USD"},{"k":"monthly","v":1314,"as":"money","currency":"USD"},{"k":"cpu","v":2},{"k":"until","v":1796655840000,"as":"datetime"},{"k":"at","v":1796655840000,"as":"time"},{"k":"lost","as":"money","currency":"USD"}]}"#)["a"], as: [DPresenceArg].self) ?? []
let typedVars = DPresenceArg.vars(typed)
check(typedVars["plan"] == "Small" && typedVars["cpu"] == "2", "a name and a count as they are", typedVars)
check(typedVars["hourly"] == Tr.money(minor: 1.8, currency: "USD") && typedVars["hourly"]?.contains("0.018") == true || typedVars["hourly"]?.contains("0,018") == true, "a fraction of a cent survives the wire and is not rounded", typedVars["hourly"] ?? "nil")
check(typedVars["monthly"] == Tr.money(minor: 1314, currency: "USD"), "whole cents", typedVars["monthly"] ?? "nil")
check(typedVars["until"] == Tr.dateTime(ms: 1_796_655_840_000) && typedVars["until"] != typedVars["at"] && typedVars["at"]?.count == 5, "a day and time is not a clock time", [typedVars["until"], typedVars["at"]])
check(WireJSON.decode(frame(#"{"a":[{"k":"hourly","v":"1.8","as":"money","currency":"USD"}]}"#)["a"], as: [DPresenceArg].self).map(DPresenceArg.vars)?["hourly"] == typedVars["hourly"], "money sent as the number's text is that number", "")
check(typedVars["lost"] == nil && typed.count == 7, "money with no amount is left out (its {name} stays, the line is not drawn)", typedVars)
let ask = WireJSON.decode(frame(#"{"label_key":"prompt.second.machine","settings_hint_key":"prompt.second.machine.settings.hint","args":[{"k":"bot","v":"Bub"},{"k":"home","v":"hub-a"},{"k":"machine","v":"hub-b"}],"target_mid":"m-b","allowed_actions":[{"id":"allow_tools","label_key":"prompt.second.machine.allow"},{"id":"not_now","label_key":"prompt.second.machine.skip"}],"revision":"r1"}"#), as: DSecondPrompt.self)
check(ask?.card?.lines == ["Bub already lives on hub-a.", "Allow Bub to run builds and tools on hub-b?"], "the prompt's two sentences, each its own line", String(describing: ask?.card?.lines))
check(ask?.card?.buttons == [DSecondPrompt.Button(id: "allow_tools", label: "Allow", primary: true), DSecondPrompt.Button(id: "not_now", label: "Not now", primary: false)], "its buttons: Allow first and primary", String(describing: ask?.card?.buttons))
check(ask?.card?.hint == "You can change this later in Settings, Machines." && ask?.targetMid == "m-b", "its hint, and the machine it is about (never drawn)", String(describing: ask?.card?.hint))
Tr.lang = "ja"
check(ask?.card?.lines.count == 2 && ask?.card?.buttons.map(\.label) == ["許可", "今はしない"] && ask?.card?.lines.joined().contains("{") == false, "the prompt in Japanese", String(describing: ask?.card))
Tr.lang = "en"
check(WireJSON.decode(frame(#"{"label_key":"prompt.second.machine","args":[{"k":"bot","v":"Bub"},{"k":"home","v":"hub-a"}],"target_mid":"m-b","allowed_actions":[{"id":"allow_tools","label_key":"prompt.second.machine.allow"}]}"#), as: DSecondPrompt.self)?.card == nil, "a prompt with a value missing draws nothing", "")
check(WireJSON.decode(frame(#"{"label_key":"prompt.newer.kind","args":[],"target_mid":"m-b","allowed_actions":[{"id":"allow_tools","label_key":"prompt.second.machine.allow"}]}"#), as: DSecondPrompt.self)?.card == nil, "a prompt this build has no words for draws nothing", "")
let oddAsk = WireJSON.decode(frame(#"{"label_key":"prompt.second.machine","settings_hint_key":"prompt.hint.newer","args":[{"k":"bot","v":"Bub"},{"k":"home","v":"hub-a"},{"k":"machine","v":"hub-b"}],"target_mid":"m-b","allowed_actions":[{"id":"allow_tools","label_key":"prompt.newer.allow"},{"id":"not_now","label_key":"prompt.second.machine.skip"},{"id":"explode","label_key":"prompt.second.machine.allow"}]}"#), as: DSecondPrompt.self)
check(oddAsk?.card?.buttons.map(\.id) == ["not_now"] && oddAsk?.card?.hint == nil, "a button or hint with no words, and a press this build does not know, are not drawn", String(describing: oddAsk?.card))
check(WireJSON.decode(frame(#"{"mid":"m-b","decision":"allow","prompt":null}"#), as: DSecondPromptReply.self).map { $0.prompt == nil && $0.decision == "allow" } == true, "the press's answer: decided, and no next prompt", "")
let cost = WireJSON.decode(frame(#"{"plan_id":"small","label_key":"onboard.cloud.cost.summary","args":[{"k":"plan","v":"Small"},{"k":"hourly","v":1.8,"as":"money","currency":"USD"},{"k":"monthly","v":1314,"as":"money","currency":"USD"},{"k":"cpu","v":"2"},{"k":"memory","v":"4"}],"allowed_actions":[{"id":"confirm_create","label_key":"onboard.cloud.cost.confirm"}],"revision":"r"}"#), as: DCostCard.self)
check(cost?.lines?.price == "Small \u{b7} 2 CPU \u{b7} 4 GB \u{b7} \(Tr.money(minor: 1.8, currency: "USD")) an hour, about \(Tr.money(minor: 1314, currency: "USD")) a month", "the cost card's first line: specs and prices", cost?.lines?.price ?? "nil")
check(cost?.lines?.billing == "Billed by your hosting provider, not Backplane", "its second line: who bills", cost?.lines?.billing ?? "nil")
check(WireJSON.decode(frame(#"{"label_key":"onboard.cloud.cost.summary","args":[{"k":"plan","v":"Small"},{"k":"monthly","v":1314,"as":"money","currency":"USD"},{"k":"cpu","v":"2"},{"k":"memory","v":"4"}]}"#), as: DCostCard.self).map { $0.lines == nil } == true, "a cost card without its hourly price draws nothing", "")
check(WireJSON.decode(frame(#"{"label_key":"onboard.cloud.cost.newer","args":[]}"#), as: DCostCard.self).map { $0.lines == nil } == true, "a cost card this build has no words for draws nothing", "")

let timedChip = WireJSON.decode(frame(#"{"id":"t1","chip":"Gemini · 38%","chipResetAt":8140}"#), as: DThread.self)
check(timedChip?.chipResetAt == 8140, "thread chip reset in epoch seconds", "")
check(DThread.chipResetTime(at: 8140, now: 100) == "in 2h 14m", "chip hours and minutes", "")
check(DThread.chipResetTime(at: 100 + 51 * 3600, now: 100) == "in 2d 3h", "weekly chip days and hours", "")
check(DThread.chipResetTime(at: 101, now: 100) == "in 1m", "last minute rounds up", "")
check(DThread.chipResetTime(at: 100, now: 100) == nil, "no expired countdown", "")

let delivery = WireJSON.decode(frame(#"{"state":"home_asleep","label_key":"delivery.home.asleep","args":[{"k":"machine","v":"hub-b"},{"k":"bot","v":"hub-b"}]}"#), as: DDelivery.self)
let conflict = WireJSON.decode(frame(#"{"key":"Stencil","label_key":"memory.conflict.prompt","args":[{"k":"key","v":"Stencil"},{"k":"first","v":"hub-a"},{"k":"second","v":"hub-b"}],"versions":[{"rn":"1","value":"0.12 mm","at":1765000000},{"rn":"2","value":{"size":2}}],"allowed_actions":[{"id":"keep_version","rn":"1","label_key":"memory.conflict.keep","args":[{"k":"machine","v":"hub-a"}]},{"id":"keep_version","rn":"2","label_key":"memory.conflict.keep","args":[{"k":"machine","v":"hub-b"}]}]}"#), as: DMemoryConflict.self)
for (lang, waiting, keep) in [
    ("en", "Waiting for hub-b", "Keep the one from hub-a"),
    ("ja", "hub-b を待機中", "hub-a の内容を残す"),
    ("es", "Esperando a hub-b", "Conservar la de hub-a")
] {
    Tr.lang = lang
    check(conflict?.versions.first?.timeLabel == Tr.dateTime(ms: 1_765_000_000_000),
          "conflict version timestamp in \(lang)", "")
    check(conflict?.versions.last?.timeLabel == nil, "a conflict version without a timestamp", "")
    let line = delivery?.line(bot: "Bub")
    check(DThread.modelChip("claude / default / auto") == ["claude", Tr.k("ios.model.default"), Tr.k("model.level.auto")].joined(separator: " / "),
          "model chip settings in \(lang)", "")
    check(line?.hasPrefix(waiting) == true && line?.contains("Bub") == true, "delivery in \(lang)", line ?? "")
    check(conflict?.visible == true && conflict?.prompt?.contains("Stencil") == true && conflict?.choices.first?.label == keep,
          "memory conflict in \(lang)", conflict?.prompt ?? "")
}
Tr.lang = "en"
check(conflict?.versions.map(\.preview) == ["0.12 mm", #"{"size":2}"#], "version previews pair with keep choices", "")
let unfilled = WireJSON.decode(frame(#"{"state":"home_asleep","label_key":"delivery.home.asleep","args":[{"k":"machine","v":""}]}"#), as: DDelivery.self)
check(unfilled?.line() == nil, "unfilled delivery is hidden", "")
let timed = WireJSON.decode(frame(#"{"state":"seen","label_key":"delivery.seen","args":[{"k":"bot","v":"Bub"},{"k":"at","v":1796655840000,"as":"time"}]}"#), as: DDelivery.self)
check(timed?.line() == DPresenceArg.vars(timed?.args ?? [])["at"].map { "Seen by Bub at \($0)" }, "delivery uses the typed clock", "")
let brokenConflict = WireJSON.decode(frame(#"{"key":"Stencil","label_key":"memory.conflict.prompt","args":[],"versions":[],"allowed_actions":[]}"#), as: DMemoryConflict.self)
check(brokenConflict?.visible == false, "incomplete conflict is hidden", "")
check(WireJSON.decode(frame(#"{"uid":"u","conflicts":[]}"#), as: DMemoryConflicts.self)?.conflicts.isEmpty == true, "resolve reply clears card", "")

// Missing optional fields in sparse sidebar rows use the same defaults as null and the wrong type.
struct SparseRow: Decodable {
    let title: String, count: Int, open: Bool
    enum Keys: CodingKey { case title, count, open }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        title = c.str(.title); count = c.int(.count); open = c.bool(.open)
    }
}
for raw in ["{}", #"{"title":null,"count":null,"open":null}"#, #"{"title":[],"count":true,"open":"yes"}"#] {
    let row = WireJSON.decode(frame(raw), as: SparseRow.self)
    check(row?.title == "" && row?.count == 0 && row?.open == false, "sparse row defaults", raw)
}
let filled = WireJSON.decode(frame(#"{"title":"Board","count":4.5,"open":true}"#), as: SparseRow.self)
check(filled?.title == "Board" && filled?.count == 4 && filled?.open == true, "filled row and fractional count", "")

let launchedEntry = WireJSON.decode(frame(#"{"id":"say1","kind":"assistant","text":"On it","at":1700000000000,"launched":[{"threadId":"t1","title":"Fix rail","projectName":"Board","label":"%Board · Fix rail","url":"backplane://thread/t1"},{"threadId":"t1","title":"Dup"},{"threadId":"L1~t2","title":"Remote build","projectName":"Core","machine":"bench"},{"threadId":""}]}"#), as: DEntry.self)
check(launchedEntry?.launched.count == 2, "entry decodes and deduplicates launched threads", String(describing: launchedEntry?.launched))
check(launchedEntry?.launched.first?.displayLabel == "%Board · Fix rail", "launched pill keeps hub label", launchedEntry?.launched.first?.displayLabel ?? "")
check(launchedEntry?.launched.first?.openUrl == "backplane://thread/t1", "launched pill keeps hub url", launchedEntry?.launched.first?.openUrl ?? "")
check(launchedEntry?.launched.last?.displayLabel == "%Core · Remote build · ~bench", "launched pill formats fallback label with machine", launchedEntry?.launched.last?.displayLabel ?? "")
check(launchedEntry?.launched.last?.openUrl == "backplane://thread/L1~t2", "launched pill falls back to backplane thread url", launchedEntry?.launched.last?.openUrl ?? "")

// A new thread: what was not picked is not sent, and is then the hub's default, as on the desktop; the screen shows the level the hub says.
check(DNewThreadChoice().sent.isEmpty, "nothing picked, nothing sent", "\(DNewThreadChoice().sent)")
var picks = DNewThreadChoice(); picks.set("provider", "claude"); picks.set("runtime", "approval-required")
check(picks.sent as? [String: String] == ["provider": "claude", "model": "", "runtime": "approval-required"], "a pick is sent, the default model too", "\(picks.sent)")
let levels = WireJSON.decode(frame(#"{"chip":"claude / opus / auto","sections":[{"title":"Permissions","action":"runtime","choices":[{"label":"Approval required","value":"approval-required","on":false},{"label":"Full access","value":"full-access","on":true}]}]}"#), as: DPicker.self)
check(levels?.approval == "Full access", "the approval level the hub says", levels?.approval ?? "")
check(WireJSON.decode(frame(#"{"chip":"x","sections":[]}"#), as: DPicker.self)?.approval == "", "a hub that lists none", "")

// A bot's own threads (docs/BOT-THREADS.md): its rows, the few that show, and what its folded line counts. A hub without them sends no `work`.
let owner = WireJSON.decode(frame(#"{"id":"b1","name":"Bub","thread":"t1","work":{"rows":[{"id":"w1","title":"One"},{"id":"w2","title":"Two"},{"id":"w3","title":"Three"}],"few":2,"more":1,"key":"bot:b1","folded":true,"running":1,"needs":0,"failed":1}}"#), as: DBot.self)
check(owner?.work?.rows.map(\.title) == ["One", "Two", "Three"] && owner?.work?.folded == true, "a bot's own rows decode", "")
check(owner?.work?.shown(all: false).map(\.id) == ["w1", "w2"] && owner?.work?.shown(all: true).count == 3, "few rows show until more is pressed", "")
check(owner?.work?.running == 1 && owner?.work?.needs == 0 && owner?.work?.failed == 1, "what a folded bot says", "")
check(WireJSON.decode(frame(#"{"id":"b2","name":"Ada","thread":"t2"}"#), as: DBot.self).map { $0.work == nil } == true, "a bot with no threads of its own", "")

print("wire-json: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
