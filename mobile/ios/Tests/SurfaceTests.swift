// The surfaces' shared logic: the hub's picture, where a spoken word goes, what is read aloud, widget blueprints, and the wire's replies.
// Compiled with Shared/Glance.swift, WidgetBlueprint.swift, HubWire.swift and the catalog, outside the app: scripts/mobile/ios-unit-tests.sh.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
func json<T: Decodable>(_ s: String, _: T.Type = T.self) -> T { try! JSONDecoder().decode(T.self, from: Data(s.utf8)) }
Tr.lang = "en"

let stopNote = SurfaceNote(hub: "A", widget: "stop", text: "again", bad: true, at: .now, stop: "t1")
check(stopNote.matches("stop", hub: "A") && stopNote.stop == "t1", "a widget named stop can confirm")
check(!stopNote.matches("stop", hub: "B") && !stopNote.matches("other", hub: "A"), "confirmation belongs to one widget on one hub")

// MARK: the hub's picture
let g: Glance = json(#"""
{"at":1000,"running":2,"pending":2,"streamer":false,"bub":{"bot":"b1","thread":"tb","name":"Bub"},"later":{"new":1},
 "threads":[{"thread":"t1","title":"Power board","projectId":"p1","project":"Watch","bot":"","state":"needs","doing":"","startedAt":900,"at":990,"asks":1},
            {"thread":"t2","title":"Bootloader","projectId":"p2","project":"Firmware","bot":"ada","state":"running","doing":"Bash","startedAt":800,"at":995.0,"asks":0}],
 "asks":[{"id":"a2","thread":"t1","title":"Power board","kind":"approval","tool":"Bash","text":"Bash: rm -rf build","risk":"high","quick":null,"at":980},
         {"id":"a1","thread":"t9","title":"BOM","kind":"approval","tool":"Bash","text":"Bash: cargo test","risk":"low","quick":"Bash: cargo test","at":970}],
 "recent":[{"thread":"t3","title":"Old","projectId":"p1","at":500}],"projects":[{"id":"p1","title":"Watch","running":1,"asks":1}]}
"""#)
check(g.running == 2 && g.threads.count == 2 && g.threads[1].at == 995, "decodes, unknown keys and a fractional time included", g)
check(g.threads[0].owner == "Watch" && g.threads[1].owner == "ada", "a bot's name before its project's")
check(!g.asks[0].oneTap && g.asks[1].oneTap, "only a low-risk request with its whole text is one tap")
let bare: Glance = json(#"{"asks":[{"id":"x","thread":"t","quick":"Bash: x"}]}"#)
check(bare.asks[0].risk == "high" && !bare.asks[0].oneTap, "a request whose risk is not said is risky", bare.asks[0].risk)
check(bare.threads.isEmpty && bare.pending == 0, "missing lists are empty")

let mirrored = Overview(hubs: ["A", "B"].map { HubGlance(key: $0, name: $0, glance: g, live: true) })
let mirroredRows = mirrored.threads.filter { $0.row.thread == "t1" }
check(mirroredRows.map(\.destination) == ["A", "B"].map { SurfaceRoute.thread($0, "t1") }, "same thread id routes to its own hub")
check(Set(mirrored.asks.filter { $0.ask.id == "a2" }.map(\.hub)) == ["A", "B"], "both request owners survive")

let away = HubGlance(key: "h2", name: "Laptop", glance: g, live: false)
let o = Overview(hubs: [HubGlance(key: "h1", name: "Studio", glance: g, live: true), away])
check(o.asks.map(\.ask.id) == ["a1", "a2"], "oldest request first, none from a hub that did not answer", o.asks.map(\.id))
check(o.pendingCount == 2 && o.runningCount == 2 && !o.offline, "counts are of the hubs that answered")
check(o.working.map(\.row.thread) == ["t2", "t2"], "a thread that waits is not listed as working")
check(Overview(hubs: [away]).offline && Overview(hubs: [away]).asks.isEmpty, "every hub away is offline, with nothing to approve")

// MARK: where a word goes
check(TalkTarget("project:p2") == .project("p2") && TalkTarget("junk") == .bub && TalkTarget(TalkTarget.project("a:b").raw) == .project("a:b"), "a kept choice reads back")
check(TalkTarget.bub.resolve(o)! == ("h1", "tb", "Bub"), "Bub")
check(TalkTarget.last.resolve(o)!.thread == "t2", "the thread last active")
check(TalkTarget.project("p1").resolve(o)!.thread == "t1", "a project's newest thread")
check(TalkTarget.project("gone").resolve(o)!.thread == "tb", "a project that is gone falls back to Bub")
check(TalkTarget.bub.resolve(o, preferred: "h2")!.hub == "h2", "the hub on show first")
check(TalkTarget.bub.resolve(Overview(hubs: [])) == nil, "nobody to talk to")

// MARK: what is read aloud
let said = Briefing.status(o)
check(said.contains("2 requests are waiting") && said.contains("BOM") && said.contains("One computer did not answer"), "briefing", said)
check(Briefing.status(Overview(hubs: [])) == Tr.k("surface.unpaired") && Briefing.status(Overview(hubs: [away])) == Tr.k("surface.offline"), "unpaired and offline are said")
check(Briefing.ask(g.asks[0], streamer: false).hasSuffix(Tr.k("surface.ask.risky")) && !Briefing.ask(g.asks[1], streamer: false).contains(Tr.k("surface.ask.risky")), "a risky request says so")
check(Briefing.ask(g.asks[0], streamer: true) == Tr.k("surface.ask.hidden"), "Streamer Mode says nothing of it")
var hiddenG = g; hiddenG.streamer = true
check(!Briefing.status(Overview(hubs: [HubGlance(key: "h", name: "", glance: hiddenG, live: true)])).contains("BOM"), "Streamer Mode names nothing in the briefing")
check(Briefing.answer("The **gerbers** are at /home/me/x.", hidden: true) == Tr.k("surface.siri.hidden"), "with names hidden, by Streamer Mode or a Focus, a thread's answer is not read to the room")
check(Briefing.answer("The **gerbers** are ready", hidden: false).hasPrefix("The gerbers are ready"), "and is otherwise")
func approval(_ tool: String, _ risk: String = "low") -> Glance.Ask { Glance.Ask(id: "x", thread: "t", title: "Host", tool: tool, text: "src/a.rs", risk: risk, quick: risk == "low" ? tool + ": src/a.rs" : nil) }
check(["Bash", "Read", "Write", "Edit"].map { approval($0).drivable } == [true, true, false, false] && !approval("Bash", "high").drivable, "a change to a file is never allowed from the car")
check(approval("Write").oneTap && Briefing.ask(approval("Write"), streamer: false, driving: true).hasSuffix(Tr.k("surface.ask.risky")) && !Briefing.ask(approval("Write"), streamer: false).hasSuffix(Tr.k("surface.ask.risky")), "the car says to review it on the phone")
let gone = Overview(hubs: [HubGlance(key: "h", name: "", glance: g, live: false), HubGlance(key: "i", name: "", glance: g, live: true)])
check(gone.threads.allSatisfy { ($0.row.seen > 0) == ($0.hub == "h") } && gone.threads.contains { $0.row.seen == g.at }, "a hub that stopped answering has its clocks stopped at what it last said")
let md = Briefing.spoken("## Done\n- **Moved** `J1` two mm\n```\nkicad-cli pcb drc\n```\nSee [the report](https://x.y/z) at https://a.b/c")
check(md == "Done. Moved J1 two mm. There is code in the thread. See the report at a link.", "markdown is said as words", md)
let long = Briefing.spoken(String(repeating: "One sentence here. ", count: 80), max: 100)
check(long.count < 140 && long.hasSuffix(Tr.k("surface.say.more")), "a long answer is cut at a sentence", long)
check(Briefing.spoken("yes") == "yes", "one word stays one word", Briefing.spoken("yes"))

// MARK: widgets
let w: HubWidget = json(#"""
{"id":"ci","title":"CI","private":false,"updated":5,"blueprint":{"accent":"green","inline":"{{pass}}% pass",
 "body":{"type":"vstack","children":[{"type":"metric","label":"Pass {{name}}","value":"{{pass}}"},{"type":"hologram"},{"type":"text","text":"late","if":"{{late}}"},
  {"type":"sparkline","values":"{{week}}"},{"type":"checklist","key":"todo"},{"type":"text","text":"{{glance.running}} running"},{"type":"button","label":"Go","action":{"do":"prompt","text":"fix {{name}}"}}]},
 "small":{"type":"metric","label":"Pass","value":"{{pass}}"}},
 "data":{"pass":98,"name":"hub","late":false,"week":[1,2,"3",null],"todo":[{"text":"a","done":true}]}}
"""#)
let root = w.root(.medium, glance: g)!
check(root.children.map(\.type) == ["metric", "sparkline", "checklist", "text", "button"], "an unknown block and a false `if` are left out", root.children.map(\.type))
check(root.children[0].text("label") == "Pass hub" && root.children[0].text("value") == "98", "bindings fill", root.children[0].props)
check(root.children[1].series == [1, 2, 3], "a chart takes the finite numbers", root.children[1].series)
check(root.children[2].props["items"]?.list.count == 1, "a checklist reads its key")
check(root.children[3].text("text") == "2 running", "the live picture is bound too", root.children[3].text("text"))
check(root.children[4].props["action"]?["text"].text == "fix hub", "an action's words fill")
check(w.root(.small, glance: nil)?.type == "metric" && w.root(.large, glance: nil)?.type == "vstack" && w.root(.circular, glance: nil) == nil, "each size takes its own tree, else the body")
check(w.inline(glance: nil) == "98% pass" && w.headline! == ("98", "Pass"), "the Lock Screen line and circle")
let plain = WidgetNode.resolve(json(#"{"type":"list","items":"{{next}}"}"#), WidgetScope(data: json(#"{"next":["Calibrate",{"text":"Burn in"}]}"#)))
check(plain?.props["items"]?.list.map { $0["text"].text } == ["Calibrate", "Burn in"], "a list takes plain words as rows", plain?.props as Any)
var deep = "{\"type\":\"text\",\"text\":\"x\"}"; for _ in 0..<40 { deep = "{\"type\":\"vstack\",\"children\":[\(deep)]}" }
func depth(_ n: WidgetNode) -> Int { 1 + (n.children.map(depth).max() ?? 0) }
check(depth(WidgetNode.resolve(json(deep), WidgetScope(data: .null))!) <= WidgetNode.maxDepth + 1, "a tree too deep is cut, not followed")
let half = WidgetNode(id: "0", type: "progress", props: ["value": .number(30), "max": .number(60)], children: [])
check(half.fraction == 0.5 && WidgetNode(id: "0", type: "progress", props: ["value": .number(9), "max": .number(0)], children: []).fraction == 0, "progress, and no division by zero")
let priv: HubWidget = json(#"{"id":"ci","title":"•••","private":true}"#)
check(priv.isPrivate && priv.blueprint.isNull, "a hidden widget brings nothing with it")

// MARK: the wire
func reply(_ s: String) -> Result<Data?, Error> { Result { try HubWire.reply(Data(s.utf8)) } }
check((try? reply(#"{"t":"hello","id":1}"#).get()) == .some(nil), "another frame is not the reply")
check((try? reply(#"{"t":"reply","id":2,"ok":true}"#).get()) == .some(nil), "another request's reply is not ours")
if case .success(let d?) = reply(#"{"t":"reply","id":1,"ok":true,"result":{"a":1}}"#) { check(String(decoding: d, as: UTF8.self) == #"{"a":1}"#, "the result") } else { check(false, "the result") }
for bad in [#"{"t":"reply","id":1,"ok":false,"error":"no"}"#, #"{"t":"reply","id":1,"ok":false,"error":{"message":"no"}}"#] {
    if case .failure(let e) = reply(bad) { check((e as? HubWire.Refused)?.message == "no", "a refusal keeps the hub's words", e) } else { check(false, "a refusal is a failure, never a success") }
}

// MARK: the answer to a spoken message, in the shape the hub sends
let pageHalf = try! ThreadPage(Data(#"""
{"thread":{"id":"bub"},"entries":[{"id":"A","kind":"user","text":"One","at":1798048709000},{"id":"m1","kind":"assistant","text":"First","at":1},
 {"id":"B","kind":"user","text":"Two","at":2},{"id":"w","kind":"work","at":2.5},{"id":"m2","kind":"assistant","text":"Seco","live":true,"at":3}],"next":"1","tokChip":"ctx 0%"}
"""#.utf8))
check(pageHalf.answer(to: "B") == ("Seco", false), "words still being written are shown, not taken as the end", pageHalf.answer(to: "B"))
check(pageHalf.answer(to: "A") == ("Seco", false) && pageHalf.answer(to: "C") == ("", false), "a message the hub does not have yet has no answer")
let pageWhole = try! ThreadPage(Data(#"{"entries":[{"id":"B","kind":"user","text":"Two"},{"id":"m2","kind":"assistant","text":"Second"}]}"#.utf8))
check(pageWhole.answer(to: "B") == ("Second", true), "a finished answer is found by the id the phone sent", pageWhole.answer(to: "B"))

// MARK: a look at a turn being read aloud
let look = try! ThreadPage(Data(#"{"entries":[{"id":"m0","kind":"assistant","text":"Before"},{"id":"B","kind":"user","text":"Two"},{"id":"m2","kind":"assistant","text":"Second"}],"next":null,"paras":[{"id":"r1","text":"Third."}],"turn":"running"}"#.utf8))
check(look.since("B").compactMap(\.id) == ["m2"] && look.since("gone").count == 3, "what came behind the message, or the whole page when it is on an older one")
check(look.paras?.map(\.text) == ["Third."] && look.turn == "running" && pageWhole.paras == nil && pageWhole.turn == nil, "paragraphs and the turn, nil from an older hub")

// MARK: a Focus
let gate = { (f: FocusRule, words: String) in f.predicate.evaluate(with: words) }
let news = FocusRule.criteria(needs: false, project: "p2", hidden: false), wants = FocusRule.criteria(needs: true, project: "p2", hidden: false)
check(news == "news project=p2 named", "the words the hub sends too (push/apns.rs criteria)", news)
check(gate(FocusRule(), news) && gate(FocusRule(voice: true), news), "a Focus that filters nothing lets all through")
check(!gate(FocusRule(urgent: true), news) && gate(FocusRule(urgent: true), wants), "urgent only: news is quiet, a request is not")
check(gate(FocusRule(projects: ["h1|p2"]), news) && !gate(FocusRule(projects: ["h1|p1"]), news) && !gate(FocusRule(projects: ["h1|p"]), news), "only the chosen project's news, by its whole id")
check(gate(FocusRule(urgent: true, projects: ["h1|p1"]), wants) && gate(FocusRule(projects: ["h1|p1"]), wants), "a request of any project always passes")
check(!gate(FocusRule(hide: true), wants) && gate(FocusRule(hide: true), "needs project=p2 hidden"), "while names are hidden, a push that still has them stays quiet")
let calm = o.through(FocusRule(urgent: true))
check(calm.asks.map(\.ask.id) == ["a1", "a2"] && calm.pendingCount == 2, "no request is filtered away")
check(calm.working.isEmpty && calm.recent.isEmpty && calm.filtered == 4 && calm.runningCount == 1, "urgent only: what just runs is not shown, and is counted", (calm.filtered, calm.runningCount))
let one = Overview(hubs: [o.hubs[0]]).through(FocusRule(projects: ["h1|p2"]))
check(one.working.map(\.row.thread) == ["t2"] && one.recent.isEmpty && one.projects.map(\.project.id) == ["p1"], "one project: its threads, and a project that needs the person", one.projects.map(\.project.id))
check(o.through(FocusRule(hide: true, voice: true)) == o, "hiding and voice take nothing away here: the hub redacts")
SurfaceVault.save(focus: FocusRule(hide: true, projects: ["h1|p1"])); check(SurfaceVault.focus.hide && SurfaceVault.focus.on, "kept")
SurfaceVault.save(focus: FocusRule()); check(!SurfaceVault.focus.on, "the end of the Focus puts everything back")
check(json(#"{"hide":true,"urgent":false,"voice":false,"projects":[]}"#, FocusRule.self).hide, "reads what it wrote")

// MARK: the icon's menu
let home = Overview(hubs: [o.hubs[0]]), lastOne = HomeActions.last(home)
check(lastOne == LastProject(hub: "h1", id: "p2", title: "Firmware"), "the project last worked in", lastOne as Any)
let menu = HomeActions.dynamic(home, last: lastOne, hidden: false)
check(menu.map(\.kind) == ["needs", "resume"] && menu[0].subtitle == "2 requests waiting" && menu[1].subtitle == "Firmware", "a live count and the project", menu)
check(HomeActions.dynamic(o, last: lastOne, hidden: false)[0].subtitle.isEmpty, "one hub away: no count rather than a wrong one")
check(HomeActions.dynamic(home, last: lastOne, hidden: true).allSatisfy { $0.subtitle.isEmpty && !$0.info.values.contains("Firmware") }, "hidden: no name and no count")
check(HomeActions.route("talk") == .talk(hub: "", thread: "") && HomeActions.route("needs") == .needs && HomeActions.route("new") == .compose, "the fixed ones")
check(HomeActions.route("resume", menu[1].info) == .project(hub: "h1", id: "p2", title: "Firmware") && HomeActions.route("resume") == nil && HomeActions.route("x") == nil, "resume needs a project")

do {
    _ = try await SurfaceHubs.widgetThread("") { "" }
    check(false, "missing maker and Bub must refuse refresh")
} catch let refusal as HubWire.Refused {
    check(refusal.message == Tr.k("surface.talk.nobody"), "explain why refresh was not sent")
}

let directWidget = try await SurfaceHubs.widgetThread("maker") { fatalError("explicit widget thread fetched glance") }
let defaultWidget = try await SurfaceHubs.widgetThread("") { "bub" }
check(directWidget == "maker" && defaultWidget == "bub", "only untargeted widget actions need Bub")

let composing = ToastReply(writing: true)
check(!composing.allowsDismissal(explicit: false, current: "a", original: "a"), "six seconds cannot dismiss a reply")
check(composing.allowsDismissal(explicit: true, current: "a", original: "a"), "send or close dismisses the card")
check(!composing.allowsDismissal(explicit: true, current: "b", original: "a"), "late send cannot dismiss a newer alert")
check(ToastReply().allowsDismissal(explicit: false, current: "a", original: "a"), "ordinary cards still expire")

let optionA = ShareModelOption(provider: "A", value: "same", label: "A")
let optionB = ShareModelOption(provider: "B", value: "same", label: "B")
let chosenModel = ShareModelOption.selection(optionA.id, busy: false, current: [:])
check(optionA.id != optionB.id && chosenModel["provider"] == "A", "model identity includes provider")
check(ShareModelOption.selection(optionB.id, busy: true, current: chosenModel) == chosenModel, "upload keeps submitted model")
check(ShareModelOption.selection("", busy: false, current: chosenModel).isEmpty, "model editable after refusal")

// MARK: share
let switchedProject = ShareTarget(kind: .project, hub: "h1", hubName: "Studio", ref: "p2", title: "Second")
check(switchedProject.acceptsModels(from: "h1") && !switchedProject.acceptsModels(from: "h2"), "same hub can finish listing models across projects")
check(!ShareTarget(kind: .thread, hub: "h1", hubName: "Studio", ref: "t", title: "Chat").acceptsModels(from: "h1"), "existing threads need no picker")
let creatingWidget = WidgetRequest(words: "show work")
check(creatingWidget.remaining("show work") == "" && creatingWidget.remaining("show more") == "show more", "widget creation clears only submitted words")
let groups = ShareTarget.groups(o)
check(groups.count == 3 && groups[0].rows.map(\.ref) == ["tb"] && groups.flatMap(\.rows).allSatisfy { $0.hub == "h1" && $0.hubName == "Studio" }, "Bub, threads, projects; only of a hub that answers, each with its computer", groups.map(\.rows.count))
var hush = g; hush.streamer = true
let secret = ShareTarget.groups(Overview(hubs: [HubGlance(key: "h1", name: "Studio", glance: hush, live: true)]))
let names = secret.flatMap(\.rows).filter { $0.kind != .bub }.map(\.title)
check(Set(names).count == names.count && !names.contains { $0.contains("Power") || $0.contains("Watch") || $0.contains("Bootloader") }, "hidden names are still told apart", names)
check(HubFiles.url(URL(string: "ws://h:3787/ws?token=k&x=1")!, thread: "t 1", key: "ab", name: "a&b.pdf")?.absoluteString == "http://h:3787/attach?token=k&thread=t%201&key=ab&name=a%26b.pdf", "the upload's address")
check((try? HubFiles.path(Data(#"{"attached":"/a/b.pdf"}"#.utf8))) == "/a/b.pdf", "the file's path on the hub")
do { _ = try HubFiles.path(Data(#"{"uiError":"upload.cap","uiDetail":"512"}"#.utf8)); check(false, "over the limit is a failure") } catch { check((error as? HubWire.Refused)?.message.contains("512") == true, "over the limit says the limit", error) }
check(ShareJob.lost([ShareItem(kind: .text, text: "a"), nil, nil]) == 2 && ShareJob.lost([]) == 0 && Tr.surface_share_lost(n: 1).hasPrefix("1 item could not be read"), "what could not be read is counted and said")
var widgetEdit = WidgetEditDraft(text: "show both", busy: true)
check(!widgetEdit.finish("offline") && widgetEdit.text == "show both" && !widgetEdit.busy && widgetEdit.error == "offline", "widget edit stays open after refusal")
check(widgetEdit.finish(nil) && widgetEdit.error.isEmpty, "accepted retry dismisses widget edit")
let pdf = ShareItem(id: "f1", kind: .file, name: "a.pdf", bytes: 3 << 20), link = ShareItem(id: "l1", kind: .link, text: "https://x.y")
check(ShareJob.tooBig([pdf], maxMb: 2)?.id == "f1" && ShareJob.tooBig([pdf], maxMb: 3) == nil && ShareJob.tooBig([pdf], maxMb: 0) == nil, "too large is known before sending")

@MainActor final class FakeHub {
    var calls: [(String, [String: Any])] = [], uploads = 0, failSends = 0, failUploads = 0, failStarts = 0
    lazy var wire = ShareJob.Wire(call: { _, m, p in
        self.calls.append((m, p))
        if m == "message.send", self.failSends > 0 { self.failSends -= 1; throw URLError(.timedOut) }
        if m == "thread.create", self.failStarts > 0 { self.failStarts -= 1; throw URLError(.timedOut) }
        return Data(m == "thread.create" ? #"{"thread":{"id":"new1"}}"#.utf8 : "{}".utf8)
    }, upload: { _, thread, i, sent in
        self.uploads += 1
        if self.failUploads > 0 { self.failUploads -= 1; throw URLError(.networkConnectionLost) }
        sent(i.bytes); return "/att/\(thread)/\(i.name)"
    })
    func sent(_ m: String) -> [[String: Any]] { calls.filter { $0.0 == m }.map(\.1) }
}
let fake = FakeHub(), job = ShareJob(fake.wire)
let into = ShareTarget(kind: .project, hub: "h1", hubName: "Studio", ref: "p1", title: "Watch"), to2 = ShareTarget(kind: .thread, hub: "h1", hubName: "Studio", ref: "t2", title: "Bootloader")
fake.failUploads = 1; fake.failSends = 1
for (i, ok) in [false, false, true].enumerated() {
    do { let t = try await job.send(into, words: "Check this", items: [pdf, link], model: ["model": "opus"]); check(ok && t == "new1", "sent on try \(i + 1)") } catch { if i == 1 {
        check(job.differs(into, words: "Check this", model: ["model": "another"]) && job.differs(into, words: "Check this"), "changing or clearing the model starts another thread")
        check(!job.differs(into, words: "Check this", model: ["model": "opus"]) && job.differs(into, words: "Other", model: ["model": "opus"]), "a send with no answer: the same again is safe, other words are a second message") }; check(!ok, "try \(i + 1) fails", error) }
}
check(!job.differs(into, words: "Check this") && !job.differs(into, words: "Other"), "once it is there, nothing is in doubt")
check(fake.sent("thread.create").count == 1 && fake.sent("thread.create")[0]["model"] as? String == "opus", "one new thread for all tries")
check(Set(fake.sent("thread.create")[0].keys) == ["project", "clientId", "model"], "what the sheet does not ask about is the hub's default, as on the desktop", fake.sent("thread.create")[0])
check(fake.uploads == 2, "a file the hub has is not uploaded again", fake.uploads)
let sends = fake.sent("message.send")
check(sends.count == 2 && Set(sends.map { $0["clientId"] as! String }).count == 1, "a retry is the same message")
check(sends[1]["text"] as? String == "Check this\n\nhttps://x.y\n\n[attachment: /att/new1/a.pdf]" && sends[1]["thread"] as? String == "new1", "the words, the link, then the file", sends[1])
_ = try await job.send(to2, words: "Check this", items: [link])
check(fake.sent("message.send").last!["clientId"] as! String != sends[0]["clientId"] as! String, "to another thread it is another message")
let fake2 = FakeHub(), job2 = ShareJob(fake2.wire); fake2.failStarts = 1
_ = try? await job2.send(into, words: "Check this", items: [link]); _ = try await job2.send(into, words: "Check that", items: [link])
let starts = fake2.sent("thread.create").map { $0["clientId"] as? String ?? "" }
check(starts.count == 2 && starts[0] == starts[1] && !starts[0].isEmpty, "a new thread whose answer was lost is asked for with the same id", starts)

print("surface: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
