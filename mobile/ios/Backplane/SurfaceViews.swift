import AppIntents
import CoreSpotlight
import SwiftUI

// The quick bar (home and threads), the list of what needs the person on every hub, the talk screen, and the card an alert makes while the app is in front.

/// Voice, what needs you, and Stop, one press away. It keeps one row while the words fit and stacks when they do not, so no text size cuts a button.
struct QuickBar: View {
    var thread = ""
    var running = false
    @State private var center = SurfaceCenter.shared
    @State private var typing = false
    @State private var sheet = false
    @Environment(\.dynamicTypeSize) private var size
    private var asks: [Overview.AskAt] { center.overview.asks.filter { thread.isEmpty || $0.ask.thread != thread || $0.hub != DataClient.shared.usingKey } }
    private var stopping: Bool { center.sending[thread] == "stop" }

    var body: some View {
        if !typing {
            VStack(spacing: 8) {
                if let a = asks.first { NeedsStrip(a: a, more: asks.count - 1) { sheet = true } }
                let row = Group { TalkButton(thread: thread, wide: size.isAccessibilitySize); if running { stop } }
                if size.isAccessibilitySize { VStack(spacing: 8) { row } } else { HStack(spacing: 8) { row } }
                if let p = center.problem[thread], !thread.isEmpty { Label(p, systemImage: "exclamationmark.triangle.fill").dui(12).foregroundStyle(BackplaneDesign.bad).frame(maxWidth: .infinity, alignment: .leading) }
            }
            .padding(.horizontal, 12).padding(.vertical, 8)
            .background(BackplaneDesign.panel).overlay(alignment: .top) { DLine() }
            .accessibilityElement(children: .contain).accessibilityIdentifier("surface.quickbar")
            .sheet(isPresented: $sheet) { NavigationStack { NeedsPage() }.dataSheet().presentationDetents([.medium, .large]) }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in typing = true }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidHideNotification)) { _ in typing = false }
        } else {
            Color.clear.frame(height: 0).onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidHideNotification)) { _ in typing = false }
        }
    }
    private var stop: some View {
        Button { Task { await center.stop(DataClient.shared.usingKey, thread: thread) } } label: {
            HStack(spacing: 6) { if stopping { ProgressView().controlSize(.small) } else { Image(systemName: "stop.fill") }; Text(stopping ? Tr.k("surface.stopping") : Tr.t("Stop")) }.frame(maxWidth: size.isAccessibilitySize ? .infinity : nil)
        }.buttonStyle(DButton(danger: true)).disabled(stopping).accessibilityIdentifier("surface.stop")
    }
}

/// A tap starts a conversation; held down, it listens until let go and sends.
struct TalkButton: View {
    var thread = ""
    var wide = false
    @State private var center = SurfaceCenter.shared
    @State private var down: Task<Void, Never>?
    @State private var holding = false
    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: holding ? "waveform" : "mic.fill").symbolEffect(.variableColor.iterative, isActive: holding)
            Text(holding ? Tr.k("surface.voice.release") : Tr.k("surface.talk.hold")).lineLimit(2).minimumScaleFactor(0.8).multilineTextAlignment(.leading)
        }
        .dui(14, weight: .semibold).foregroundStyle(BackplaneDesign.onAccent)
        .padding(.horizontal, 14).padding(.vertical, 8).frame(maxWidth: .infinity, minHeight: 44)
        .background(BackplaneDesign.accent, in: RoundedRectangle(cornerRadius: DRadius.control)).contentShape(Rectangle())
        .gesture(DragGesture(minimumDistance: 0)
            .onChanged { _ in
                guard down == nil else { return }
                down = Task { try? await Task.sleep(for: .milliseconds(350)); guard !Task.isCancelled else { return }; holding = true; Haptics.impact(); center.talk(hub: thread.isEmpty ? "" : DataClient.shared.usingKey, thread: thread, hold: true) }
            }
            .onEnded { v in
                down?.cancel(); down = nil
                if holding { holding = false; if center.voice.phase == .listening { center.voice.finish() } else { center.voice.stop() } }
                else if abs(v.translation.width) + abs(v.translation.height) < 30 { tap() }
            })
        .accessibilityElement(children: .ignore).accessibilityLabel(Tr.k("surface.talk")).accessibilityAddTraits(.isButton).accessibilityAction { tap() }.accessibilityIdentifier("surface.talk")
    }
    private func tap() { Haptics.impact(.light); center.talk(hub: thread.isEmpty ? "" : DataClient.shared.usingKey, thread: thread) }
}

/// The first request of any hub: what it is, and its answer.
private struct NeedsStrip: View {
    let a: Overview.AskAt
    let more: Int
    let all: () -> Void
    @State private var center = SurfaceCenter.shared
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            AskText(a: a, lines: 2)
            AskButtons(a: a)
            if more > 0 {
                Button(action: all) { HStack(spacing: 4) { Text(Tr.surface_more(n: more)); Image(systemName: "chevron.up").font(.caption2) }.dui(13, weight: .medium).foregroundStyle(BackplaneDesign.accentText).frame(minHeight: 32) }.buttonStyle(.plain).accessibilityIdentifier("surface.needs.all")
            }
        }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
            .background(BackplaneDesign.background, in: RoundedRectangle(cornerRadius: DRadius.card)).overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(BackplaneDesign.warn.opacity(0.6), lineWidth: 1))
            .accessibilityElement(children: .contain).accessibilityIdentifier("surface.needs.strip")
    }
}
struct AskText: View {
    let a: Overview.AskAt
    var lines: Int?
    var body: some View {
        let hidden = SurfaceCenter.shared.overview.hubs.first { $0.key == a.hub }?.glance.streamer == true
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                Image(systemName: a.ask.wantsReply ? "questionmark.bubble.fill" : "hand.raised.fill").foregroundStyle(BackplaneDesign.warn).dui(13)
                Text(hidden ? Tr.k("surface.needs.you") : a.ask.title).dui(14, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(lines == nil ? 3 : 1)
            }
            if SurfaceCenter.shared.overview.several, !hidden { Text(verbatim: [a.hubName, a.ask.project].filter { !$0.isEmpty }.joined(separator: " · ")).dui(12).foregroundStyle(BackplaneDesign.dim).lineLimit(1) }
            Text(hidden ? Tr.k("surface.ask.hidden") : a.ask.quick ?? a.ask.text).dmono(12).foregroundStyle(BackplaneDesign.secondaryText).lineLimit(lines).fixedSize(horizontal: false, vertical: true)
            if a.ask.approval, a.ask.risk == "high", !hidden { Label(Tr.k("surface.risk.high"), systemImage: "exclamationmark.shield.fill").dui(12, weight: .medium).foregroundStyle(BackplaneDesign.warn) }
        }.accessibilityElement(children: .combine)
    }
}
/// Allow only where one tap may allow it; a risky one is opened and read first. A press shows it is on its way, and a refusal stays until the next press.
struct AskButtons: View {
    let a: Overview.AskAt
    var done: (() -> Void)?
    @State private var center = SurfaceCenter.shared
    @Environment(\.dynamicTypeSize) private var size
    var body: some View {
        let on = center.sending[a.ask.id]
        VStack(alignment: .leading, spacing: 6) {
            if let on {
                HStack(spacing: 8) { ProgressView().controlSize(.small); Text(Tr.k(on == "allow" ? "surface.allowing" : "surface.denying")).dui(14, weight: .medium).foregroundStyle(BackplaneDesign.dim) }.frame(minHeight: 44)
            } else { ViewThatFits(in: .horizontal) { HStack(spacing: 8) { buttons }; VStack(alignment: .leading, spacing: 8) { buttons } } }
            if let p = center.problem[a.ask.id] { Label(p, systemImage: "exclamationmark.triangle.fill").dui(12).foregroundStyle(BackplaneDesign.bad).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("surface.ask.problem") }
        }
    }
    @ViewBuilder private var buttons: some View {
        if a.ask.oneTap { Button(Tr.t("Allow")) { Task { if await center.answer(a, allow: true) { Haptics.success(); done?() } } }.buttonStyle(DButton(primary: true)).accessibilityIdentifier("surface.allow") }
        if a.ask.approval { Button(Tr.t("Deny")) { Task { if await center.answer(a, allow: false) { done?() } } }.buttonStyle(DButton()).accessibilityIdentifier("surface.deny") }
        Button(Tr.t(a.ask.wantsReply ? "Reply" : "Review")) { done?(); DataClient.shared.openPush(thread: a.ask.thread, ask: a.ask.id, hub: a.hub) }.buttonStyle(DButton(primary: !a.ask.oneTap)).accessibilityIdentifier("surface.review")
    }
}

/// Everything that waits, then what runs, on every paired hub.
struct NeedsPage: View {
    @Environment(\.dismiss) private var dismiss
    @State private var center = SurfaceCenter.shared
    @State private var ending: Overview.RowAt?
    var body: some View {
        let o = center.overview
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 14) {
                if center.focus.narrows { FocusNote() }
                if o.offline { Label(Tr.k("surface.offline"), systemImage: "wifi.exclamationmark").dui(14).foregroundStyle(BackplaneDesign.warn) }
                if DataClient.shared.links.isEmpty { Label(Tr.k("surface.unpaired"), systemImage: "link").dui(15).foregroundStyle(BackplaneDesign.text).fixedSize(horizontal: false, vertical: true) }
                else if o.asks.isEmpty, center.loaded, !o.offline { Label(Tr.k("surface.needs.none"), systemImage: "checkmark.circle.fill").dui(15).foregroundStyle(BackplaneDesign.dim).padding(.vertical, 8) }
                ForEach(o.asks) { a in
                    VStack(alignment: .leading, spacing: 10) { AskText(a: a); AskButtons(a: a) { if !a.ask.oneTap { dismiss() } } }
                        .padding(14).frame(maxWidth: .infinity, alignment: .leading).background(BackplaneDesign.background, in: RoundedRectangle(cornerRadius: DRadius.card)).overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(BackplaneDesign.line, lineWidth: 1))
                }
                if !o.working.isEmpty {
                    DHeading(text: Tr.k("surface.agents")).padding(.top, 6)
                    ForEach(o.working) { r in
                        HStack(spacing: 8) {
                            Button { dismiss(); DataClient.shared.openPush(thread: r.row.thread, ask: "", hub: r.hub) } label: { ThreadLine(row: r.row).contentShape(Rectangle()) }.buttonStyle(.plain)
                            Button { ending = r } label: { if center.sending[r.row.thread] != nil { ProgressView().controlSize(.small) } else { Text(Tr.t("Stop")) } }
                                .buttonStyle(DButton(danger: true)).disabled(center.sending[r.row.thread] != nil).accessibilityIdentifier("surface.needs.stop")
                                .confirmationDialog(Tr.surface_car_stop_ask(title: center.overview.streamer ? Tr.k("surface.hidden.thread") : r.row.title), isPresented: Binding(get: { ending?.id == r.id }, set: { if !$0 { ending = nil } }), titleVisibility: .visible) {
                                    Button(Tr.t("Stop"), role: .destructive) { Task { await center.stop(r.hub, thread: r.row.thread) } }
                                    Button(Tr.k("surface.stop.keep"), role: .cancel) {}
                                }
                        }.frame(minHeight: 48)
                    }
                }
            }.padding(16)
        }
        .background(BackplaneDesign.panel).navigationTitle(Tr.k("surface.needs")).navigationBarTitleDisplayMode(.inline)
        .toolbar { ToolbarItem(placement: .confirmationAction) { Button(Tr.t("Done")) { dismiss() } } }
        .refreshable { await center.load() }.task { await center.load() }
        .accessibilityIdentifier("surface.needs.page")
    }
}

/// Said wherever a Focus leaves something out, so a short list is not taken for a quiet day.
struct FocusNote: View {
    @State private var center = SurfaceCenter.shared
    var body: some View {
        let n = center.overview.filtered
        Label(Tr.k("surface.focus.filtered") + (n > 0 ? " · " + Tr.surface_focus_left(n: n) : ""), systemImage: "moon.fill")
            .dui(13, weight: .medium).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("surface.focus.filtered")
    }
}

/// The conversation, full height, readable at arm's length.
struct TalkScreen: View {
    @State private var center = SurfaceCenter.shared
    private var v: HandsFree { center.voice }
    private func hide(_ s: String) -> String { center.hides ? "•••" : s }
    private var tint: Color { switch v.phase { case .listening: BackplaneDesign.bad; case .thinking: .purple; case .speaking: BackplaneDesign.accent; case .failed: BackplaneDesign.warn; case .idle: BackplaneDesign.dim } }
    private var word: String {
        switch v.phase {
        case .listening: Tr.k("surface.voice.listening"); case .thinking: Tr.k("surface.voice.thinking"); case .speaking: Tr.k("surface.voice.speaking"); case .failed(let t): t.title; case .idle: Tr.k("surface.voice.idle")
        }
    }
    var body: some View {
        VStack(spacing: 0) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(Tr.k("surface.voice.with")).dui(12).foregroundStyle(BackplaneDesign.dim)
                    Text(v.target.map { hide($0.name) } ?? "Backplane").dui(18, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1)
                }
                Spacer()
                Button { v.stop() } label: { Image(systemName: "xmark").dui(15, weight: .semibold).foregroundStyle(BackplaneDesign.text).frame(width: 44, height: 44).background(BackplaneDesign.raised, in: Circle()) }.buttonStyle(.plain).accessibilityLabel(Tr.t("Close")).accessibilityIdentifier("surface.talk.close")
            }.padding(16)
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        ForEach(v.turns) { t in
                            Text(verbatim: hide(t.you)).dui(17).foregroundStyle(BackplaneDesign.text).padding(12).background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.card)).frame(maxWidth: .infinity, alignment: .trailing)
                            if !t.them.isEmpty { Text(verbatim: t.ask ? t.them : hide(t.them)).dui(17).foregroundStyle(BackplaneDesign.text).frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled) }
                            if t.ask, let a = center.overview.asks.first(where: { $0.ask.thread == v.target?.thread }) { AskButtons(a: a) { if !a.ask.oneTap { v.stop() } } }
                        }
                        if v.phase == .listening, !v.heard.isEmpty { Text(verbatim: hide(v.heard)).dui(22, weight: .medium).foregroundStyle(BackplaneDesign.text).frame(maxWidth: .infinity, alignment: .leading).accessibilityIdentifier("surface.talk.heard") }
                        if case .failed(let t) = v.phase {
                            VStack(alignment: .leading, spacing: 10) {
                                Text(t.text).dui(16).foregroundStyle(BackplaneDesign.text).fixedSize(horizontal: false, vertical: true)
                                if t.settings, let u = URL(string: UIApplication.openSettingsURLString) { Button(Tr.k("surface.voice.settings")) { UIApplication.shared.open(u) }.buttonStyle(DButton(primary: true)) }
                            }.accessibilityIdentifier("surface.talk.problem")
                        }
                        Color.clear.frame(height: 1).id("end")
                    }.padding(.horizontal, 16)
                }.onChange(of: v.turns) { _, _ in withAnimation { proxy.scrollTo("end", anchor: .bottom) } }
            }
            VStack(spacing: 12) {
                Text(word).dui(15, weight: .medium).foregroundStyle(BackplaneDesign.dim).contentTransition(.opacity).accessibilityIdentifier("surface.talk.phase")
                Button { v.press() } label: {
                    ZStack {
                        Circle().fill(tint.opacity(0.18)).frame(width: 112, height: 112).scaleEffect(v.phase == .listening ? 1 + CGFloat(v.level) * 0.35 : 1).animation(.easeOut(duration: 0.12), value: v.level)
                        Circle().fill(tint).frame(width: 84, height: 84)
                        Image(systemName: v.phase == .listening ? "arrow.up" : v.phase == .thinking ? "ellipsis" : v.phase == .speaking ? "hand.tap.fill" : "mic.fill").font(.system(size: 32, weight: .semibold)).foregroundStyle(.white)
                    }
                }.buttonStyle(.plain).disabled(v.phase == .thinking)
                    .accessibilityLabel(v.phase == .listening ? Tr.t("Send") : v.phase == .speaking ? Tr.k("surface.voice.interrupt") : Tr.k("surface.talk")).accessibilityIdentifier("surface.talk.press")
                Text(v.phase == .listening ? Tr.k("surface.voice.hint.send") : v.phase == .speaking ? Tr.k("surface.voice.hint.interrupt") : " ").dui(13).foregroundStyle(BackplaneDesign.faint).multilineTextAlignment(.center)
            }.padding(.vertical, 20).frame(maxWidth: .infinity)
        }.background(BackplaneDesign.background).interactiveDismissDisabled(v.active)
    }
}

/// An alert for another thread, over what is on screen.
struct ToastCard: View {
    let t: SurfaceToast
    @State private var center = SurfaceCenter.shared
    @State private var reply = ""
    @State private var writing = false
    private var hub: String { center.key(of: t.hub) }
    private var on: String? { center.sending[t.ask] }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: t.ask.isEmpty ? "bubble.left.fill" : "hand.raised.fill").foregroundStyle(t.ask.isEmpty ? BackplaneDesign.accent : BackplaneDesign.warn).padding(.top, 2)
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: t.title).dui(14, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1)
                    Text(verbatim: t.quick.isEmpty ? t.body : t.quick).dui(13).foregroundStyle(BackplaneDesign.secondaryText).lineLimit(3)
                }.frame(maxWidth: .infinity, alignment: .leading)
                Button { gone() } label: { Image(systemName: "xmark").dui(12, weight: .semibold).foregroundStyle(BackplaneDesign.dim).frame(width: 36, height: 36) }.buttonStyle(.plain).accessibilityLabel(Tr.t("Close"))
            }.accessibilityElement(children: .contain)
            if let on { HStack(spacing: 8) { ProgressView().controlSize(.small); Text(Tr.k(on == "allow" ? "surface.allowing" : "surface.denying")).dui(13).foregroundStyle(BackplaneDesign.dim) }.frame(minHeight: 44) }
            else if writing {
                HStack(spacing: 8) {
                    TextField(Tr.t("Message"), text: $reply).dui(15).padding(.horizontal, 10).frame(minHeight: 44).dbox().onSubmit(send)
                    Button(Tr.t("Send"), action: send).buttonStyle(DButton(primary: true)).disabled(reply.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            } else {
                FlowRow(spacing: 8) {
                    if t.oneTap { Button(Tr.t("Allow")) { answer(true) }.buttonStyle(DButton(primary: true)) }
                    if t.category.hasPrefix("APPROVAL") { Button(Tr.t("Deny")) { answer(false) }.buttonStyle(DButton()) }
                    if t.category.hasPrefix("THREAD") { Button(Tr.t("Reply")) { writing = true }.buttonStyle(DButton()) }
                    Button(t.ask.isEmpty ? Tr.k("surface.open.thread") : Tr.t("Review")) { gone(); DataClient.shared.openPush(t.target) }.buttonStyle(DButton(primary: !t.oneTap))
                }
            }
            if let p = center.problem[t.ask.isEmpty ? "toast" : t.ask] ?? failed { Label(p, systemImage: "exclamationmark.triangle.fill").dui(12).foregroundStyle(BackplaneDesign.bad) }
        }
        .padding(12).background(.regularMaterial, in: RoundedRectangle(cornerRadius: DRadius.sheet)).overlay(RoundedRectangle(cornerRadius: DRadius.sheet).strokeBorder(BackplaneDesign.line, lineWidth: 1))
        .shadow(color: .black.opacity(0.2), radius: 12, y: 4).padding(.horizontal, 12).padding(.top, 4)
        .transition(.move(edge: .top).combined(with: .opacity))
        .gesture(DragGesture(minimumDistance: 12).onEnded { if $0.translation.height < -20 { gone() } })
        .accessibilityIdentifier("surface.toast")
    }
    @State private var failed: String?
    private func gone() { withAnimation { center.toast = nil } }
    private func answer(_ yes: Bool) { Task { if await center.answer(hub, thread: t.thread, ask: t.ask, yes ? "accept" : "decline", quick: t.quick.isEmpty ? nil : t.quick) { gone() } } }
    private func send() {
        let words = reply.trimmingCharacters(in: .whitespacesAndNewlines); guard !words.isEmpty else { return }
        Task { do { if t.ask.isEmpty { try await SurfaceHubs.send(hub, thread: t.thread, words) } else { try await SurfaceHubs.answer(hub, thread: t.thread, ask: t.ask, words) }; gone() } catch { failed = SurfaceError.text(error) } }
    }
}

/// What the whole app carries: the talk screen, the alert card, the routes from outside, and the picture kept fresh while the app is in front.
struct SurfaceRoot: ViewModifier {
    let client: DataClient
    @Binding var path: NavigationPath
    let route: (URL) -> Void
    @Environment(\.scenePhase) private var phase
    @State private var center = SurfaceCenter.shared
    @State private var needs = false
    @State private var compose: Compose?
    private struct Compose: Identifiable { var id: String }
    /// The list's own news (a state, a count) means the picture moved: read it again now, not at the next beat.
    private var moves: [String] { client.threads.map { "\($0.id)\($0.state)\($0.waiting ?? 0)" } }
    func body(content: Content) -> some View {
        content
            .overlay(alignment: .top) { if let t = center.toast { ToastCard(t: t).id(t.id) } }
            .fullScreenCover(isPresented: Binding(get: { center.voice.open && !CarPlayScene.connected }, set: { if !$0 { center.voice.stop() } })) { TalkScreen().preferredColorScheme(AppSettings.shared.colorScheme).modifier(TextSizeModifier(size: AppSettings.shared.dynamicType)) }
            .sheet(isPresented: $needs) { NavigationStack { NeedsPage() }.dataSheet() }
            .sheet(item: $compose) { c in DataNewThreadSheet(client: client, project: c.id) { path.append($0) } }
            .onChange(of: center.wanted, initial: true) { _, w in if let w { center.wanted = nil; arrive(w) } }
            .onChange(of: phase, initial: true) { _, p in if p != .inactive { center.watch(p == .active) }; if p == .active { Task { await center.readFocus() } } }
            .onChange(of: moves) { _, _ in center.refresh() }
            .onChange(of: client.links) { _, _ in center.share() }
            .onChange(of: client.streamer) { _, _ in center.share(); center.toast = nil }
            .onChange(of: client.hubDisplayName) { _, _ in center.share() }
            .onChange(of: Tr.lang) { _, _ in center.share(); AlertActions.register() }
            .onContinueUserActivity(CSSearchableItemActionType) { a in if let s = a.userInfo?[CSSearchableItemActivityIdentifier] as? String, let u = URL(string: s) { route(u) } }
    }
    /// The project's page, on its own hub: that hub's list may still be on its way.
    private func resume(_ hub: String, _ id: String, _ title: String) {
        if !hub.isEmpty, hub != client.usingKey { var t = PushTarget(); t.hub = hub; client.openPush(t) }
        Task {
            for _ in 0..<40 {
                if let r = client.sections.flatMap(\.rows).first(where: { $0.isProject && $0.id == id }) {
                    var p = NavigationPath(); p.append(DProjectRoute(key: r.key, title: r.title)); path = p; client.focusProjectPaged = true
                    return
                }
                try? await Task.sleep(for: .milliseconds(250))
            }
            path = NavigationPath(); client.focusProject = id
        }
    }
    /// What the last press opened makes room first: one sheet cannot open over another that is on its way out.
    private func arrive(_ r: SurfaceRoute) {
        let busy = needs || compose != nil || center.voice.open
        needs = false; compose = nil
        if center.voice.open { center.voice.stop() }
        guard busy else { go(r); return }
        Task { try? await Task.sleep(for: .milliseconds(650)); go(r) }
    }
    private func go(_ r: SurfaceRoute) {
        switch r {
        case .talk(let hub, let thread): center.talk(hub: hub, thread: thread)
        case .needs: needs = true
        case .widgets: path.append(DPage(name: "widgets"))
        case .compose:
            guard !client.links.isEmpty else { return } // the pairing screen is up, which comes first
            // in the project last worked in when it is on this hub, else a chat of its own
            let last = center.lastProject
            compose = Compose(id: last?.hub == client.usingKey ? last?.id ?? Home.chats : Home.chats)
        case .project(let hub, let id, let title): resume(hub, id, title)
        case .open(let link): if let u = URL(string: link) { if u.scheme == "https" { UIApplication.shared.open(u) } else { route(u) } }
        }
    }
}
