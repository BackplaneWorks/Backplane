import ActivityKit
import AppIntents
import CoreSpotlight
import SwiftUI
import UIKit
import UserNotifications
import WidgetKit

// The app's one picture of every paired hub, for the Needs you strip, the talk screen, Siri, the car and the surfaces outside the app. It reads each hub's `glance.get`,
// hands the hubs to the widget extension (SurfaceVault), and is the one place a request is answered or a turn stopped from any of them.
@MainActor
@Observable
final class SurfaceCenter {
    static let shared = SurfaceCenter()
    /// Everything the hubs said, and what the person's Focus leaves of it: every surface shows the second.
    private(set) var whole = Overview(hubs: [])
    private(set) var overview = Overview(hubs: [])
    private(set) var focus = SurfaceVault.focus
    private(set) var loaded = false
    /// Presses on their way, by request or thread id, and why the last one failed.
    private(set) var sending: [String: String] = [:]
    private(set) var problem: [String: String] = [:]
    /// Where a widget, a control, Siri or a link asked to go; DataRoot takes it.
    var wanted: SurfaceRoute?
    var toast: SurfaceToast?
    let voice = HandsFree()
    /// Told after each new picture (the car's screens).
    @ObservationIgnored var changed: [String: () -> Void] = [:]
    @ObservationIgnored private var reading: Task<Void, Never>?
    @ObservationIgnored private var beat: Task<Void, Never>?
    @ObservationIgnored private var toasted: [String: Date] = [:]
    @ObservationIgnored private var toastEnd: Task<Void, Never>?
    @ObservationIgnored private var told = Overview(hubs: [])
    @ObservationIgnored private var car = false
    #if DEBUG
    @ObservationIgnored private var fixtureActive = false
    #endif

    private var client: DataClient { .shared }
    private let d = UserDefaults.standard

    // MARK: choices kept on this phone
    var talkTo: TalkTarget { didSet { d.set(talkTo.raw, forKey: "surface.talk"); share() } }
    var readback: Bool { didSet { d.set(readback, forKey: "surface.readback"); share() } }

    /// Whether answers are read aloud: the person's setting, or their Focus while it is on. In the car always: there is no other way to hear one.
    var speaks: Bool { readback || focus.voice || CarPlayScene.connected }

    private init() {
        talkTo = TalkTarget(UserDefaults.standard.string(forKey: "surface.talk") ?? "bub")
        readback = UserDefaults.standard.object(forKey: "surface.readback") as? Bool ?? true
    }

    #if DEBUG
    /// Populate `SurfaceCenter.shared.overview` from `HomePreviewFixtures` for hub-free UI captures
    /// (`BACKPLANE_FIXTURE=stress300|compact`), including both one-tap low-risk and high-risk asks.
    func applyPreviewFixture(_ ds: HomePreviewFixtures.Dataset, hubKey: String, labKey: String) {
        let nowSec = ds.nowMs / 1000
        let hubName = "Studio"
        let titlesById = Dictionary(uniqueKeysWithValues: ds.threads.map { ($0.id, $0.title) })
        let titleOf: (String) -> String = { titlesById[$0] ?? $0 }
        var glance = Glance()
        glance.at = nowSec
        glance.running = 12
        glance.pending = 5
        glance.name = hubName
        glance.bub = Glance.Bub(bot: "b-bub", thread: "t-bot-bub", name: "Bub")
        glance.asks = [
            Glance.Ask(
                id: "ask-fixture-1",
                thread: "t-need-approval",
                title: titleOf("t-need-approval"),
                project: "PowerBoard Rev C",
                kind: "approval",
                tool: "Bash",
                text: "Export 4-layer Gerbers, drill files, and centroid CSV to mfg/rev-c/",
                risk: "low",
                quick: "kicad-cli pcb export gerbers power-rev-c.kicad_pcb",
                at: nowSec - 120,
                projectId: "p-power-revc"
            ),
            Glance.Ask(
                id: "ask-fixture-2",
                thread: "t-need-input",
                title: titleOf("t-need-input"),
                project: "PowerBoard Rev C",
                kind: "question",
                tool: "AskUserQuestion",
                text: "TPS63020 gives 94% efficiency at 3.6V LiFePO4 but adds 6.2 mm² footprint",
                risk: "high",
                quick: nil,
                at: nowSec - 300,
                projectId: "p-power-revc"
            ),
            Glance.Ask(
                id: "ask-fixture-3",
                thread: "t-need-signin",
                title: titleOf("t-need-signin"),
                project: "RF Front-End 2.4G",
                kind: "approval",
                tool: "Bash",
                text: "Authenticate distributor session to fetch live stock for 42 passives",
                risk: "high",
                quick: nil,
                at: nowSec - 540,
                projectId: "p-rf-frontend"
            ),
            Glance.Ask(
                id: "ask-fixture-4",
                thread: "t-need-es",
                title: titleOf("t-need-es"),
                project: "Bench Test Rig",
                kind: "approval",
                tool: "Bash",
                text: "Run DRC and export BOM for 5V regulator test board",
                risk: "low",
                quick: "kicad-cli pcb drc --severity-all reg5v.kicad_pcb",
                at: nowSec - 1500,
                projectId: "p-bench-rig"
            ),
            Glance.Ask(
                id: "ask-fixture-5",
                thread: "t-bot-kicad",
                title: titleOf("t-bot-kicad"),
                project: "",
                kind: "approval",
                tool: "Edit",
                text: "DRC found 1 courtyard overlap on U4 — shift U4 +0.25 mm?",
                risk: "low",
                quick: "shift U4 courtyard +0.25mm",
                at: nowSec - 480,
                bot: "KicadBot"
            ),
        ]
        glance.threads = [
            Glance.Row(thread: "t-need-approval", title: titleOf("t-need-approval"), project: "PowerBoard Rev C", state: "needs", doing: "Waiting for approval", startedAt: nowSec - 840, at: nowSec - 120, asks: 1, projectId: "p-power-revc"),
            Glance.Row(thread: "t-run-1", title: titleOf("t-run-1"), project: "FlightCtrl STM32", state: "running", doing: "Running 240s bench replay on log_0412.bin", startedAt: nowSec - 420, at: nowSec - 60, projectId: "p-flight-ctrl"),
            Glance.Row(thread: "t-run-2", title: titleOf("t-run-2"), project: "PowerBoard Rev C", state: "running", doing: "Inspecting B.Cu thermal relief pads", startedAt: nowSec - 300, at: nowSec - 120, projectId: "p-power-revc"),
            Glance.Row(thread: "t-run-3", title: titleOf("t-run-3"), project: "Enclosure CNC", state: "running", doing: "Checking wall thickness >= 1.8 mm", startedAt: nowSec - 240, at: nowSec - 180, projectId: "p-enclosure-cnc"),
        ]
        glance.recent = [
            Glance.Row(thread: "t-bulk-001", title: titleOf("t-bulk-001"), project: "PowerBoard Rev C", state: "done", doing: "0 errors, 24 tests passed", at: nowSec - 1080, projectId: "p-power-revc"),
            Glance.Row(thread: "t-bulk-002", title: titleOf("t-bulk-002"), project: "FlightCtrl STM32", state: "done", doing: "Reviewed and clean", at: nowSec - 2160, projectId: "p-flight-ctrl"),
        ]
        glance.projects = ds.projects.prefix(4).map { p in
            Glance.Pulse(id: p.id, title: p.title, running: 2, asks: p.waiting)
        }

        // Second paired live hub ("Lab Bench"): 1 one-tap request + 2 running agents so multi-hub UI is exercised.
        let streamerMode = (ProcessInfo.processInfo.environment["BACKPLANE_FIXTURE_STREAMER"] ?? "").lowercased()
        if streamerMode == "1" || streamerMode == "all" || streamerMode == "hub1" {
            glance.streamer = true
        }
        let labAskTitle = "Verify 48V bus pre-charge relay timing and inrush current waveform"
        let labRun1Title = "Capture 100 ms PSU inrush trace across cold-start power cycle"
        let labRun2Title = "Run -10C to +70C thermal chamber drift sweep on ADC reference"
        var labGlance = Glance()
        labGlance.at = nowSec
        labGlance.running = 2
        labGlance.pending = 1
        labGlance.name = "Lab Bench"
        labGlance.streamer = (streamerMode == "1" || streamerMode == "all" || streamerMode == "hub2")
        labGlance.asks = [
            Glance.Ask(
                id: "ask-hub2-1",
                thread: "t-lab-ask-1",
                title: labAskTitle,
                project: "Bench Test Rig",
                kind: "approval",
                tool: "Bash",
                text: "Run 48V pre-charge scope capture script on lab bench PSU",
                risk: "low",
                quick: "python3 bench/precharge_capture.py --vbus 48",
                at: nowSec - 180,
                projectId: "p-lab-rig"
            ),
        ]
        labGlance.threads = [
            Glance.Row(
                thread: "t-lab-run-1",
                title: labRun1Title,
                project: "Bench Test Rig",
                state: "running",
                doing: "Capturing 100 ms inrush trace on channel 2",
                startedAt: nowSec - 360,
                at: nowSec - 45,
                asks: 0,
                projectId: "p-lab-rig"
            ),
            Glance.Row(
                thread: "t-lab-run-2",
                title: labRun2Title,
                project: "Bench Test Rig",
                state: "running",
                doing: "Sweeping thermal chamber 25C to 70C",
                startedAt: nowSec - 900,
                at: nowSec - 90,
                asks: 0,
                projectId: "p-lab-rig"
            ),
        ]

        // Like push/glance.rs, a hidden request has no one-tap approval.
        // Keep the synthetic titles in the input so captures can detect redaction failures.
        if glance.streamer {
            for i in glance.asks.indices { glance.asks[i].quick = nil }
        }
        if labGlance.streamer {
            for i in labGlance.asks.indices { labGlance.asks[i].quick = nil }
        }

        let o = Overview(hubs: [
            HubGlance(key: hubKey, name: hubName, glance: glance, live: true),
            HubGlance(key: labKey, name: "Lab Bench", glance: labGlance, live: true),
        ])
        fixtureActive = true
        whole = o
        overview = o
        loaded = true
    }
    #endif

    /// Once, as the app starts, in the background too: buttons on a Live Activity and Siri act through these.
    func start() {
        SurfaceVault.save(focus: focus)
        client.hush(focus.hide)
        share()
        shortcuts()
        Task { await readFocus() }
        IslandDecision.answer = { hub, p in await SurfaceCenter.shared.fromIsland(hub, p) }
        IslandStop.stop = { hub, thread in await SurfaceCenter.shared.stopFromIsland(hub, thread) }
        IslandStop.ask = { hub, thread in
            await SurfaceCenter.shared.show(hub) { $0.asking = thread; $0.problem = nil; $0.sent = nil }
            guard let thread else { return }
            // a question nobody answers goes away; iOS gives the app about this long after a press
            Task { try? await Task.sleep(for: .seconds(15)); await SurfaceCenter.shared.show(hub) { if $0.asking == thread { $0.asking = nil } } }
        }
        VoiceEnd.end = { SurfaceCenter.shared.voice.stop() }
        SurfaceRouter.take = { r in SurfaceCenter.shared.wanted = r }
        AlertActions.register()
    }

    // MARK: the hubs
    /// The paired hubs, handed to the extension. Called when a hub, the language or Streamer Mode changes.
    func share() {
        #if DEBUG
        if fixtureActive { return }
        #endif
        var s = SurfaceShare()
        s.hubs = client.links.compactMap { l in guard let k = Pairing.key(l), let u = Pairing.socket(l) else { return nil }; return SurfaceHub(key: k, name: k == client.usingKey ? client.hubDisplayName : client.hubLabel(k), socket: u) }
        // the hub list is in the order they were used; the names of the others come with their own picture
        s.current = client.usingKey; s.hidden = client.streamerHubs; s.talk = talkTo.raw; s.readback = readback; s.lang = AppSettings.shared.lang
        guard s != SurfaceVault.own else { return }
        let before = SurfaceVault.own ?? SurfaceVault.read("share", SurfaceShare.self)
        for gone in Set(before?.hubs.map(\.key) ?? []).subtracting(s.hubs.map(\.key)) { SurfaceVault.forget(gone) }
        for h in s.hidden { SurfaceVault.forget(h) }
        SurfaceVault.own = s
        SurfaceVault.save(s)
        WidgetCenter.shared.reloadAllTimelines()
        if #available(iOS 18.0, *) { ControlCenter.shared.reloadAllControls() }
        refresh()
    }
    /// The paired hub a push or a link names (its key, or the address it calls itself), else the one in use.
    func key(of raw: String) -> String {
        let keys = client.links.compactMap { Pairing.key($0) }
        if keys.contains(raw) { return raw }
        if let k = Pairing.key(raw), keys.contains(k) { return k }
        return client.usingKey
    }

    // MARK: the picture
    func refresh() {
        guard reading == nil else { return }
        reading = Task { await load(); reading = nil }
    }
    @discardableResult func load(seconds: Double = 6) async -> Overview {
        #if DEBUG
        if fixtureActive { return overview }
        #endif
        await tellFocus()
        let all = await SurfaceHubs.overview(seconds: seconds)
        // a read cut short says nothing about the hubs
        guard !Task.isCancelled else { return overview }
        if all != whole { whole = all }
        let o = all.through(focus)
        if o != overview { overview = o }
        loaded = true
        shortcuts()
        brief()
        let shape = Self.shape(o)
        if shape != Self.shape(told) {
            told = o
            WidgetCenter.shared.reloadAllTimelines()
            if #available(iOS 18.0, *) { ControlCenter.shared.reloadAllControls() }
            Spotlight.index(o)
        }
        await freshen(all)
        for f in changed.values { f() }
        return o
    }
    /// What a widget draws, without the clock: only a change in it is worth one of iOS's few redraws.
    private static func shape(_ o: Overview) -> [String] { o.hubs.map { h in "\(h.key)|\(h.live)|\(h.glance.streamer)|\(h.glance.asks.map(\.id))|\(h.glance.threads.map { $0.thread + $0.state })|\(h.glance.projects.map { "\($0.id)\($0.running)\($0.asks)" })" } }
    /// Read again now and then while somebody looks: the app in front, or the car's screen.
    func watch(_ on: Bool, car: Bool = false) {
        if car { self.car = on }
        beat?.cancel(); beat = nil
        guard on || self.car else { leave(); return }
        beat = Task { [weak self] in while !Task.isCancelled { await self?.load(); try? await Task.sleep(for: .seconds(15)) } }
    }

    /// Going to the back: one last look, so the icon's menu and the widgets say how things were left.
    private func leave() {
        var time = UIBackgroundTaskIdentifier.invalid
        let end = { if time != .invalid { UIApplication.shared.endBackgroundTask(time); time = .invalid } }
        time = UIApplication.shared.beginBackgroundTask(withName: "surface.leave") { end() }
        Task { await load(); end() }
    }

    // MARK: the person's Focus (Shared/FocusFilter.swift)
    /// Ask the system what the Focus asks now: at launch and on coming to the front, for a start or an end this app slept through.
    func readFocus() async {
        do { await heard(focus: try await BackplaneFocusFilterIntent.current.rule) }
        catch SetFocusFilterIntentError.notFound { await heard(focus: FocusRule()) }
        catch {} // not known: what it was stays, which errs towards hiding
    }
    func heard(focus f: FocusRule) async {
        guard f != focus else { await tellFocus(); return }
        if !f.voice { d.removeObject(forKey: "surface.briefed") }
        focus = f
        SurfaceVault.save(focus: f)
        let waiting = whole.pendingCount
        client.hush(f.hide)
        if f.hide, waiting > 0 { AlertActions.remind(waiting) }
        overview = whole.through(f)
        share()          // hides or shows every hub in the widgets, and reads the picture again
        shortcuts()
        WidgetCenter.shared.reloadAllTimelines()
        await load()     // which tells the hubs first
    }
    /// The hubs write what a push says, so each is told when this phone hides names, and told again until it has heard. No other phone is touched.
    private func tellFocus() async {
        var told = d.dictionary(forKey: "surface.focus.told") as? [String: Bool] ?? [:]
        let hubs = SurfaceVault.share.hubs, want = focus.hide
        for h in hubs where told[h.key] ?? false != want {
            guard (try? await HubWire.call(h.socket, "device.prefs", client.devicePrefs(hide: want), seconds: 5)) != nil, focus.hide == want else { continue }
            told[h.key] = want
        }
        d.set(told.filter { t in hubs.contains { $0.key == t.key } }, forKey: "surface.focus.told")
    }
    /// Once in a voice-first Focus, with the app in front or in the car: how things stand.
    private func brief() {
        guard focus.voice, !voice.active, !d.bool(forKey: "surface.briefed"), CarPlayScene.connected || UIApplication.shared.applicationState == .active else { return }
        d.set(true, forKey: "surface.briefed")
        voice.read(Briefing.status(overview))
    }

    // MARK: the menu on the app's icon
    func shortcuts() {
        let hidden = hides
        var last = d.data(forKey: "surface.project").flatMap { try? JSONDecoder().decode(LastProject.self, from: $0) }
        // under Streamer Mode the hub's names are not names: the project is kept, its title is not
        if let l = HomeActions.last(whole), !whole.streamer { last = l; d.set(try? JSONEncoder().encode(l), forKey: "surface.project") }
        if let l = last, !client.links.contains(where: { Pairing.key($0) == l.hub }) { last = nil }
        let all = HomeActions.dynamic(whole, last: last, hidden: hidden)
        guard all != menu else { return }
        menu = all; PhoneScene.show(all)
    }
    @ObservationIgnored private var menu: [HomeAction] = []
    var lastProject: LastProject? { d.data(forKey: "surface.project").flatMap { try? JSONDecoder().decode(LastProject.self, from: $0) } }

    // MARK: acting
    /// Answer a request. Nothing says it is done before the hub has said so; a refusal is kept under the request's id.
    @discardableResult func answer(_ hub: String, thread: String, ask: String, _ answer: String, quick: String? = nil) async -> Bool {
        #if DEBUG
        if fixtureActive { return false }
        #endif
        guard sending[ask] == nil else { return false }
        sending[ask] = answer == "decline" ? "deny" : "allow"; problem[ask] = nil
        defer { sending[ask] = nil }
        do {
            try await SurfaceHubs.answer(hub, thread: thread, ask: ask, answer, quick: quick)
            await load()
            return true
        } catch { problem[ask] = SurfaceError.text(error); await load(); return false }
    }
    @discardableResult func answer(_ a: Overview.AskAt, allow: Bool) async -> Bool {
        guard !allow || a.ask.oneTap else { return false }
        return await answer(a.hub, thread: a.ask.thread, ask: a.ask.id, allow ? "accept" : "decline", quick: a.ask.quick)
    }
    /// Names and answers are not shown or said: Streamer Mode on any hub, or this phone's Focus.
    var hides: Bool { overview.streamer || focus.hide || client.streamer || !client.streamerHubs.isEmpty }
    @discardableResult func stop(_ hub: String, thread: String) async -> Bool {
        #if DEBUG
        if fixtureActive { return false }
        #endif
        guard sending[thread] == nil else { return false }
        voice.cut(hub, thread: thread)
        sending[thread] = "stop"; problem[thread] = nil
        defer { sending[thread] = nil }
        do { try await SurfaceHubs.stop(hub, thread: thread); await load(); return true } catch { problem[thread] = SurfaceError.text(error); return false }
    }

    // MARK: the Live Activity's buttons: pending at once, then what the hub said
    private func show(_ hub: String, _ change: (inout IslandAttributes.ContentState) -> Void) async {
        guard let a = Activity<IslandAttributes>.activities.first(where: { $0.attributes.hub == hub }) else { return }
        var s = a.content.state; change(&s)
        await a.update(ActivityContent(state: s, staleDate: a.content.staleDate))
    }
    /// A Live Activity the hub's pushes did not keep up is set right from what the hub just said.
    private func freshen(_ o: Overview) async {
        for a in Activity<IslandAttributes>.activities {
            guard let g = o.hubs.first(where: { $0.key == a.attributes.hub && $0.live })?.glance, a.content.state.sending == nil, a.activityState == .active || a.activityState == .stale else { continue }
            guard let s = IslandAttributes.ContentState(g) else { if a.activityState == .stale { await a.end(nil, dismissalPolicy: .immediate) }; continue }
            let old = a.content.state
            if a.activityState == .stale || old.approvalId ?? "" != s.approvalId ?? "" || old.running != s.running || old.pending ?? 0 != s.pending ?? 0 || old.private ?? false != s.private ?? false {
                await a.update(ActivityContent(state: s, staleDate: .now.addingTimeInterval(900)))
            }
        }
    }
    private func fromIsland(_ hub: String, _ p: [String: String]) async -> Bool {
        let allow = p["answer"] == "accept"
        await show(hub) { $0.sending = allow ? "allow" : "deny"; $0.problem = nil }
        if hub == IslandPreview.hub { await IslandPreview.answered(allow); return true }
        let ok = await answer(hub, thread: p["thread"] ?? "", ask: p["ask"] ?? "", p["answer"] ?? "", quick: p["quick"])
        let why = problem[p["ask"] ?? ""] ?? Tr.k("surface.offline")
        await show(hub) {
            $0.sending = nil
            guard ok else { $0.problem = why; return }
            guard $0.approvalId == p["ask"] else { return } // the hub's own next word came first
            $0.approvalId = ""; $0.approvalText = nil; $0.quick = nil; $0.risk = nil; $0.pending = max(0, ($0.pending ?? 1) - 1)
            $0.sent = Tr.k(allow ? "surface.allowed" : "surface.denied"); $0.headline = "Working"
        }
        return ok
    }
    private func stopFromIsland(_ hub: String, _ thread: String) async -> Bool {
        await show(hub) { $0.sending = "stop"; $0.problem = nil; $0.asking = nil }
        if hub == IslandPreview.hub { await IslandPreview.end(); return true }
        let ok = await stop(hub, thread: thread), why = problem[thread] ?? Tr.k("surface.offline")
        await show(hub) { $0.sending = nil; if ok { $0.sent = Tr.k("surface.stopped") } else { $0.problem = why } }
        return ok
    }

    // MARK: talking
    func talk(hub: String = "", thread: String = "") {
        Task {
            if !loaded { await load() }
            guard let t = target(hub: hub, thread: thread) else { voice.nobody(overview); return }
            await voice.start(t)
        }
    }
    func target(hub: String = "", thread: String = "") -> HandsFree.Target? {
        if !thread.isEmpty {
            let row = whole.hubs.flatMap { h in (h.glance.threads + h.glance.recent).map { (h.key, $0) } }.first { $0.1.thread == thread && (hub.isEmpty || $0.0 == hub) }
            let name = row?.1.title ?? client.threads.first { $0.id == thread }?.title ?? ""
            return HandsFree.Target(hub: hub.isEmpty ? row?.0 ?? client.usingKey : hub, thread: thread, name: name)
        }
        return talkTo.resolve(whole, preferred: hub.isEmpty ? client.usingKey : hub).map { HandsFree.Target(hub: $0.hub, thread: $0.thread, name: $0.name) }
    }

    // MARK: an alert while the app is in front
    /// One card per alert, though it may come both as a push and on the socket. A question or a request never makes one: it waits in its thread, and the
    /// thread's row and the Needs you count say so. Only someone listening hands-free is told, by voice.
    func toast(_ given: SurfaceToast) {
        var t = given
        if client.streamer {
            // names are hidden, a request is not: it is said that something waits
            guard t.asks else { return }
            t.title = Tr.k("surface.needs.you"); t.body = Tr.k("surface.ask.hidden"); t.quick = ""
        }
        toasted = toasted.filter { $0.value.timeIntervalSinceNow > -120 }
        guard toasted[t.id] == nil else { return }
        toasted[t.id] = .now
        if t.asks {
            if focus.voice, !voice.active { voice.read(Briefing.spoken(t.title) + ". " + Briefing.spoken(t.quick.isEmpty ? t.body : t.quick, max: 240)) }
            return
        }
        guard toast?.reply.writing != true else { return }
        withAnimation(.spring(duration: 0.35)) { toast = t }
        toastEnd?.cancel()
        toastEnd = Task {
            try? await Task.sleep(for: .seconds(6))
            if !Task.isCancelled { dismissToast(t.id) }
        }
    }
    func dismissToast(_ id: String, explicit: Bool = false) {
        guard let t = toast, t.reply.allowsDismissal(explicit: explicit, current: t.id, original: id) else { return }
        withAnimation { toast = nil }
    }
    func toastGone(thread: String) {
        guard let t = toast, !thread.isEmpty, t.thread == thread else { return }
        dismissToast(t.id)
    }
}

struct SurfaceToast: Equatable, Identifiable {
    var id = "", hub = "", thread = "", title = "", body = "", quick = "", category = ""
    /// It asks for something: a question, a request, or a thread that waits for the person.
    var asks = false
    var reply = ToastReply()
    var target = PushTarget()
    init(info: [AnyHashable: Any], title: String, body: String, category: String) {
        func s(_ k: String) -> String { info[k] as? String ?? "" }
        target = PushTarget.parse(userInfo: info)
        id = s("key"); thread = target.thread; hub = target.hub; quick = s("quick")
        asks = !target.ask.isEmpty || s("kind") == "needs_you" || category == "THREAD_REPLY" || category.hasPrefix("APPROVAL")
        self.title = title; self.body = body; self.category = category
    }
}

/// Threads and requests in the system's search. Nothing of a hub under Streamer Mode, and an answered request leaves.
enum Spotlight {
    static let domain = "surface"
    static func index(_ o: Overview) {
        let items: [CSSearchableItem] = o.hubs.filter { !$0.glance.streamer }.flatMap { h in
            (h.glance.threads + h.glance.recent).map { r in
                let a = CSSearchableItemAttributeSet(contentType: .content)
                a.title = r.title; a.contentDescription = [r.owner, h.name].filter { !$0.isEmpty }.joined(separator: " · ")
                a.keywords = ["Backplane", r.project, r.bot].filter { !$0.isEmpty }
                let item = CSSearchableItem(uniqueIdentifier: SurfaceRoute.thread(h.key, r.thread).absoluteString, domainIdentifier: domain, attributeSet: a)
                if #available(iOS 18.0, *) { a.associateAppEntity(ThreadEntity(hub: h.key, hubName: h.name, row: r), priority: r.running ? 2 : 1) }
                item.expirationDate = .now.addingTimeInterval(14 * 86400)
                return item
            }
        }
        let index = CSSearchableIndex.default()
        index.deleteSearchableItems(withDomainIdentifiers: [domain]) { _ in if !items.isEmpty { index.indexSearchableItems(items) } }
    }
}

/// The example Live Activity of Settings: the real system surface with example names, through every state, so a person sees where it will be before an agent needs them.
@MainActor
enum IslandPreview {
    static let hub = "preview"
    private static var run: Task<Void, Never>?
    private static func now() -> Int { Int(Date.now.timeIntervalSince1970) }
    static func state(_ kind: String) -> IslandAttributes.ContentState {
        let started = now() - 274
        let lines: [IslandAttributes.Line] = [
            .init(thread: "p1", title: Tr.k("surface.preview.first"), doing: "Running tests", project: "Studio", bot: "Bub", startedAt: started),
            .init(thread: "p2", title: Tr.k("surface.preview.second"), doing: "Editing files", project: "Studio", startedAt: started + 90),
            .init(thread: "p3", title: Tr.k("surface.preview.third"), doing: "Searching the web", project: "Studio", startedAt: started + 200)]
        var s = IslandAttributes.ContentState(running: 3, startedAt: started, approvalId: "", pending: 0, headline: "Working", lines: lines)
        switch kind {
        case "needs", "risky":
            s.running = 2; s.pending = 2; s.approvalId = "preview-ask"; s.approvalThread = "p1"; s.kind = "approval"; s.tool = "Bash"; s.headline = "Needs approval"
            s.quick = kind == "needs" ? "Bash: cargo test -p host --release" : nil
            s.approvalText = kind == "needs" ? s.quick : "Bash: git push --force origin main"
            s.risk = kind == "needs" ? "low" : "high"
        case "done":
            s.running = 0; s.finishedAt = now(); s.headline = "Finished"; s.lines = [lines[0]]; s.lines[0].doing = "Finished"; s.summary = Tr.k("surface.preview.summary")
        case "single": s.running = 1; s.lines = [lines[0]]
        case "private": s.private = true; s.headline = "Working"
        default: break
        }
        return s
    }
    /// Nil when it started, else why not.
    static func start() async -> String? {
        guard ActivityAuthorizationInfo().areActivitiesEnabled else { return Tr.k("surface.preview.off") }
        await end()
        do {
            let a = try Activity.request(attributes: IslandAttributes(hub: hub), content: ActivityContent(state: state("working"), staleDate: .now.addingTimeInterval(300)))
            run = Task {
                try? await Task.sleep(for: .seconds(8)); guard !Task.isCancelled else { return }
                await a.update(ActivityContent(state: state("needs"), staleDate: .now.addingTimeInterval(300)))
                try? await Task.sleep(for: .seconds(45)); guard !Task.isCancelled else { return }
                await finish(a)
            }
            return nil
        } catch { return error.localizedDescription }
    }
    static func answered(_ allow: Bool) async {
        run?.cancel()
        try? await Task.sleep(for: .milliseconds(700))
        guard let a = Activity<IslandAttributes>.activities.first(where: { $0.attributes.hub == hub }) else { return }
        var s = state("working"); s.sent = Tr.k(allow ? "surface.allowed" : "surface.denied")
        await a.update(ActivityContent(state: s, staleDate: .now.addingTimeInterval(300)))
        run = Task { try? await Task.sleep(for: .seconds(6)); if !Task.isCancelled { await finish(a) } }
    }
    private static func finish(_ a: Activity<IslandAttributes>) async { await a.end(ActivityContent(state: state("done"), staleDate: nil), dismissalPolicy: .after(.now.addingTimeInterval(60))) }
    static func end() async {
        run?.cancel(); run = nil
        for a in Activity<IslandAttributes>.activities where a.attributes.hub == hub { await a.end(nil, dismissalPolicy: .immediate) }
    }
}
