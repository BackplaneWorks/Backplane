// ViewerRail (Backplane/ViewerRail.swift) against the hub's `viewer.rail` reply (feature `rail`).
// Compiled with ViewerRail.swift alone, outside the app: scripts/mobile/ios-unit-tests.sh.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }

let json = """
{"rail":[
  {"id":"files","label":"Files","group":"work","state":"off"},
  {"id":"board","label":"Board","group":"design","state":"disabled","why":"No board in this project"},
  {"id":"schematic","label":"Schematic","group":"design","state":"on"},
  {"id":"gerbers","label":"Gerbers","group":"design","state":"off"},
  {"id":"simulation","label":"Simulation","group":"design","state":"off"},
  {"id":"terminal","label":"Terminal","group":"tools","state":"off"},
  {"id":"commands","label":"Commands","group":"tools","state":"off"},
  {"id":"unknown","label":"Unknown","group":"work","state":"off"}
],"has":{"board":false,"schematic":true,"mech":false,"gerbers":true},"mode":"viewer"}
"""

let reply = try! JSONDecoder().decode(DViewerRailReply.self, from: Data(json.utf8))
let noGerb = ViewerRail.phoneTabs(reply.rail, gerbersSupported: false)
check(noGerb.map(\.tab) == ["Files", "Board", "Schematic"], "hub order preserved, tools/sim/gerbers/unknown dropped", noGerb.map(\.tab))
check(noGerb.map(\.label) == ["Files", "Board", "Schematic"], "hub labels preserved", noGerb.map(\.label))
check(noGerb[1].disabled && noGerb[1].why == "No board in this project", "disabled entry keeps why", noGerb[1])
check(noGerb[2].on && !noGerb[2].disabled, "on entry lit", noGerb[2])
check(reply.has == DViewerRailHas(board: false, schematic: true, mech: false, gerbers: true), "decodes has object", reply.has as Any)

let withGerb = ViewerRail.phoneTabs(reply.rail, gerbersSupported: true)
check(withGerb.map(\.tab) == ["Files", "Board", "Schematic", "Gerbers"], "gerbers kept when feature present", withGerb.map(\.tab))

// Authoritative empty list stays empty (never falls back to static strip)
check(ViewerRail.phoneTabs([], gerbersSupported: false).isEmpty, "empty phoneTabs stays empty")
check(ViewerRail.phoneTabs([
    DViewerRailEntry(id: "terminal", label: "Terminal", group: "tools", state: "off"),
    DViewerRailEntry(id: "simulation", label: "Simulation", group: "design", state: "off"),
], gerbersSupported: false).isEmpty, "only tools/simulation stays empty")

let staticTabs = ["Board", "Schematic", "3D", "Mech", "Files", "Diff", "Review", "Browser"]
let noFeat = ViewerRailState(threadId: "t1")
check(noFeat.strip(hasRail: false, gerbersSupported: false).map(\.tab) == staticTabs, "no feature uses static strip")

let (loading, req1) = noFeat.beginRequest(threadId: "t1", hasRail: true)
check(loading.strip(hasRail: true, gerbersSupported: false).isEmpty, "loading before first reply is empty")

let failedNoGood = loading.onFailure(req1, hasRail: true)
check(failedNoGood.strip(hasRail: true, gerbersSupported: false).map(\.tab) == staticTabs, "failure with no prior good list falls back")

let (loading2, req2) = failedNoGood.beginRequest(threadId: "t1", hasRail: true)
let emptyOut = loading2.onReply(req2, entries: [], hasRail: true, gerbersSupported: false, currentTab: "Board", hasFileLink: false)
check(emptyOut.accepted && emptyOut.tab == "" && emptyOut.stopWatch, "authoritative empty reply clears tab and stops watch", emptyOut)
check(emptyOut.state.strip(hasRail: true, gerbersSupported: false).isEmpty, "authoritative empty reply keeps empty strip")

let good = [
    DViewerRailEntry(id: "files", label: "Files", group: "work", state: "on"),
    DViewerRailEntry(id: "diff", label: "Diff", group: "work", state: "off"),
]
let (loading3, req3) = emptyOut.state.beginRequest(threadId: "t1", hasRail: true)
let goodOut = loading3.onReply(req3, entries: good, hasRail: true, gerbersSupported: false, currentTab: "", hasFileLink: false)
check(goodOut.state.strip(hasRail: true, gerbersSupported: false).map(\.tab) == ["Files", "Diff"], "loaded good list")
check(goodOut.tab == "Files", "selects hub on entry")

let (loading4, req4) = goodOut.state.beginRequest(threadId: "t1", hasRail: true)
let failedAfterGood = loading4.onFailure(req4, hasRail: true)
check(failedAfterGood.strip(hasRail: true, gerbersSupported: false).map(\.tab) == ["Files", "Diff"], "failure keeps last good list")

// Reconciles against `has` even when removed Gerbers entry is marked "on"
let gerbRemoved = [
    DViewerRailEntry(id: "gerbers", label: "Gerbers", group: "design", state: "on"),
    DViewerRailEntry(id: "files", label: "Files", group: "work", state: "off"),
]
let (sg, rg) = ViewerRailState(threadId: "t1").beginRequest(threadId: "t1", hasRail: true)
let gerbOut = sg.onReply(rg, entries: gerbRemoved, has: DViewerRailHas(board: false, schematic: false, mech: false, gerbers: false), hasRail: true, gerbersSupported: true, currentTab: "Gerbers", hasFileLink: false)
check(gerbOut.accepted && gerbOut.tab == "Files" && gerbOut.stopWatch, "reconciles away from removed Gerbers via has", gerbOut)

// A board or the 3D assembly opened from the System page stays on show in a project with no board or part of its own
let systemOnly = [
    DViewerRailEntry(id: "board", label: "Board", group: "design", state: "on"),
    DViewerRailEntry(id: "mech", label: "Mech", group: "design", state: "on"),
    DViewerRailEntry(id: "system", label: "System", group: "design", state: "off"),
    DViewerRailEntry(id: "files", label: "Files", group: "work", state: "off"),
]
let noDesign = DViewerRailHas(board: false, schematic: false, mech: false, gerbers: false, system: true)
for page in ["Board", "Mech"] {
    let (so, ro) = ViewerRailState(threadId: "t1").onLocalSelect().beginRequest(threadId: "t1", hasRail: true)
    func reply(_ opened: String) -> ViewerRailReconcileOutcome {
        so.onReply(ro, entries: systemOnly, has: noDesign, hasRail: true, gerbersSupported: false, currentTab: page, hasFileLink: false, openedTab: opened)
    }
    check(reply(page).accepted && reply(page).tab == page && !reply(page).stopWatch, "a file opened on \(page) stays on show", reply(page))
    check(reply("").tab == "System", "\(page) with nothing opened on it gives way", reply(""))
    check(reply("Schematic").tab == "System", "a file opened on another tab does not keep \(page)", reply("Schematic"))
}

// Drops reply carrying older localSelectionSeq and requests refetch
let entries = [
    DViewerRailEntry(id: "board", label: "Board", group: "design", state: "disabled", why: "No board"),
    DViewerRailEntry(id: "schematic", label: "Schematic", group: "design", state: "on"),
    DViewerRailEntry(id: "files", label: "Files", group: "work", state: "off"),
]
let (s1, r1) = ViewerRailState(threadId: "t1").beginRequest(threadId: "t1", hasRail: true)
let afterLocal = s1.onLocalSelect()
let staleLocal = afterLocal.onReply(r1, entries: entries, hasRail: true, gerbersSupported: false, currentTab: "Board", hasFileLink: false)
check(!staleLocal.accepted && staleLocal.refetch && !staleLocal.stopWatch && staleLocal.tab == "Board", "older localSelectionSeq dropped with refetch", staleLocal)

let (s2, r2) = afterLocal.beginRequest(threadId: "t1", hasRail: true)
let embedded = s2.onReply(r2, entries: entries, hasRail: true, gerbersSupported: false, currentTab: "Terminal", hasFileLink: false)
check(embedded.accepted && embedded.tab == "Terminal", "a rail update leaves the embedded terminal open")
let fresh = s2.onReply(r2, entries: entries, hasRail: true, gerbersSupported: false, currentTab: "Board", hasFileLink: false)
check(fresh.accepted && !fresh.refetch && fresh.tab == "Schematic" && !fresh.stopWatch, "watch-to-watch reconcile skips stopWatch", fresh)

// Stale request seq, stale thread, and feature loss dropped
let (s3, r3) = fresh.state.beginRequest(threadId: "t1", hasRail: true)
let (s4, r4) = s3.beginRequest(threadId: "t1", hasRail: true)
check(!s4.onReply(r3, entries: [], hasRail: true, gerbersSupported: false, currentTab: "Schematic", hasFileLink: false).accepted, "older request id dropped")

let (otherThread, _) = s4.beginRequest(threadId: "t2", hasRail: true)
check(!otherThread.onReply(r4, entries: entries, hasRail: true, gerbersSupported: false, currentTab: "Schematic", hasFileLink: false).accepted, "other thread late reply dropped")

let lost = s4.onFeatureChanged(hasRail: false)
check(lost.strip(hasRail: false, gerbersSupported: false) == ViewerRail.fallbackTabs, "feature loss reverts to static strip")
check(!lost.onReply(r4, entries: entries, hasRail: false, gerbersSupported: false, currentTab: "Schematic", hasFileLink: false).accepted, "reply dropped after feature loss")

// Disabled tab tap issues zero watches and records why
let tabs = ViewerRail.phoneTabs([
    DViewerRailEntry(id: "board", label: "Board", group: "design", state: "disabled", why: "No board in this project"),
    DViewerRailEntry(id: "files", label: "Files", group: "work", state: "on"),
], gerbersSupported: false)
let s0 = ViewerRailState(status: .loaded, hasGood: true, threadId: "t1")
let tapDisabled = s0.tap(tabs[0], currentTab: "Files")
check(tapDisabled.tab == "Files" && !tapDisabled.tabChanged && !tapDisabled.shouldWatch && !tapDisabled.stopWatch && tapDisabled.state.disabledWhy == "No board in this project" && tapDisabled.state.localSelectionSeq == 0, "disabled tap issues zero watches")

let tapEnabled = tapDisabled.state.tap(tabs[1], currentTab: "Board")
check(tapEnabled.tab == "Files" && tapEnabled.tabChanged && !tapEnabled.shouldWatch && tapEnabled.stopWatch && tapEnabled.state.disabledWhy == "" && tapEnabled.state.localSelectionSeq == 1, "enabled tap to non-watch tab stops watch")

// Cross-layer controller test with fake transport: ordered watch replacement + stale-local refetch
final class FakeTransport: ViewerRailTransport {
    var log: [String] = []
    var nextFetch: DViewerRailReply?
    func fetchRail(threadId: String, page: String, diff: Bool) -> DViewerRailReply? {
        log.append("fetch:\(threadId):\(page)")
        return nextFetch
    }
    func watch(threadId: String, kind: String) { log.append("watch:\(threadId):\(kind)") }
    func stopWatch(threadId: String) { log.append("stop:\(threadId)") }
}

let tr = FakeTransport()
let ctrl = ViewerRailController(transport: tr, state: ViewerRailState(threadId: "t1"), tab: "Board")

let (cs1, cr1) = ctrl.state.beginRequest(threadId: "t1", hasRail: true)
ctrl.state = cs1
let reply1 = DViewerRailReply(
    rail: [
        DViewerRailEntry(id: "board", label: "Board", group: "design", state: "on"),
        DViewerRailEntry(id: "schematic", label: "Schematic", group: "design", state: "off"),
        DViewerRailEntry(id: "files", label: "Files", group: "work", state: "off"),
    ],
    has: DViewerRailHas(board: false, schematic: true, mech: false, gerbers: false)
)
ctrl.applyReply(cr1, reply: reply1, hasRail: true, gerbersSupported: true)
check(ctrl.tab == "Schematic" && tr.log == ["watch:t1:schematic"], "watch-to-watch reconcile issues watch without stop", tr.log)

tr.log.removeAll()
let (cs2, cr2) = ctrl.state.beginRequest(threadId: "t1", hasRail: true)
ctrl.state = cs2
ctrl.selectLocal("Gerbers")
check(tr.log == ["watch:t1:gerbers"], "local watch-to-watch switch issues watch without stop", tr.log)
tr.log.removeAll()

tr.nextFetch = DViewerRailReply(
    rail: [
        DViewerRailEntry(id: "gerbers", label: "Gerbers", group: "design", state: "on"),
        DViewerRailEntry(id: "files", label: "Files", group: "work", state: "off"),
    ],
    has: DViewerRailHas(board: false, schematic: false, mech: false, gerbers: false)
)
ctrl.applyReply(cr2, reply: reply1, hasRail: true, gerbersSupported: true)
check(ctrl.tab == "Files" && tr.log == ["fetch:t1:gerbers", "stop:t1"], "stale localSelectionSeq refetches and stops watch before landing on Files", tr.log)

// Split requires both board and schematic (matching hub present::rail::rail)
check(!DViewerRailHas(board: true, schematic: false, mech: false, gerbers: false).available("Split"), "split unavailable without schematic")
check(!DViewerRailHas(board: false, schematic: true, mech: false, gerbers: false).available("Split"), "split unavailable without board")
check(DViewerRailHas(board: true, schematic: true, mech: false, gerbers: false).available("Split"), "split available when board and schematic exist")

let splitStale = [
    DViewerRailEntry(id: "board", label: "Board", group: "design", state: "off"),
    DViewerRailEntry(id: "schematic", label: "Schematic", group: "design", state: "disabled", why: "No schematic in this project"),
    DViewerRailEntry(id: "split", label: "Split", group: "layout", state: "on"),
]
let (ss, sr) = ViewerRailState(threadId: "t1").beginRequest(threadId: "t1", hasRail: true)
let splitOut = ss.onReply(sr, entries: splitStale, has: DViewerRailHas(board: true, schematic: false, mech: false, gerbers: false), hasRail: true, gerbersSupported: false, currentTab: "Split", hasFileLink: false)
check(splitOut.accepted && splitOut.tab == "Board" && !splitOut.stopWatch, "reconciles away from Split to Board without stopWatch when schematic missing", splitOut)

// Split (group == "layout") is omitted from strip tabs, Mech stays in design after 3D, and Split toggle drives Split <-> last design tab
let grouped = [
    DViewerRailEntry(id: "board", label: "Board", group: "design", state: "off"),
    DViewerRailEntry(id: "schematic", label: "Schematic", group: "design", state: "off"),
    DViewerRailEntry(id: "3d", label: "3D", group: "design", state: "off"),
    DViewerRailEntry(id: "mech", label: "Mech", group: "design", state: "off"),
    DViewerRailEntry(id: "split", label: "Split", group: "layout", state: "on"),
    DViewerRailEntry(id: "files", label: "Files", group: "work", state: "off"),
]
let groupedTabs = ViewerRail.phoneTabs(grouped, gerbersSupported: false)
check(groupedTabs.map(\.tab) == ["Board", "Schematic", "3D", "Mech", "Files"], "layout split omitted from strip, mech in design after 3D", groupedTabs.map(\.tab))

let (sb, rb) = ViewerRailState(threadId: "t1").beginRequest(threadId: "t1", hasRail: true)
let bothHas = DViewerRailHas(board: true, schematic: true, mech: true, gerbers: false)
let keepSplit = sb.onReply(rb, entries: grouped, has: bothHas, hasRail: true, gerbersSupported: false, currentTab: "Split", hasFileLink: false)
check(keepSplit.accepted && keepSplit.tab == "Split" && !keepSplit.stopWatch, "active Split stays on Split when board and schematic exist", keepSplit)
check(keepSplit.state.splitToggle(hasRail: true, currentTab: "Board") == DViewerSplitToggle(available: true, active: false, visible: true, why: ""), "split toggle visible on Board")
check(keepSplit.state.splitToggle(hasRail: true, currentTab: "Files") == DViewerSplitToggle(available: true, active: false, visible: false, why: ""), "split toggle hidden on Files")
check(keepSplit.state.splitToggle(hasRail: true, currentTab: "Split") == DViewerSplitToggle(available: true, active: true, visible: true, why: ""), "split toggle active on Split")

let enterSplit = keepSplit.state.toggleSplit(currentTab: "Schematic", lastDesignTab: "Schematic")
check(enterSplit.tab == "Split" && enterSplit.tabChanged && enterSplit.shouldWatch && !enterSplit.stopWatch, "toggleSplit enters Split")
let exitSplit = enterSplit.state.toggleSplit(currentTab: "Split", lastDesignTab: "Schematic")
check(exitSplit.tab == "Schematic" && exitSplit.tabChanged && exitSplit.shouldWatch && !exitSplit.stopWatch, "toggleSplit returns to last design tab")

// Fold omits dead rows from the strip while badge decodes both pill and live dot, and group is preserved for dividers
let badgeJson = """
{
  "rail": [
    {"id": "board", "label": "Board", "group": "design", "state": "disabled", "why": "No board", "fold": true},
    {"id": "files", "label": "Files", "group": "work", "state": "on"},
    {"id": "diff", "label": "Diff", "group": "work", "state": "off", "badge": {"text": "4", "tone": "accent"}},
    {"id": "review", "label": "Review", "group": "work", "state": "off", "badge": {"text": "99+", "tone": "bad"}},
    {"id": "browser", "label": "Browser", "group": "work", "state": "off", "badge": {"tone": "ok"}}
  ]
}
""".data(using: .utf8)!
let decoded = try! JSONDecoder().decode(DViewerRailReply.self, from: badgeJson)
let foldedTabs = ViewerRail.phoneTabs(decoded.rail, gerbersSupported: false)
check(foldedTabs.map(\.tab) == ["Files", "Diff", "Review", "Browser"], "fold omits disabled board from phone strip", foldedTabs.map(\.tab))
check(foldedTabs[0].badge == nil, "idle tab has nil badge")
check(foldedTabs[1].badge == DViewerRailBadge(text: "4", tone: "accent") && !(foldedTabs[1].badge?.isDot ?? true), "diff carries pill badge")
check(foldedTabs[2].badge == DViewerRailBadge(text: "99+", tone: "bad"), "review carries capped bad pill badge")
check(foldedTabs[3].badge == DViewerRailBadge(text: "", tone: "ok") && (foldedTabs[3].badge?.isDot ?? false), "browser carries live dot badge")
check(foldedTabs.allSatisfy { $0.group == "work" }, "group preserved on tabs for strip dividers")

// Gerbers folded with under == "board" omits Gerbers tab, exposes Board-header toggle, and keeps Board lit
let underEntries = [
    DViewerRailEntry(id: "board", label: "Board", group: "design", state: "off"),
    DViewerRailEntry(id: "gerbers", label: "Gerbers", group: "design", state: "on", fold: true, under: "board"),
    DViewerRailEntry(id: "files", label: "Files", group: "work", state: "off"),
]
let underTabs = ViewerRail.phoneTabs(underEntries, gerbersSupported: true)
check(underTabs.map(\.tab) == ["Board", "Files"], "folded gerbers omitted from strip", underTabs.map(\.tab))
check(ViewerRail.isTabLit(underTabs[0], currentTab: "Gerbers", entries: underEntries), "Board tab stays lit while Gerbers is active")
let (sg2, rg2) = ViewerRailState(threadId: "t1").beginRequest(threadId: "t1", hasRail: true)
let gOut = sg2.onReply(rg2, entries: underEntries, has: DViewerRailHas(board: true, schematic: false, mech: false, gerbers: true), hasRail: true, gerbersSupported: true, currentTab: "Board", hasFileLink: false)
check(gOut.accepted && gOut.tab == "Gerbers", "onReply preserves hub-selected Gerbers even when folded", gOut)
check(gOut.state.gerbersToggle(hasRail: true, gerbersSupported: true, currentTab: "Gerbers") == DViewerGerbersToggle(available: true, active: true, visible: true), "gerbersToggle active on Gerbers")
check(gOut.state.gerbersToggle(hasRail: true, gerbersSupported: true, currentTab: "Board") == DViewerGerbersToggle(available: true, active: false, visible: true), "gerbersToggle visible on Board")
check(gOut.state.toggleGerbers(currentTab: "Gerbers").tab == "Board", "toggleGerbers returns to Board")

// Project view rail: mode:"project", sticky host (`prefer`), `project-home-<id>` + `ensure: true` for Diff/Browser, and fallbacks
check(ViewerRail.projectId(fromThreadId: "project-home-p1") == "p1", "extracts project id from project-home-")
check(ViewerRail.projectId(fromThreadId: "project-home-") == nil, "empty project-home- returns nil")
check(ViewerRail.projectId(fromThreadId: "t1") == nil, "normal thread returns nil")
check(ViewerRail.canUseProjectRail(projectId: "p1"), "local project supports project rail")
check(!ViewerRail.canUseProjectRail(projectId: "link~p1"), "far project uses fallback")
check(!ViewerRail.canUseProjectRail(projectId: "chats"), "quick chats uses fallback")
check(!ViewerRail.canUseProjectRail(projectId: ""), "empty project uses fallback")
check(ViewerRail.needsEnsuredThread(tab: "Diff") && ViewerRail.needsEnsuredThread(tab: "Browser"), "Diff and Browser need ensured thread")
check(!ViewerRail.needsEnsuredThread(tab: "Files") && !ViewerRail.needsEnsuredThread(tab: "Board") && !ViewerRail.needsEnsuredThread(tab: "Review"), "read-only tabs do not need ensured thread")

let projJson = """
{
  "mode": "project",
  "host": "t42",
  "has": {"board": true, "schematic": true, "mech": true, "gerbers": false},
  "rail": [
    {"id": "board", "label": "Board", "group": "design", "state": "off"},
    {"id": "schematic", "label": "Schematic", "group": "design", "state": "off"},
    {"id": "3d", "label": "3D", "group": "design", "state": "off"},
    {"id": "mech", "label": "Mech", "group": "design", "state": "off"},
    {"id": "files", "label": "Files", "group": "work", "state": "off"},
    {"id": "diff", "label": "Diff", "group": "work", "state": "off", "badge": {"text": "3", "tone": "accent"}},
    {"id": "review", "label": "Review", "group": "work", "state": "off", "badge": {"text": "2", "tone": "bad"}},
    {"id": "browser", "label": "Browser", "group": "work", "state": "off", "badge": {"tone": "ok"}},
    {"id": "terminal", "label": "Terminal", "group": "tools", "state": "off"}
  ]
}
""".data(using: .utf8)!
let projReply = try! JSONDecoder().decode(DViewerRailReply.self, from: projJson)
check(projReply.mode == "project" && projReply.host == "t42", "decodes mode and host", projReply)

let (ps1, preq1) = ProjectRailState().beginRequest(projectId: "p1", hasRail: true)
check(preq1.prefer == "", "first project request has empty prefer")
let psLoaded = ps1.onReply(preq1, reply: projReply, hasRail: true)
let projStrip = psLoaded.strip(hasRail: true, gerbersSupported: false, hasBoards: true)
check(projStrip.map(\.tab) == ["Board", "Schematic", "3D", "Mech", "Files", "Diff", "Review", "Browser"], "project strip exposes full hardware rail without tools", projStrip.map(\.tab))
check(projStrip[5].badge == DViewerRailBadge(text: "3", tone: "accent"), "project diff badge preserved")
check(projStrip[6].badge == DViewerRailBadge(text: "2", tone: "bad"), "project review badge preserved")
check(projStrip[7].badge == DViewerRailBadge(text: "", tone: "ok"), "project browser dot preserved")
check(psLoaded.targetForTap(projStrip[5]) == ProjectRailTapTarget(threadId: "t42", tab: "Diff", needsEnsure: false), "real host opens Diff directly without ensure")

// Subsequent refresh sends sticky prefer = "t42"
let (ps2, preq2) = psLoaded.beginRequest(projectId: "p1", hasRail: true)
check(preq2.prefer == "t42", "refresh carries sticky prefer host", preq2.prefer)

// Threadless project returns project-home-<id>: Files/Review open directly, Diff/Browser require ensure: true
let threadlessReply = DViewerRailReply(
    rail: [
        DViewerRailEntry(id: "files", label: "Files", group: "work", state: "off"),
        DViewerRailEntry(id: "diff", label: "Diff", group: "work", state: "off"),
        DViewerRailEntry(id: "browser", label: "Browser", group: "work", state: "off"),
    ],
    mode: "project",
    host: "project-home-p2"
)
let (pt1, ptReq1) = ps2.beginRequest(projectId: "p2", hasRail: true)
check(ptReq1.prefer == "", "switching project resets prefer")
check(pt1.onReply(preq2, reply: projReply, hasRail: true) == pt1, "stale reply from previous project dropped")
let ptLoaded = pt1.onReply(ptReq1, reply: threadlessReply, hasRail: true)
let codeStrip = ptLoaded.strip(hasRail: true, gerbersSupported: false, hasBoards: false)
check(codeStrip.map(\.tab) == ["Files", "Diff", "Browser"], "code project strip", codeStrip.map(\.tab))
check(ptLoaded.targetForTap(codeStrip[0]) == ProjectRailTapTarget(threadId: "project-home-p2", tab: "Files", needsEnsure: false), "Files on project-home does not need ensure")
check(ptLoaded.targetForTap(codeStrip[1]) == ProjectRailTapTarget(threadId: "project-home-p2", tab: "Diff", needsEnsure: true), "Diff on project-home needs ensure")
check(ptLoaded.targetForTap(codeStrip[2]) == ProjectRailTapTarget(threadId: "project-home-p2", tab: "Browser", needsEnsure: true), "Browser on project-home needs ensure")

let ptEnsured = ptLoaded.applyEnsuredHost("t99")
check(ptEnsured.targetForTap(codeStrip[1]) == ProjectRailTapTarget(threadId: "t99", tab: "Diff", needsEnsure: false), "after ensure, Diff opens directly on ensured host")
let (_, ptReq2) = ptEnsured.beginRequest(projectId: "p2", hasRail: true)
check(ptReq2.prefer == "t99", "after ensure, refresh prefers ensured host")

// Far project and no-feature fallback keep card.boards + Files
let (pf1, _) = ProjectRailState().beginRequest(projectId: "link~p9", hasRail: true)
check(pf1.strip(hasRail: true, gerbersSupported: false, hasBoards: true).map(\.tab) == ["Board", "Schematic", "3D", "Files"], "far project with boards falls back")
check(pf1.strip(hasRail: true, gerbersSupported: false, hasBoards: false).map(\.tab) == ["Files"], "far project without boards falls back to Files")

// Version skew: hub advertises `rail` but not `rail.project` -> viewer sends `{thread: "project-home-..."}` and project strip falls back
check(ViewerRail.railTarget(threadId: "project-home-p1", hasProjectRail: false) == .thread("project-home-p1"), "without rail.project, project-home routes via thread")
check(ViewerRail.railTarget(threadId: "project-home-p1", hasProjectRail: true) == .project("p1"), "with rail.project, local project-home routes via project")
check(ViewerRail.railTarget(threadId: "project-home-link~p1", hasProjectRail: true) == .thread("project-home-link~p1"), "far project-home routes via thread")
check(ViewerRail.railTarget(threadId: "t1", hasProjectRail: true) == .thread("t1"), "normal thread always routes via thread")
let (skewState, _) = ProjectRailState().beginRequest(projectId: "p1", hasRail: false)
check(skewState.status == .noFeature && skewState.strip(hasRail: false, gerbersSupported: false, hasBoards: true).map(\.tab) == ["Board", "Schematic", "3D", "Files"], "without rail.project, project strip falls back to card.boards + Files")

let hostCheck = ProjectRailState(projectId: "p")
check(!hostCheck.acceptsHost("", for: "p") && !hostCheck.acceptsHost("project-home-p", for: "p"), "empty and placeholder hosts cannot open an interactive tab")
check(hostCheck.acceptsHost("thread", for: "p") && !hostCheck.acceptsHost("thread", for: "q"), "only a real host for the requested project")

print("viewer-rail: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
