// The home's rules (Backplane/HomeModel.swift) against the hub's sections (native/host/src/present/sections.rs `build`, `badge`, `snooze_of`).
// Compiled with HomeModel.swift alone, outside the app: scripts/mobile/ios-unit-tests.sh.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }

// which tab draws a section: the hub's ids and kinds
check(Home.tab(section: "needs", kind: "threads") == .inbox && Home.tab(section: "running", kind: "threads") == .inbox && Home.tab(section: "snoozed", kind: "threads") == .inbox, "Needs you, Running and Snoozed are the Inbox")
for id in ["pinned", "active", "group:owner:github.com/acme", "all", "quiet"] { check(Home.tab(section: id, kind: "projects") == .bench, "a section of projects is the Bench", id) }
check(Home.tab(section: "bub", kind: "bub") == .crew, "Bub's row is the Crew's")
check(Home.tab(section: "later", kind: "threads") == .inbox, "a list of threads a newer hub adds is in the Inbox, never lost")
check(Home.tab(section: "x", kind: "chart") == nil, "an unknown kind is not drawn")
// Chats, recently finished and reminders/tasks belong in the Inbox and do not end All clear
check(Home.tab(section: "chats", kind: "threads") == .inbox && Home.chats == "chats", "Chats are in the Inbox")
check(Home.tab(section: "recent", kind: "threads") == .inbox, "Recently finished is in the Inbox")
check(Home.tab(section: "agenda", kind: "agenda") == .inbox, "Reminders & tasks is in the Inbox")
check(Home.tab(section: "custom-agenda", kind: "agenda") == .inbox, "any agenda section is in the Inbox")
check(Home.tab(section: "stale", kind: "note") == .inbox, "Idle stale note belongs in Focus")
check(Home.tab(section: "stale", kind: "note", tab: "focus") == .inbox, "explicit focus tab")
check(Home.tab(section: "chats", kind: "threads", tab: "projects") == .bench, "explicit projects tab overrides fallback")
check(Home.tab(section: "x", kind: "unknown", tab: "crew") == .crew, "explicit crew tab")
check(Home.showsInBench(section: "active", kind: "projects", tab: "projects", rowsEmpty: true, fold: true, count: 5), "folded Recent with projects stays visible in Projects")
check(Home.showsInBench(section: "active", kind: "projects", tab: "projects", rowsEmpty: false, fold: true, count: 5), "expanded Recent with rows stays visible in Projects")
check(!Home.showsInBench(section: "active", kind: "projects", tab: "projects", rowsEmpty: true, fold: false, count: 0), "truly empty Recent stays hidden")
check(!Home.showsInBench(section: "active", kind: "projects", tab: "projects", rowsEmpty: true, fold: true, count: 0), "folded Recent with count 0 stays hidden")
check(!Home.showsInBench(section: "needs", kind: "threads", tab: "focus", rowsEmpty: false, fold: true, count: 2), "Focus section is not in Projects")
check(HomeTab.parse("focus") == .inbox && HomeTab.parse("projects") == .bench && HomeTab.parse("crew") == .crew && HomeTab.parse("inbox") == .inbox && HomeTab.parse("bench") == .bench, "HomeTab parses focus/projects/crew and legacy names")
check(Home.allClear([]) && Home.allClear(["recent", "agenda", "chats", "snoozed", "stale"]) && !Home.allClear(["needs", "recent"]) && !Home.allClear(["running", "agenda"]), "All clear when nothing needs you and nothing is running")
let sideTabs = (try? JSONDecoder().decode([DSideTab].self, from: Data(#"[{"id":"crew","title":"Crew","count":1,"tone":"bad","open":false,"size":250},{"id":"focus","title":"Focus","count":4,"tone":"bad"},{"id":"projects","title":"Projects","count":41,"tone":""}]"#.utf8))) ?? []
check(sideTabs.count == 3 && sideTabs[0].title == "Crew" && sideTabs[0].open == false && sideTabs[0].size == 250 && sideTabs[1].open == true && sideTabs[1].size == 40 && sideTabs[2].count == 41, "DSideTab decodes hub tabs with open/size", sideTabs)

// the status pill: the hub's label and tone as they come
check(Home.pill(label: "Approve", tone: "bad", word: "needs", want: "approval") == HomePill(label: "Approve", tone: "bad", symbol: "exclamationmark"), "the hub's label and tone")
check(Home.pill(label: "", tone: "", word: "idle", want: "") == nil, "an idle thread says nothing")
// an older hub sends no label: sections.rs `badge`'s table
let table: [(String, String, String, String)] = [("needs", "approval", "Approve", "bad"), ("needs", "sign-in", "Sign in", "bad"), ("needs", "question", "Input", "bad"), ("failed", "failed", "Failed", "bad"),
    ("cut", "stopped", "Stopped", "bad"), ("interrupted", "stopped", "Stopped", "bad"), ("running", "", "Working", "run"), ("monitoring", "", "Background", "wait"), ("limit", "", "Limit", "wait"), ("done", "", "Done", "ok")]
for (word, want, label, tone) in table {
    let p = Home.pill(label: "", tone: "", word: word, want: want)
    check(p?.label == label && p?.tone == tone, "\(word)/\(want) reads \(label)", p as Any)
}
// a swarm's row in Needs you has no label; its `want` says why
check(Home.pill(label: "", tone: "", word: "needs", want: "failed")?.label == "Failed", "a swarm whose member failed")
// every word the hub can say has its own icon
let labels = ["Approve", "Input", "Sign in", "Failed", "Stopped", "Working", "Waiting", "Done"]
check(Set(labels.map(Home.symbol)).count == labels.count && !labels.map(Home.symbol).contains("circle"), "one icon per word", labels.map(Home.symbol))

// snooze options decode as the hub sends them, and their values go back untouched
let opts = (try? JSONDecoder().decode([DSnoozeOpt].self, from: Data(#"[{"label":"1 hour","value":"t9|1h"},{"label":"Tomorrow","value":"t9|tomorrow"},{"label":"1 week","value":"t9|1w"}]"#.utf8))) ?? []
check(opts.map(\.label) == ["1 hour", "Tomorrow", "1 week"] && opts.first?.value == "t9|1h", "the hub's spans", opts)
check(Home.span(opts, "tomorrow") == "t9|tomorrow" && Home.span(opts, "1y") == nil && Home.span([], "1h") == nil, "a span by its suffix")
check(((try? JSONDecoder().decode([DSnoozeOpt].self, from: Data("[{}]".utf8))) ?? []).first?.value == "", "missing fields are empty")

// Crew dock bounce curve & bot attention detection
check(Home.bounceOffset(elapsedMs: 0) == 0.0, "bounce starts at rest")
check(abs(Home.bounceOffset(elapsedMs: 360) - (-Home.bounceAmplitudePt)) < 0.05, "bounce peaks at ~-2.5pt mid-hop", Home.bounceOffset(elapsedMs: 360))
check(Home.bounceOffset(elapsedMs: 800) == 0.0, "bounce rests calmly in second half")
check(Home.bounceOffset(elapsedMs: 1600) == 0.0, "bounce periodic at 1600ms")
check(Home.botNeedsAttention(threadId: "t1", threadState: "asking", waiting: 0), "asking thread needs attention")
check(Home.botNeedsAttention(threadId: "t1", threadState: "idle", waiting: 1), "waiting > 0 needs attention")
check(Home.botNeedsAttention(threadId: "t1", threadState: "failed", waiting: 0), "failed thread needs attention")
check(Home.botNeedsAttention(threadId: "t1", threadState: "idle", waiting: 0, needsRowIds: ["t1"]), "needs section row needs attention")
check(!Home.botNeedsAttention(threadId: "t1", threadState: "working", waiting: 0), "working thread does not bounce")
check(!Home.botNeedsAttention(threadId: "t1", threadState: "idle", waiting: 0), "idle thread does not bounce")
let stNeeds = Home.botStatus(note: "", threadId: "t1", threadState: "idle", waiting: 1, uber: true)
check(stNeeds.word == "Needs you" && stNeeds.tone == "bad", "bot status for waiting", stNeeds)
let stWork = Home.botStatus(note: "", threadId: "t1", threadState: "working", waiting: 0, uber: false)
check(stWork.word == "Working" && stWork.tone == "run", "bot status for working", stWork)

// the top bar's crew pill: whoever asks, then whoever works, then the rest; "+n" for the others, said in the bad colour when one of them asks
let cp0 = Home.crewTopPlan(moods: [], max: 3); check(cp0.faces.isEmpty && cp0.more == 0 && !cp0.hiddenAsks, "no bots, no faces", cp0)
let cp1 = Home.crewTopPlan(moods: ["idle", "work"], max: 3); check(cp1.faces == [1, 0] && cp1.more == 0, "the one at work first", cp1)
let cp2 = Home.crewTopPlan(moods: ["idle", "sleep", "wait", "work", "idle", "idle"], max: 3); check(cp2.faces == [2, 3, 0] && cp2.more == 3 && !cp2.hiddenAsks, "who asks, then who works", cp2)
let cp3 = Home.crewTopPlan(moods: ["wait", "error", "wait", "wait", "idle"], max: 3); check(cp3.faces == [0, 1, 2] && cp3.more == 2 && cp3.hiddenAsks, "an ask past the faces colours +n", cp3)
let cp4 = Home.crewTopPlan(moods: ["idle", "wait"], max: 1); check(cp4.faces == [1] && cp4.more == 1 && !cp4.hiddenAsks, "a phone's one face is whoever asks", cp4)

// project breadcrumb resolution for thread and swarm headers (local, remote, hub-qualified, section fallback, and non-projects)
let bProjs = [
    ProjectBreadcrumbRef(id: "p1", key: "github.com/o/sensor", title: "Sensor"),
    ProjectBreadcrumbRef(id: "desk~p8", key: "desk/p8", title: "Remote Board"),
    ProjectBreadcrumbRef(id: "p2", key: "", title: "FromSection"),
]
let bSecs = [
    ProjectBreadcrumbRef(id: "h|p2", key: "laptop/p2", title: "FromSection"),
    ProjectBreadcrumbRef(id: "h|p3", key: "laptop/p3", title: "SectionOnly"),
]
check(Home.projectBreadcrumb(projectId: "p1", projects: bProjs, sectionProjects: bSecs, hasSections: true) == ProjectBreadcrumbTarget(key: "github.com/o/sensor", title: "Sensor"), "local project breadcrumb")
check(Home.projectBreadcrumb(projectId: "h|p1", projects: bProjs, sectionProjects: bSecs, hasSections: true) == ProjectBreadcrumbTarget(key: "github.com/o/sensor", title: "Sensor"), "hub-qualified project breadcrumb")
check(Home.projectBreadcrumb(projectId: "desk~p8", projects: bProjs, sectionProjects: bSecs, hasSections: true) == ProjectBreadcrumbTarget(key: "desk/p8", title: "Remote Board"), "remote project breadcrumb")
check(Home.projectBreadcrumb(projectId: "p2", projects: bProjs, sectionProjects: bSecs, hasSections: true) == ProjectBreadcrumbTarget(key: "laptop/p2", title: "FromSection"), "fallback key from section row")
check(Home.projectBreadcrumb(projectId: "p3", projects: bProjs, sectionProjects: bSecs, hasSections: true) == ProjectBreadcrumbTarget(key: "laptop/p3", title: "SectionOnly"), "section-only project breadcrumb")
check(Home.projectBreadcrumb(projectId: "chats", projects: bProjs, sectionProjects: bSecs, hasSections: true) == nil, "quick chat has no project breadcrumb")
check(Home.projectBreadcrumb(projectId: "scratch", projects: bProjs, sectionProjects: bSecs, hasSections: true) == nil, "scratch has no project breadcrumb")
check(Home.projectBreadcrumb(projectId: "p1", history: true, projects: bProjs, sectionProjects: bSecs, hasSections: true) == nil, "history thread has no project breadcrumb")
check(Home.projectBreadcrumb(projectId: "", projects: bProjs, sectionProjects: bSecs, hasSections: true) == nil, "bot/unbound thread has no project breadcrumb")
check(Home.projectBreadcrumb(projectId: "removed", projects: bProjs, sectionProjects: bSecs, hasSections: true) == nil, "unknown project has no breadcrumb")
check(Home.projectBreadcrumb(projectId: "p1", projects: bProjs, sectionProjects: bSecs, hasSections: false) == nil, "older hub without sections has no project page breadcrumb")

check(Home.needsBadge(3, prompt: true, conflicts: 2) == 6, "Needs-you count includes each conflict and the prompt")
check(Home.needsBadge(0, prompt: false, conflicts: 1) == 1 && !Home.allClear([], conflicts: 1), "conflict alone is a Needs-you item")
check(Home.needsBadge(0, prompt: false, conflicts: 0) == 0 && Home.allClear([], conflicts: 0), "resolving the last conflict restores All clear")
print("home-model: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
