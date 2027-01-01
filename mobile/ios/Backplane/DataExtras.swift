import SwiftUI
import UIKit

// The data/1 additions on the phone (hub features actions, search, models, mentions, bots; native/host/src/data/ext.rs), the same as the Android app's DataExtras.kt:
// thread and project actions, search, the model picker, the mention bar over the composer, bots and rooms. (Written without a Mac to compile on; see docs/mobile-desktop-parity.md.)

/// The actions of a thread as the desktop's row menu offers them. `rename` and `delete` ask through the bindings the caller owns.
struct DataThreadActions: View {
    let client: DataClient
    let thread: DThread
    @Binding var renaming: DThread?
    @Binding var deleting: DThread?
    var body: some View {
        Group {
            Button(streamed(Tr.t(thread.pinned ? "Unpin" : "Pin")), systemImage: thread.pinned ? "pin.slash" : "pin") { Task { await client.threadAct(thread.id, thread.pinned ? "unpin" : "pin") } }
            Button(streamed(Tr.t(thread.settled ? "Unsettle" : "Settle")), systemImage: "checkmark.circle") { Task { await client.threadAct(thread.id, thread.settled ? "unsettle" : "settle") } }
            // no Archive: it is Settle (the hub reads an archive as a settle)
            if !thread.parent.isEmpty { Button(Tr.t("Move to top level"), systemImage: "arrow.up.left") { Task { await client.threadAct(thread.id, "detach") } } }
            // Fork thread, as the desktop's thread tools: a new thread that starts from this one's conversation (feature `fork`); it opens
            if client.has("fork") { Button(Tr.t("Fork thread"), systemImage: "arrow.triangle.branch") { Task { if let t = await client.forkThread(thread.id) { client.linkTarget = DLinkTarget(kind: .thread, id: t) } } }.accessibilityIdentifier("data.thread.fork") }
            // a fork: its work goes back to the thread it forked from (with that thread's next message), and that thread opens, as on the desktop
            if !thread.forkOf.isEmpty { Button(Tr.t("Back to the original"), systemImage: "arrow.uturn.backward") { Task { if await client.backToOriginal(thread.id) { client.linkTarget = DLinkTarget(kind: .thread, id: thread.forkOf) } } }.accessibilityIdentifier("data.thread.back") }
            Button(Tr.t("Rename"), systemImage: "pencil") { renaming = thread }
            Button(Tr.t("Delete…"), systemImage: "trash", role: .destructive) { deleting = thread }
        }
    }
}

/// The alerts for rename and delete, shared by the list and the thread screen.
struct DataThreadDialogs: ViewModifier {
    let client: DataClient
    @Binding var renaming: DThread?
    @Binding var deleting: DThread?
    var deleted: () -> Void = {}
    @State private var title = ""
    func body(content: Content) -> some View {
        content
            .alert(Tr.t("Rename thread"), isPresented: Binding(get: { renaming != nil }, set: { if !$0 { renaming = nil } })) {
                TextField(Tr.t("Title"), text: $title)
                Button(Tr.t("Rename")) { if let t = renaming, !title.trimmingCharacters(in: .whitespaces).isEmpty { Task { await client.threadAct(t.id, "rename", title: title.trimmingCharacters(in: .whitespaces)) } } }
                Button(Tr.t("Cancel"), role: .cancel) {}
            }
            .onChange(of: renaming?.id) { _, _ in title = client.streamer ? "" : (renaming?.title ?? "") }
            .onChange(of: client.streamer) { _, on in if on { title = ""; renaming = nil; deleting = nil } }
            .confirmationDialog(Tr.ios_thread_delete_ask(title: streamed(deleting?.title ?? "")) + (client.deleteClosesTerms ? " " + Tr.t("Terminals open in it are closed too.") : ""), isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }), titleVisibility: .visible) {
                Button(Tr.t("Delete thread"), role: .destructive) { if let t = deleting { Task { await client.threadAct(t.id, "delete", deleted: deleted) } } }
                Button(Tr.t("Keep it"), role: .cancel) {}
            }
    }
}

/// A thread opened at one message (a search hit): it reads older pages until the message is held, scrolls to it and marks it.
struct DThreadAt: Hashable { var id: String; var msg: String }

/// A snippet of what was said with the query's words in bold (ThreadFind.spans).
@MainActor func dSnippet(_ text: String, _ q: String) -> Text {
    var out = Text(verbatim: "")
    for (run, word) in ThreadFind.spans(streamed(text), q) { out = out + (word ? Text(verbatim: run).bold().foregroundColor(BackplaneDesign.accentText) : Text(verbatim: run)) }
    return out
}

/// One "Messages" row of the search: the snippet with the words in bold, who said it, the thread and its project, when.
struct DataMessageHit: View {
    let hit: DHit
    let query: String
    private var place: String {
        let who = hit.role == "user" ? "you said" : "agent said"
        let parts: [String] = [who, hit.title.isEmpty ? "Thread" : hit.title, hit.project, dAgo(hit.at)]
        return parts.filter { !$0.isEmpty }.joined(separator: " · ")
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            dSnippet(hit.text, query).dmono(13).foregroundStyle(BackplaneDesign.text).lineLimit(3).multilineTextAlignment(.leading)
            Text(place).dmono(11).foregroundStyle(BackplaneDesign.faint).lineLimit(1)
        }.padding(.horizontal, 12).padding(.vertical, 6).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
    }
}

/// Search over threads and projects (the hub's `search`), and under them what was said ("Messages": a tap opens the thread at the message).
struct DataSearchResults: View {
    let client: DataClient
    let query: String
    let open: (String) -> Void
    var openAt: (DThreadAt) -> Void = { _ in }
    @State private var result: DSearch?
    @State private var answeredQuery: String?
    var body: some View {
        List {
            if let r = result {
                if answeredQuery == query, r.threads.isEmpty && r.projects.isEmpty && r.messages.isEmpty { Text(Tr.ios_search_none(query: query)).dmono(12).foregroundStyle(BackplaneDesign.dim).padding(12).dataRow() }
                ForEach(r.projects) { p in Label { Text(p.title).dmono(13) } icon: { Image(systemName: "folder").foregroundStyle(BackplaneDesign.ok) }.padding(.horizontal, 12).frame(minHeight: 40).dataRow().accessibilityIdentifier("data.search.project." + p.id) }
                ForEach(r.threads.filter { !$0.history }) { t in Button { open(t.id) } label: { DataThreadRow(thread: t) }.buttonStyle(.plain).dataRow().accessibilityIdentifier("data.search.thread." + t.id) }
                // the old Scratch chats the search found, under their group's name (feature history)
                let old = r.threads.filter(\.history)
                if !old.isEmpty { DHeading(text: Tr.t("Chats with no project")).padding(.leading, 12).padding(.top, 12).padding(.bottom, 4).dataRow().accessibilityIdentifier("data.search.history") }
                ForEach(old) { t in Button { open(t.id) } label: { DataThreadRow(thread: t) }.buttonStyle(.plain).dataRow().accessibilityIdentifier("data.search.thread." + t.id) }
                if !r.messages.isEmpty { DHeading(text: Tr.k("ios.search.messages")).padding(.leading, 12).padding(.top, 12).padding(.bottom, 4).dataRow().accessibilityIdentifier("data.search.messages") }
                ForEach(r.messages) { h in
                    Button { openAt(DThreadAt(id: h.thread, msg: h.msg)) } label: { DataMessageHit(hit: h, query: query) }
                        .buttonStyle(.plain).dataRow().accessibilityIdentifier("data.search.message." + h.thread + "." + h.msg)
                }
            } else { ProgressView().frame(maxWidth: .infinity).dataRow() }
        }
        .listStyle(.plain).scrollContentBackground(.hidden).background(BackplaneDesign.panel)
        .task(id: query) {
            try? await Task.sleep(for: .milliseconds(250))
            guard !Task.isCancelled else { return }
            let requested = query
            let page = await client.search(requested)
            guard ConnectLifecycle.acceptsSearch(requested, current: query, cancelled: Task.isCancelled) else { return }
            answeredQuery = requested
            result = page
        }
    }
}

/// Localized, clean display label for an effort choice (uses `model.level.*` with fallback humanization for new harness levels).
fileprivate func effortChoiceLabel(_ c: DChoice, hasExplicitAuto: Bool) -> String {
    let raw = c.value.isEmpty ? (hasExplicitAuto ? "default" : "auto") : c.value.lowercased()
    let key = "model.level." + raw
    let translated: String
    if raw == "xhigh" && Tr.lang == "en" {
        translated = Tr.k("ios.effort.xhigh")
    } else {
        let looked = Tr.k(key)
        if looked != key {
            translated = looked
        } else {
            let src = c.label.isEmpty ? raw : c.label
            translated = src.replacingOccurrences(of: "_", with: " ").replacingOccurrences(of: "-", with: " ")
        }
    }
    guard let first = translated.first else { return translated }
    return String(first).uppercased() + translated.dropFirst()
}

/// The picker the composer's chip opens: the hub's sections, the one in force marked. On a thread a press is the desktop's own request; before a thread exists it is
/// remembered and sent with `thread.create`. It stays open, so a model and an effort are one visit.
struct DataPickerSheet: View {
    let client: DataClient
    let thread: String?
    @Binding var choice: DNewThreadChoice
    @Environment(\.dismiss) private var dismiss
    @State private var picker: DPicker?
    @State private var error = ""
    @State private var query = ""
    private func load() async { do { picker = try await client.picker(thread: thread, choice); error = "" } catch { self.error = error.localizedDescription } }
    private func press(_ s: DPickerSection, _ c: DChoice) {
        if s.action == "provider" { query = "" }
        Task {
            if let thread { do { try await client.pick(thread, action: s.action, value: c.value) } catch { self.error = error.localizedDescription; return } }
            else { choice.set(s.action, c.value) }
            await load()
        }
    }
    /// The agent whose models are listed, and the star beside one of them: the hub's own favorites, the ones the desktop shows and a hold on the composer's model lists.
    private var provider: String { picker?.sections.first { $0.action == "provider" }?.choices.first { $0.on }?.value ?? "" }
    private func star(_ c: DChoice) -> DStar? {
        guard let stars = picker?.favorites, !provider.isEmpty, !c.value.isEmpty else { return nil }
        let p = provider, on = stars.contains { $0.provider == p && $0.model == c.value }
        return DStar(on: on, id: p + "/" + c.value) {
            Task { do { try await client.star(provider: p, model: c.value, on: !on) } catch { self.error = error.localizedDescription; return }; await load() }
        }
    }
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text(Tr.t("Model & effort")).dui(17, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1).accessibilityIdentifier("data.picker.chip")
                Spacer()
                Button(Tr.t("Done")) { dismiss() }.dui(16, weight: .semibold).foregroundStyle(BackplaneDesign.accent).accessibilityIdentifier("data.picker.done")
            }.padding(.horizontal, 16).frame(height: 52)
            DLine()
            if picker?.sections.contains(where: { $0.action == "model" }) == true {
                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass").font(.system(size: 13)).foregroundStyle(BackplaneDesign.faint)
                    TextField(Tr.k("gpui.search.models"), text: $query)
                        .dmono(14)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .accessibilityIdentifier("data.picker.search")
                    if !query.isEmpty {
                        Button { query = "" } label: {
                            Image(systemName: "xmark.circle.fill").font(.system(size: 14)).foregroundStyle(BackplaneDesign.faint)
                        }.buttonStyle(.plain)
                    }
                }
                .padding(.horizontal, 12).frame(height: 36).dbox()
                .padding(.horizontal, 16).padding(.vertical, 8)
                DLine()
            }
            if !error.isEmpty { Text(Tr.t(error)).dui(13).foregroundStyle(BackplaneDesign.bad).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 16).padding(.vertical, 8).accessibilityIdentifier("data.picker.error") }
            ScrollView {
                // (a plain stack: Model's default and Effort's auto both have the value "", and a lazy stack draws the second blank)
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(picker?.sections ?? []) { s in
                        let visibleChoices = s.action == "model"
                            ? s.choices.filter { Swarm.matchesModelQuery(query, fields: [$0.value, $0.label, $0.note]) }
                            : s.choices
                        DHeading(text: Tr.t(s.title)).padding(.horizontal, 16).padding(.top, 16).padding(.bottom, 6)
                        if s.dial { DSpeedDial(choices: visibleChoices) { c in press(s, c) }.padding(.horizontal, 16).padding(.vertical, 6) }
                        let hasExplicitAuto = s.action == "effort" && visibleChoices.contains { $0.value == "auto" }
                        if s.action == "model" && visibleChoices.isEmpty && !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            Text(Tr.t("Nothing matches")).dui(13).foregroundStyle(BackplaneDesign.faint).padding(.horizontal, 16).padding(.vertical, 8)
                        }
                        ForEach(visibleChoices) { c in
                            let rawLabel = Tr.t(c.label)
                            let split = s.action == "model" ? rawLabel.components(separatedBy: " · ") : [rawLabel]
                            let baseLabel = split.first ?? rawLabel
                            let displayLabel: String = {
                                if s.action == "effort" { return effortChoiceLabel(c, hasExplicitAuto: hasExplicitAuto) }
                                if baseLabel.lowercased() == "default" { return Tr.t("Default") }
                                return baseLabel
                            }()
                            let modelId = s.action == "model" ? (split.count > 1 ? split[1] : (c.value != baseLabel ? c.value : "")) : ""
                            HStack(spacing: 0) {
                            Button { press(s, c) } label: {
                                HStack(spacing: 10) {
                                    if s.action == "provider" { ProviderMark(provider: c.value, size: 18) }
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(displayLabel).dui(17).foregroundStyle(c.ok ? BackplaneDesign.text : BackplaneDesign.faint)
                                        if !modelId.isEmpty { Text(verbatim: streamed(modelId)).dmono(12).foregroundStyle(BackplaneDesign.faint) }
                                        if !c.ok, !c.why.isEmpty { Text(Tr.t(c.why)).dui(12).foregroundStyle(BackplaneDesign.faint) }
                                        if c.ok, !c.note.isEmpty { Text(Tr.t(c.note)).dui(12).foregroundStyle(BackplaneDesign.faint) }
                                        if !c.cost.isEmpty { Text(Tr.t(c.cost)).dui(12).foregroundStyle(BackplaneDesign.faint) }
                                    }
                                    Spacer(minLength: 8)
                                    if c.on { Image(systemName: "checkmark").font(.system(size: 15, weight: .semibold)).foregroundStyle(BackplaneDesign.accent) }
                                }.padding(.horizontal, 16).padding(.vertical, 8).frame(minHeight: 48).contentShape(Rectangle())
                            }
                            .buttonStyle(.plain).disabled(!c.ok).accessibilityAddTraits(c.on ? .isSelected : []).accessibilityIdentifier("data.pick." + s.action + "." + c.value)
                            if s.action == "model" { star(c) }
                            }
                        }
                    }
                }.padding(.bottom, 16)
            }
        }
        .background(BackplaneDesign.panel)
        .presentationDetents([.large]).presentationDragIndicator(.visible).dataSheet()
        .task { await load() }
    }
}

/// A model row's star: one of the favorites, or not.
private struct DStar: View {
    let on: Bool
    let id: String
    let press: () -> Void
    var body: some View {
        Button(action: press) {
            Image(systemName: on ? "star.fill" : "star").font(.system(size: 15)).foregroundStyle(on ? BackplaneDesign.accent : BackplaneDesign.faint)
                .frame(width: 48, height: 48).contentShape(Rectangle())
        }
        .buttonStyle(.plain).accessibilityLabel(Tr.k(on ? "gpui.picker.favorite.remove" : "gpui.picker.favorite.add")).accessibilityIdentifier("data.star." + id)
    }
}

/// The speed dial (issue #1166): a knob with one detent per speed the model takes, as the hub sends them (Normal first). A drag points it at the nearest
/// detent, a tap goes to the next one (back to Normal after the last), a hardware keyboard's arrows step it, and VoiceOver adjusts it; it always rests on a detent.
/// The geometry is the desktop's (native/gpui/src/screens/dial.rs): detents 90° apart within 240°, centred on twelve o'clock.
fileprivate extension Array { subscript(safe i: Int) -> Element? { indices.contains(i) ? self[i] : nil } }
enum DialGeometry {
    static func angles(_ n: Int) -> [Double] {
        if n <= 1 { return n == 1 ? [0] : [] }
        let step = min(240 / Double(n - 1), 90); let from = -step * Double(n - 1) / 2
        return (0..<n).map { from + step * Double($0) }
    }
    static func nearest(_ n: Int, _ deg: Double) -> Int { angles(n).enumerated().min(by: { abs($0.element - deg) < abs($1.element - deg) })?.offset ?? 0 }
    static func angle(_ c: CGPoint, _ p: CGPoint) -> Double { atan2(Double(p.x - c.x), Double(c.y - p.y)) * 180 / .pi }
}
struct DSpeedDial: View {
    let choices: [DChoice]
    let pick: (DChoice) -> Void
    @State private var dragged = false
    private var at: Int { choices.firstIndex(where: { $0.on }) ?? 0 }
    private func go(_ i: Int) { let i = max(0, min(choices.count - 1, i)); if i != at { pick(choices[i]) } }
    var body: some View {
        let n = choices.count, size: CGFloat = 64
        HStack(spacing: 14) {
            Canvas { g, sz in
                let c = CGPoint(x: sz.width / 2, y: sz.height / 2), r = sz.width / 2 - 5
                let pt = { (deg: Double, rr: CGFloat) -> CGPoint in let a = deg * .pi / 180; return CGPoint(x: c.x + rr * CGFloat(sin(a)), y: c.y - rr * CGFloat(cos(a))) }
                g.stroke(Path(ellipseIn: CGRect(x: c.x - r, y: c.y - r, width: 2 * r, height: 2 * r)), with: .color(BackplaneDesign.faint), lineWidth: 1.5)
                for (i, a) in DialGeometry.angles(n).enumerated() {
                    var t = Path(); t.move(to: pt(a, r + 1)); t.addLine(to: pt(a, r + 5))
                    g.stroke(t, with: .color(i == at ? BackplaneDesign.accent : BackplaneDesign.faint), lineWidth: 2)
                }
                let a = DialGeometry.angles(n)[safe: at] ?? 0
                var p = Path(); p.move(to: pt(a, r * 0.2)); p.addLine(to: pt(a, r - 3))
                g.stroke(p, with: .color(BackplaneDesign.accent), style: StrokeStyle(lineWidth: 3, lineCap: .round))
            }
            .frame(width: size, height: size).contentShape(Circle())
            .gesture(DragGesture(minimumDistance: 4).onChanged { v in
                dragged = true
                let c = CGPoint(x: size / 2, y: size / 2)
                if hypot(v.location.x - c.x, v.location.y - c.y) > 6 { go(DialGeometry.nearest(n, DialGeometry.angle(c, v.location))) }
            }.onEnded { _ in dragged = false })
            .onTapGesture { if !dragged { pick(choices[(at + 1) % n]) } }
            .focusable().onKeyPress(keys: [.leftArrow, .rightArrow, .upArrow, .downArrow]) { k in go(at + (k.key == .rightArrow || k.key == .upArrow ? 1 : -1)); return .handled }
            .accessibilityElement().accessibilityLabel(Tr.t("Speed")).accessibilityValue(Tr.t(choices[safe: at]?.label ?? ""))
            .accessibilityAdjustableAction { d in go(at + (d == .increment ? 1 : -1)) }
            .accessibilityIdentifier("data.pick.speed.dial")
            VStack(alignment: .leading, spacing: 2) {
                Text(Tr.t(choices[safe: at]?.label ?? "")).dmono(14, bold: true).foregroundStyle(BackplaneDesign.accent)
                if let c = choices[safe: at], !c.cost.isEmpty { Text(Tr.t(c.cost)).dmono(11).foregroundStyle(BackplaneDesign.faint) }
            }
            Spacer(minLength: 0)
        }
    }
}

extension DMention {
    /// What a pick is known as at once, so its word is a pill as it lands (the hub's own ref replaces it when mentions.resolve answers): nil when the
    /// word put in the draft is not one whole reference word.
    var picked: DWordRef? {
        let w = written, kind = DWordRef.kind(sigil: sigil)
        guard !kind.isEmpty, let t = SkillPills.pillTokens(w).first, t.word == w else { return nil }
        if kind == "skill" { return DWordRef(word: w, kind: kind, label: label, name: label, state: "ok", desc: detail) }
        // a model's row names it in `detail` ("Opus · claude-opus": its first part; `label` is the word's `provider/model`); a model and a machine have no id to open
        let model = detail.components(separatedBy: " · ").first.map { $0.trimmingCharacters(in: .whitespaces) } ?? ""
        return DWordRef(word: w, kind: kind, id: kind == "model" || kind == "machine" ? "" : mid, label: kind == "model" && !model.isEmpty ? model : label)
    }
}

/// The word being typed begins with @ > % # & $ and the hub offers matches: one tap puts it in the draft.
struct DataMentionBar: View {
    let client: DataClient
    let text: String
    let selection: NSRange?
    var thread = ""   // the thread the draft is for: its `$skill` words are its project's and its agent's
    let dismiss: () -> Void
    /// The draft with the picked word in it, the caret's place after that word (UTF-16), and the row picked.
    let pick: (String, Int, DMention) -> Void
    private struct Anchor: Hashable {
        let thread: String
        let offset: Int
        let sigil: String
    }
    @State private var items: [DMention] = []
    @State private var resultAnchor: Anchor?
    private var anchor: Anchor? {
        tail.map { Anchor(thread: thread, offset: $0.range.lowerBound.utf16Offset(in: text), sigil: $0.sigil) }
    }
    private var tail: MentionToken? {
        MentionToken.at(text, selection ?? NSRange(location: text.utf16.count, length: 0))
    }
    private func sigilIcon(_ s: String) -> String {
        switch s {
        case "@": "person.circle"
        case "%": "folder"
        case ">": "bubble.left"
        case "#": "number"
        case "&": "cpu"
        case "$": "sparkles"
        case "~": "desktopcomputer"
        default: "at"
        }
    }
    var body: some View {
        VStack(spacing: 0) {
            if client.has("mentions"), let t = tail, resultAnchor == anchor, !items.isEmpty {
                DLine()
                HStack(alignment: .top, spacing: 0) {
                    ScrollView { VStack(spacing: 0) { ForEach(items) { m in
                        Button {
                            let completed = t.completing(text, with: m.written)
                            pick(completed.text, completed.caret, m)
                        } label: {
                            HStack(spacing: 10) {
                                Image(systemName: sigilIcon(m.sigil)).font(.system(size: 14)).foregroundStyle(BackplaneDesign.accent).frame(width: 20)
                                if m.sigil == "~", let online = m.online {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(m.written).dui(15, weight: .medium).foregroundStyle(BackplaneDesign.text).lineLimit(1)
                                        Text(m.detail).dui(12).foregroundStyle(BackplaneDesign.dim).lineLimit(1)
                                    }
                                    Spacer(minLength: 8)
                                    Text(m.local ? Tr.t("Local") : (online ? Tr.t("Online") : Tr.t("Offline")))
                                        .dui(12).foregroundStyle(online ? BackplaneDesign.ok : BackplaneDesign.dim).fixedSize()
                                } else {
                                    Text(m.label.hasPrefix(m.sigil) ? m.label : m.sigil + m.label).dui(15, weight: .medium).foregroundStyle(BackplaneDesign.text).lineLimit(1)
                                    Spacer(minLength: 8)
                                    Text(Tr.t(m.detail)).dui(12).foregroundStyle(BackplaneDesign.faint).lineLimit(1)
                                }
                            }.padding(.horizontal, 14).frame(minHeight: 44).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("data.mention." + m.written)
                        DLine()
                    } } }.frame(height: CGFloat(min(items.count, 4)) * 45)
                    Button(action: dismiss) {
                        Image(systemName: "xmark").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel(Tr.t("Close"))
                    .accessibilityIdentifier("data.mentions.dismiss")
                }
            } else {
                Color.clear.frame(height: 0)
            }
        }
        .background(BackplaneDesign.panel)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("data.mentions")
        .task(id: "\(thread)|\(selection?.location ?? -1)|\(client.has("mentions"))|\(text)|\(tail?.sigil ?? "")|\(tail?.query ?? "")") {
            guard client.has("mentions"), let t = tail, let anchor else { items = []; resultAnchor = nil; return }
            let matches = await client.mentions(t.query, kind: t.sigil, thread: thread, before: String(text[..<t.range.lowerBound]))
            if !Task.isCancelled { items = matches; resultAnchor = anchor }
        }
    }
}

/// A room: its posts (read again every few seconds) and a composer.
struct DataRoomView: View {
    let client: DataClient
    let room: DRoom
    @Environment(\.scenePhase) private var phase
    @State private var posts: [DPost] = []
    @State private var selecting: String?   // Select text, pressed on this post
    @State private var deleting: DPost?   // Delete post (feature `delete`), pressed: its confirm is up
    private func selects(_ id: String) -> Binding<Bool> { Binding(get: { selecting == id }, set: { if $0 { selecting = id } else if selecting == id { selecting = nil } }) }
    private var refresh: RoomRefresh? {
        RoomRefresh.token(
            room: room.id,
            active: phase == .active,
            online: client.conn == .online,
            connection: client.connection,
            revision: client.roomPostsMoved
        )
    }
    var body: some View {
        VStack(spacing: 0) {
            ChatFeed(items: posts, tag: "room") {
                LazyVStack(alignment: .leading, spacing: 10) {
                    ForEach(posts) { p in
                        Group {
                            if Swarm.isRoomPostMine(p.from) {
                                HStack {
                                    Spacer(minLength: 32)
                                    VStack(alignment: .trailing, spacing: 3) {
                                        DataMarkdown(text: p.text, entry: p.id, images: p.images, copy: Copyable.list(p.copy, hubHasCopy: client.has("copy")), allowRelativePaths: false, fillWidth: false, links: p.links, selecting: selects(p.id))
                                            .padding(.horizontal, 10).padding(.vertical, 8)
                                            .dbox(fill: BackplaneDesign.raised, radius: DRadius.card)
                                        if p.at > 0 { Text(dAgo(Swarm.ms(p.at))).dmono(10).foregroundStyle(BackplaneDesign.faint).dChromeCap() }
                                    }
                                }
                            } else {
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: 6) {
                                        Text(p.from).dmono(11, bold: true).foregroundStyle(BackplaneDesign.accent)
                                        Spacer(minLength: 0)
                                        if p.at > 0 { Text(dAgo(Swarm.ms(p.at))).dmono(10).foregroundStyle(BackplaneDesign.faint) }
                                    }
                                    DataMarkdown(text: p.text, entry: p.id, images: p.images, copy: Copyable.list(p.copy, hubHasCopy: client.has("copy")), allowRelativePaths: false, links: p.links, selecting: selects(p.id))
                                }.frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }.contentShape(Rectangle())
                        // long-press: Copy, Select text, and Delete on the person's and the bots' posts of this hub's rooms
                        .contextMenu { if selecting != p.id {
                            if !p.text.isEmpty { Button(Tr.t("Copy"), systemImage: "doc.on.doc") { UIPasteboard.general.string = p.text }; DSelectButton(on: selects(p.id)) }
                            if client.has("delete"), MessageDelete.post(room: room.id, id: p.id, from: p.from) { Button(Tr.t("Delete"), systemImage: "trash", role: .destructive) { deleting = p }.accessibilityIdentifier("data.room.post.delete") }
                        } }
                        .accessibilityElement(children: .contain).accessibilityIdentifier("data.room.post")
                    }
                }.padding()
            }.id(room.id)
            DLine()
            RoomComposer(client: client, room: room.id, hint: Tr.ios_room_post_to(room: room.name), tag: "room") { post in
                try await client.roomPost(room.id, post)
            }.id(room.id)
        }
        .background(BackplaneDesign.background)
        .dataBar("#" + room.name)
        // the room's own shell (`room:<id>`: home, or a swarm's project folder), for Run in terminal and the bar's Terminal
        .environment(\.runInTerminal, dRunIn(client, chat: ChatTerm.key(room: room.id), title: "#" + room.name))
        .toolbar { ToolbarItem(placement: .topBarTrailing) { DChatTermButton(client: client, chat: ChatTerm.key(room: room.id), title: "#" + room.name) } }
        // Resume immediately on foreground, reconnect, send or delete. Keep the last page
        // while offline and never let an older response overwrite a more recent refresh.
        .task(id: refresh) { [refresh] in
            guard let refresh else { return }
            while !Task.isCancelled {
                let outcome = await client.roomPosts(refresh.room)
                guard !Task.isCancelled, refresh == self.refresh else { return }
                posts = RoomRefresh.apply(existing: posts, outcome: outcome, started: refresh, current: self.refresh)
                if case .posts(let page) = outcome { client.roomPosting(refresh.room).seen(page.map(\.id)) }
                if case .deleted = outcome { return }
                try? await Task.sleep(for: .seconds(2.5))
            }
        }
        .onChange(of: room.id) { _, _ in posts = []; deleting = nil }
        .confirmationDialog(Tr.t("Delete this post?"), isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }), titleVisibility: .visible, presenting: deleting) { p in
            Button(Tr.t("Delete"), role: .destructive) { Task { await client.roomPostDelete(room.id, p.id) } }.accessibilityIdentifier("data.room.post.delete.yes")
            Button(Tr.t("Cancel"), role: .cancel) {}
        } message: { _ in Text(Tr.t("It is removed from this conversation on every device. An agent that already read it still remembers it.")) }
    }
}


/// A project's badge: the hub's tints and icons (`badge.list`); a press is `project.act color|icon|pick`.
struct DataBadgeSheet: View {
    let client: DataClient
    let project: DProject
    @State private var list: DBadgeList?
    /// why the hub did not take the last press
    @State private var refused = ""
    @Environment(\.dismiss) private var dismiss
    private func press(_ action: String, value: String = "") {
        refused = ""
        Task { await client.projectAct(project.id, action, value: value) { refused = $0 } }
    }
    var body: some View {
        NavigationStack {
            Form {
                if !refused.isEmpty { Section { Text(streamed(Tr.t(refused))).dui(13).foregroundStyle(BackplaneDesign.bad).accessibilityIdentifier("badge.refused") } }
                if let l = list {
                    Section(Tr.t("Colour")) {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 40))], spacing: 12) {
                            ForEach(l.colors, id: \.name) { t in
                                Button { press("color", value: t.name) } label: {
                                    Rectangle().fill(Color(css: t.css) ?? .gray).frame(width: 32, height: 32)
                                        .overlay(Rectangle().stroke(t.css.caseInsensitiveCompare(project.css) == .orderedSame ? Color.primary : .clear, lineWidth: 2))
                                }.buttonStyle(.plain).accessibilityIdentifier("badge.color." + t.name)
                            }
                        }
                    }
                    Section(Tr.t("Icon")) {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 40))], spacing: 12) {
                            ForEach(l.icons, id: \.self) { n in
                                Button { press("icon", value: n) } label: {
                                    Image(systemName: dataBadgeSymbol(n)).frame(width: 32, height: 32)
                                        .overlay(Rectangle().stroke(n == project.icon ? Color.primary : .clear, lineWidth: 2))
                                }.buttonStyle(.plain).accessibilityIdentifier("badge.icon." + n)
                            }
                        }
                    }
                    // Pick again: the hub's model chooses the icon anew (the person's choice is cleared)
                    Section { Button(Tr.t("Pick again")) { press("pick") }.accessibilityIdentifier("badge.again") }
                } else { ProgressView() }
            }
            .navigationTitle(streamed(project.title)).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(Tr.t("Done")) { dismiss() } } }
        }
        .task { list = await client.badgeList() }
    }
}

extension Color {
    /// "#rrggbb" as a colour; nil for anything else.
    init?(css: String) {
        guard css.hasPrefix("#"), css.count == 7, let v = UInt32(css.dropFirst(), radix: 16) else { return nil }
        self.init(red: Double((v >> 16) & 255) / 255, green: Double((v >> 8) & 255) / 255, blue: Double(v & 255) / 255)
    }
}

/// "Search in thread" (the thread's menu): what was said here with every word typed, newest first (the hub's `search` with `thread`); a tap goes to the message.
struct DataFindInThread: View {
    let client: DataClient
    let thread: String
    let go: (String) -> Void
    @State private var q = ""
    @State private var hits: [DHit]?
    @State private var answeredQuery: String?
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 0) {
                TextField(Tr.t("Words said in this thread"), text: $q).dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled()
                    .padding(.horizontal, 10).frame(height: 40).dbox().padding(12).accessibilityIdentifier("data.find.field")
                if let h = hits {
                    if answeredQuery == q, h.isEmpty { Text(Tr.ios_find_none(query: q.trimmingCharacters(in: .whitespaces))).dmono(12).foregroundStyle(BackplaneDesign.dim).padding(14) }
                    List(h) { x in
                        Button { go(x.msg) } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(Tr.t(x.role == "user" ? "you" : "agent") + " · " + dAgo(x.at)).dmono(11).foregroundStyle(BackplaneDesign.faint)
                                Text(x.text).dmono(13).foregroundStyle(BackplaneDesign.text).lineLimit(3)
                            }
                        }.buttonStyle(.plain).accessibilityIdentifier("data.find.hit")
                    }.listStyle(.plain)
                }
                Spacer(minLength: 0)
            }
            .background(BackplaneDesign.background)
            .navigationTitle(Tr.t("Search in thread")).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(Tr.t("Done")) { dismiss() } } }
            .task(id: q) {
                let requested = q, w = q.trimmingCharacters(in: .whitespaces)
                if w.isEmpty { hits = nil; return }
                try? await Task.sleep(for: .milliseconds(250)); if Task.isCancelled { return }
                let page = await client.searchIn(thread, w)
                guard ConnectLifecycle.acceptsSearch(requested, current: q, cancelled: Task.isCancelled) else { return }
                answeredQuery = requested
                hits = page
            }
        }
    }
}

/// The camera, for a photo to attach (Attach, Take a photo): the system's own capture screen; `done` gets the photo as JPEG, or nil when cancelled.
struct DCamera: UIViewControllerRepresentable {
    let done: (Data?) -> Void
    func makeUIViewController(context: Context) -> UIImagePickerController {
        let p = UIImagePickerController(); p.sourceType = .camera; p.delegate = context.coordinator; return p
    }
    func updateUIViewController(_ c: UIImagePickerController, context: Context) {}
    func makeCoordinator() -> Coordinator { Coordinator(done) }
    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let done: (Data?) -> Void
        init(_ done: @escaping (Data?) -> Void) { self.done = done }
        func imagePickerController(_ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            done((info[.originalImage] as? UIImage)?.jpegData(compressionQuality: 0.85))
        }
        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) { done(nil) }
    }
}

struct CommandBar: View {
    let menu: CommandMenu
    let selected: Int
    let pick: (Int) -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if !menu.items.isEmpty {
                ScrollViewReader { reader in
                    ScrollView {
                        VStack(spacing: 0) {
                            ForEach(menu.items.indices, id: \.self) { i in
                                let row = menu.items[i]
                                Button { pick(i) } label: {
                                    HStack {
                                        Text(row.label).dmono(13).foregroundStyle(i == selected ? BackplaneDesign.accent : BackplaneDesign.text)
                                        Spacer()
                                        Text(row.desc).dui(12).foregroundStyle(BackplaneDesign.faint)
                                    }.lineLimit(1).frame(height: 44).contentShape(Rectangle())
                                }.buttonStyle(.plain).id(i)
                            }
                        }
                    }.frame(height: CGFloat(min(4, menu.items.count)) * 44)
                    .onChange(of: selected) { _, i in reader.scrollTo(i) }
                }
            }
            if menu.showError == true, let error = menu.error {
                Text(error).dui(12).foregroundStyle(.red)
            } else if !menu.hint.isEmpty {
                let first = menu.hint.prefix { $0 != ">" && $0 != "]" }.count + 1
                HStack(spacing: 0) {
                    Text(String(menu.hint.prefix(first))).dmono(12).foregroundStyle(BackplaneDesign.accent)
                    Text(String(menu.hint.dropFirst(first))).dmono(12).foregroundStyle(BackplaneDesign.faint)
                }
            }
        }.padding(.horizontal, 14).frame(maxWidth: .infinity, alignment: .leading)
    }
}
