import CarPlay
import Combine
import UIKit

// The car. Four tabs of the system's own templates (Talk, Needs you, Active, Projects) over the same SurfaceCenter and HandsFree as the phone. Short text, few presses, everything
// also said aloud; a risky request cannot be allowed here at all, only refused or left for the phone. Apple grants the CarPlay entitlement per app: without it iOS never
// connects this scene, and nothing else in the app changes (docs/ios-build.md).
@MainActor
final class CarPlayScene: UIResponder, CPTemplateApplicationSceneDelegate, @preconcurrency CPTabBarTemplateDelegate {
    private(set) static var connected = false
    /// Whether this build is signed for the car.
    static var entitled: Bool { Bundle.main.object(forInfoDictionaryKey: "BPCarPlay") as? String == "YES" }

    private var car: CPInterfaceController?
    private var center: SurfaceCenter { .shared }
    private let talk = CPListTemplate(title: Tr.k("surface.car.talk"), sections: [])
    private let needs = CPListTemplate(title: Tr.k("surface.needs"), sections: [])
    private let active = CPListTemplate(title: Tr.k("surface.car.active"), sections: [])
    private let projects = CPListTemplate(title: Tr.k("surface.car.projects"), sections: [])
    private var voice: CPVoiceControlTemplate?
    private var voiceShown = false
    /// The request on the screen, to leave it when it is dealt with elsewhere.
    private var asking: String?

    func templateApplicationScene(_ scene: CPTemplateApplicationScene, didConnect c: CPInterfaceController) {
        car = c; Self.connected = true
        for (t, icon) in [(talk, "mic.fill"), (needs, "hand.raised.fill"), (active, "gearshape.2.fill"), (projects, "folder.fill")] { t.tabImage = UIImage(systemName: icon); t.tabTitle = t.title }
        // the system says how many tabs this kind of app may have; what does not fit is reached from Talk
        let tabs = CPTabBarTemplate(templates: Array([talk, needs, active, projects].prefix(CPTabBarTemplate.maximumTabCount)))
        tabs.delegate = self
        c.setRootTemplate(tabs, animated: false) { _, _ in }
        center.changed["car"] = { [weak self] in self?.draw() }
        center.voice.moved = { [weak self] p in self?.voiceMoved(p) }
        center.watch(true, car: true)
        // started by the car alone, with no window: the phone's own connection comes up too
        if DataClient.shared.conn == .offline { DataClient.shared.connect() }
        draw()
        #if DEBUG
        scripted()
        #endif
    }
    func templateApplicationScene(_ scene: CPTemplateApplicationScene, didDisconnectInterfaceController c: CPInterfaceController) {
        Self.connected = false; car = nil; voice = nil; voiceShown = false; asking = nil
        center.changed["car"] = nil; center.voice.moved = nil
        center.watch(UIApplication.shared.applicationState == .active, car: false)
        if UIApplication.shared.applicationState != .active { center.watch(false, car: true) }
        // the microphone and the speaker go back to the phone or the radio
        center.voice.stop()
    }
    func tabBarTemplate(_ t: CPTabBarTemplate, didSelect s: CPTemplate) { center.refresh() }

    // MARK: the lists
    private var streamer: Bool { center.overview.streamer }
    private func item(_ text: String, _ detail: String?, _ icon: String, _ tint: UIColor = .systemGray, arrow: Bool = false, press: @escaping () -> Void) -> CPListItem {
        let i = CPListItem(text: text, detailText: detail, image: Self.symbol(icon, tint), accessoryImage: nil, accessoryType: arrow ? .disclosureIndicator : .none)
        i.handler = { _, done in press(); done() }
        return i
    }
    /// The symbol drawn as a picture: the car draws a tinted symbol black, whatever its colour, and black on black is no icon.
    static func symbol(_ name: String, _ tint: UIColor) -> UIImage? {
        let size = CPListItem.maximumImageSize
        guard let s = UIImage(systemName: name, withConfiguration: UIImage.SymbolConfiguration(pointSize: size.height * 0.5, weight: .semibold))?.withTintColor(.white, renderingMode: .alwaysOriginal) else { return nil }
        return UIGraphicsImageRenderer(size: size).image { _ in
            tint.setFill(); UIBezierPath(roundedRect: CGRect(origin: .zero, size: size), cornerRadius: size.height * 0.24).fill()
            let k = min(1, size.width * 0.66 / max(1, s.size.width)), w = s.size.width * k, h = s.size.height * k
            s.draw(in: CGRect(x: (size.width - w) / 2, y: (size.height - h) / 2, width: w, height: h))
        }
    }
    /// "2 running · 1 needs you", with nothing said of what is nought.
    private static func counts(_ running: Int, _ asks: Int) -> String { let c = [running > 0 ? Tr.surface_active(n: running) : "", asks > 0 ? Tr.surface_needs_count(n: asks) : ""].filter { !$0.isEmpty }; return c.isEmpty ? Tr.k("surface.quiet") : c.joined(separator: " · ") }
    private func fill(_ t: CPListTemplate, _ items: [CPListItem], header: String? = nil) { t.updateSections(items.isEmpty ? [] : [CPListSection(items: Array(items.prefix(CPListTemplate.maximumItemCount)), header: header, sectionIndexTitle: nil)]) }
    private func empty(_ title: String, _ text: String = "") {
        for t in [needs, active, projects] { t.emptyViewTitleVariants = [title]; t.emptyViewSubtitleVariants = text.isEmpty ? [] : [text]; t.updateSections([]) }
    }
    private func draw() {
        let o = center.overview
        needs.tabImage = UIImage(systemName: o.pendingCount > 0 ? "hand.raised.fill" : "hand.raised"); needs.showsTabBadge = o.pendingCount > 0
        guard !DataClient.shared.links.isEmpty else {
            empty(Tr.k("surface.car.unpaired"), Tr.k("surface.car.pair"))
            fill(talk, [item(Tr.k("surface.car.unpaired"), Tr.k("surface.car.pair"), "link") {}]); return
        }
        guard center.loaded, !o.offline else {
            let title = Tr.k(center.loaded ? "surface.car.offline" : "surface.car.connecting")
            empty(title, center.loaded ? Tr.k("surface.offline") : "")
            fill(talk, [item(title, Tr.k("surface.car.retry"), "arrow.clockwise") { [weak self] in self?.center.refresh() }]); return
        }
        let quieted = o.filtered > 0 ? [Tr.k("surface.focus.filtered")] : []
        let name = o.hubs.lazy.compactMap { $0.glance.bub?.name }.first ?? "Bub"
        var t = [item(streamer ? Tr.k("surface.talk") : Tr.surface_car_talk_to(name: name), Tr.k("surface.car.talk.note"), "mic.fill", .systemBlue) { [weak self] in self?.speak(TalkTarget.bub) }]
        if let last = TalkTarget.last.resolve(o), !streamer { t.append(item(Tr.k("surface.car.last"), last.name, "bubble.left.fill") { [weak self] in self?.speak(.last) }) }
        t.append(item(Tr.k("surface.car.brief"), Self.counts(o.runningCount, o.pendingCount), "speaker.wave.2.fill") { [weak self] in guard let self else { return }; self.aloud(Briefing.status(self.center.overview)) })
        fill(talk, t)

        needs.emptyViewTitleVariants = [Tr.k("surface.needs.none")]; needs.emptyViewSubtitleVariants = quieted
        fill(needs, o.asks.map { a in item(streamer ? Tr.k("surface.needs.you") : a.ask.title, streamer ? nil : Briefing.spoken(a.ask.quick ?? a.ask.text, max: 80), a.ask.wantsReply ? "questionmark.bubble.fill" : a.ask.oneTap ? "hand.raised.fill" : "exclamationmark.shield.fill", .systemOrange, arrow: true) { [weak self] in self?.review(a) } })
        active.emptyViewTitleVariants = [Tr.k("surface.threads.none")]; active.emptyViewSubtitleVariants = quieted
        fill(active, o.working.map { r in item(streamer ? Tr.k("surface.hidden.thread") : r.row.title, streamer ? nil : Self.line(r.row), "gearshape.2.fill", .systemTeal, arrow: true) { [weak self] in self?.thread(r) } })
        projects.emptyViewTitleVariants = [Tr.k("surface.car.noprojects")]; projects.emptyViewSubtitleVariants = quieted
        fill(projects, o.projects.map { p in item(p.project.title, Self.counts(p.project.running, p.project.asks), "folder.fill") { [weak self] in self?.speak(.project(p.project.id)) } })
        if let asking, !o.asks.contains(where: { $0.id == asking }), center.sending.isEmpty { self.asking = nil; car?.popToRootTemplate(animated: true) { _, _ in } }
    }
    /// "4 min · Running tests": minutes, not a clock that ticks beside the road.
    static func line(_ r: Glance.Row, owner: Bool = true) -> String {
        let m = r.startedAt > 0 ? max(0, Int(Date.now.timeIntervalSince1970) - r.startedAt) / 60 : 0
        return [m > 0 ? Duration.seconds(m * 60).formatted(.units(allowed: [.hours, .minutes], width: .abbreviated)) : "", Tr.t(r.doing.isEmpty ? "Working" : r.doing), owner ? r.owner : ""].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    // MARK: a request
    private func review(_ a: Overview.AskAt) {
        asking = a.id
        let words = Briefing.ask(a.ask, streamer: streamer, driving: true)
        var actions = [CPTextButton(title: Tr.k("surface.car.read"), textStyle: .normal) { [weak self] _ in self?.aloud(words) }]
        if a.ask.wantsReply { actions.append(CPTextButton(title: Tr.k("surface.car.answer"), textStyle: .confirm) { [weak self] _ in self?.speak(HandsFree.Target(hub: a.hub, thread: a.ask.thread, name: a.ask.title), once: true) }) }
        if a.ask.drivable { actions.append(CPTextButton(title: Tr.t("Allow"), textStyle: .confirm) { [weak self] _ in self?.answer(a, true) }) }
        if a.ask.approval { actions.append(CPTextButton(title: Tr.t("Deny"), textStyle: .cancel) { [weak self] _ in self?.answer(a, false) }) }
        if actions.count < 3 { actions.append(CPTextButton(title: Tr.k("surface.car.defer"), textStyle: .normal) { [weak self] _ in self?.later(a) }) }
        var items = [CPInformationItem(title: streamer ? nil : a.ask.project, detail: streamer ? Tr.k("surface.ask.hidden") : Briefing.spoken(a.ask.quick ?? a.ask.text, max: 160))]
        if a.ask.approval, !a.ask.drivable { items.append(CPInformationItem(title: a.ask.oneTap ? nil : Tr.k("surface.risk.high"), detail: Tr.k("surface.car.risky"))) }
        let t = CPInformationTemplate(title: streamer ? Tr.k("surface.needs.you") : a.ask.title, layout: .leading, items: items, actions: Array(actions.prefix(3)))
        if a.ask.drivable { t.trailingNavigationBarButtons = [CPBarButton(title: Tr.k("surface.car.defer")) { [weak self] _ in self?.later(a) }] }
        car?.pushTemplate(t, animated: true) { _, _ in }
    }
    private func answer(_ a: Overview.AskAt, _ allow: Bool) {
        guard center.sending[a.ask.id] == nil else { return }
        Task {
            let ok = await center.answer(a, allow: allow)
            outcome(ok ? Tr.k(allow ? "surface.allowed" : "surface.denied") : center.problem[a.ask.id] ?? Tr.k("surface.offline"))
        }
    }
    /// It stays waiting, and the phone reminds the person when they pick it up.
    private func later(_ a: Overview.AskAt) {
        asking = nil
        let n = UNMutableNotificationContent()
        n.title = streamer ? Tr.k("surface.needs.you") : a.ask.title; n.body = streamer ? Tr.k("surface.ask.hidden") : a.ask.quick ?? a.ask.text
        n.categoryIdentifier = a.ask.wantsReply ? "THREAD_REPLY" : a.ask.oneTap ? "APPROVAL_ASK" : "APPROVAL_REVIEW"; n.threadIdentifier = a.ask.thread
        n.filterCriteria = FocusRule.criteria(needs: true, hidden: streamer)
        n.userInfo = ["thread": a.ask.thread, "ask": a.ask.id, "hub": a.hub, "key": "ask-" + a.ask.id, "quick": a.ask.quick ?? ""]
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "car-" + a.ask.id, content: n, trigger: nil))
        car?.popToRootTemplate(animated: true) { [weak self] _, _ in self?.tell(Tr.k("surface.car.deferred")) }
    }

    // MARK: a running thread
    private func thread(_ r: Overview.RowAt) {
        let t = CPInformationTemplate(title: streamer ? Tr.k("surface.hidden.thread") : r.row.title, layout: .leading, items: [CPInformationItem(title: streamer ? nil : r.row.owner, detail: streamer ? Tr.k("surface.hidden") : Self.line(r.row, owner: false))], actions: [
            CPTextButton(title: Tr.k("surface.car.read"), textStyle: .normal) { [weak self] _ in self?.aloud(Tr.surface_brief_thread(title: Briefing.spoken(r.row.title), doing: Self.line(r.row))) },
            CPTextButton(title: Tr.k("surface.car.steer"), textStyle: .confirm) { [weak self] _ in self?.speak(HandsFree.Target(hub: r.hub, thread: r.row.thread, name: r.row.title), once: true) },
            CPTextButton(title: Tr.t("Stop"), textStyle: .cancel) { [weak self] _ in self?.stop(r) }])
        car?.pushTemplate(t, animated: true) { _, _ in }
    }
    private func stop(_ r: Overview.RowAt) {
        // a slip of the finger must not end an hour's work
        ask(Tr.surface_car_stop_ask(title: streamer ? Tr.k("surface.hidden.thread") : r.row.title), yes: Tr.t("Stop")) { [weak self] in
            guard let self else { return }
            Task { let ok = await self.center.stop(r.hub, thread: r.row.thread); _ = try? await self.car?.popToRootTemplate(animated: true); self.outcome(ok ? Tr.k("surface.stopped") : self.center.problem[r.row.thread] ?? Tr.k("surface.offline")) }
        }
    }

    // MARK: messages
    private func ask(_ title: String, yes: String, then: @escaping () -> Void) {
        let a = CPAlertTemplate(titleVariants: [title], actions: [
            CPAlertAction(title: Tr.t("Cancel"), style: .cancel) { [weak self] _ in self?.car?.dismissTemplate(animated: true) { _, _ in } },
            CPAlertAction(title: yes, style: .destructive) { [weak self] _ in self?.car?.dismissTemplate(animated: true) { _, _ in then() } }])
        present(a)
    }
    private func tell(_ text: String) { present(CPAlertTemplate(titleVariants: [text], actions: [CPAlertAction(title: Tr.t("OK"), style: .default) { [weak self] _ in self?.car?.dismissTemplate(animated: true) { _, _ in } }])) }
    /// What a press came to, shown and said: nobody should look twice at the screen to know it.
    private func outcome(_ text: String) { tell(text); if !center.voice.active { aloud(text) } }
    private func present(_ t: CPTemplate) {
        guard let car else { return }
        if car.presentedTemplate != nil { car.dismissTemplate(animated: false) { _, _ in car.presentTemplate(t, animated: true) { _, _ in } } } else { car.presentTemplate(t, animated: true) { _, _ in } }
    }
    private func aloud(_ text: String) { center.voice.read(text) }

    // MARK: voice
    private func speak(_ to: TalkTarget) {
        guard let t = to.resolve(center.overview, preferred: DataClient.shared.usingKey) else { tell(Tr.k("surface.talk.nobody")); return }
        speak(HandsFree.Target(hub: t.hub, thread: t.thread, name: t.name))
    }
    private func speak(_ t: HandsFree.Target, once: Bool = false) { talking = true; Task { await center.voice.start(t, once: once) } }
    private var talking = false
    private func states() -> [CPVoiceControlState] {
        func s(_ id: String, _ title: String, _ icon: String, _ tint: UIColor, repeats: Bool = true) -> CPVoiceControlState { CPVoiceControlState(identifier: id, titleVariants: [title], image: UIImage(systemName: icon)?.withTintColor(tint, renderingMode: .alwaysOriginal), repeats: repeats) }
        let all = [s("listening", Tr.k("surface.voice.listening"), "waveform", .systemRed), s("thinking", Tr.k("surface.voice.thinking"), "ellipsis.bubble.fill", .systemPurple), s("speaking", Tr.k("surface.voice.speaking"), "speaker.wave.2.fill", .systemBlue)]
        // a way out on the screen itself, where the system draws buttons here; before 26.4 the car's Back does it
        if #available(iOS 26.4, *), CPVoiceControlState.maximumActionButtonCount > 0, let x = UIImage(systemName: "xmark") {
            for state in all { let b = CPButton(image: x) { [weak self] _ in self?.center.voice.stop() }; b.title = Tr.k("surface.voice.end"); state.actionButtons = [b] }
        }
        return all
    }
    private func voiceMoved(_ p: HandsFree.Phase) {
        guard let car, talking else { return }
        let id: String
        switch p {
        case .listening: id = "listening"
        case .thinking: id = "thinking"
        case .speaking: id = "speaking"
        case .idle: talking = false; hideVoice(nil); return
        case .failed(let t): talking = false; hideVoice(t.settings ? t.text + " " + Tr.k("surface.car.phone") : t.text); return
        }
        if let voice, voiceShown { voice.activateVoiceControlState(withIdentifier: id); return }
        let v = CPVoiceControlTemplate(voiceControlStates: states())
        voice = v; voiceShown = true
        show(v, on: car)
    }
    private func show(_ v: CPVoiceControlTemplate, on car: CPInterfaceController) {
        // one template at a time may stand in front: a message still up makes room
        if car.presentedTemplate != nil { car.dismissTemplate(animated: false) { [weak self] ok, _ in if ok { self?.show(v, on: car) } }; return }
        car.presentTemplate(v, animated: true) { [weak self] ok, _ in
            guard let self else { return }
            // the car would not show it: the conversation is still heard
            if !ok { self.voiceShown = false; return }
            v.activateVoiceControlState(withIdentifier: self.current)
        }
    }
    private var current: String { switch center.voice.phase { case .thinking: "thinking"; case .speaking: "speaking"; default: "listening" } }
    private func hideVoice(_ message: String?) {
        guard voiceShown else { if let message { tell(message) }; return }
        voice = nil; voiceShown = false
        car?.dismissTemplate(animated: true) { [weak self] _, _ in if let message { self?.tell(message) } }
    }

    #if DEBUG
    /// A check without hands: BACKPLANE_CAR=needs|active|projects|review|thread|talk opens that screen once the first picture is here.
    private func scripted() {
        guard let what = ProcessInfo.processInfo.environment["BACKPLANE_CAR"] else { return }
        Task {
            while !center.loaded { try? await Task.sleep(for: .milliseconds(200)) }
            try? await Task.sleep(for: .seconds(1))
            let o = center.overview
            switch what {
            case "needs", "active", "projects":
                if #available(iOS 17.0, *), let tabs = car?.rootTemplate as? CPTabBarTemplate { tabs.select(what == "needs" ? needs : what == "active" ? active : projects) }
            case "review": if let a = o.asks.first(where: { $0.ask.oneTap }) ?? o.asks.first { review(a) }
            case "risky": if let a = o.asks.first(where: { $0.ask.approval && !$0.ask.oneTap }) { review(a) }
            case "thread": if let r = o.working.first { thread(r) }
            case "talk": speak(TalkTarget.bub)
            default: break
            }
        }
    }
    #endif
}
