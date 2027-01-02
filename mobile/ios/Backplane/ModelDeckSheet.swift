import SwiftUI

// The full model picker, for a thumb: a wheel of agents on top, each agent's models as tiles on its own page under it, and the dock, where effort is a ramp
// to slide along and the model in force stands beside the one that would take its place. Everything here is a draft until Set; putting the sheet away
// any other way changes nothing. A star is kept at once and never moves the draft or the thread. The rules are ModelDeck's.

struct DataPickerSheet: View {
    let client: DataClient
    /// nil: a thread that does not exist yet; Set then fills `choice`.
    let thread: String?
    @Binding var choice: DNewThreadChoice
    /// The page to open on; "" the agent in force.
    var start = ""
    @Environment(\.dismiss) private var dismiss
    @Environment(\.accessibilityReduceMotion) private var still
    @State private var deck: ModelDeck?
    /// What the person put together; nil until something is chosen.
    @State private var draft: DeckPick?
    @State private var page = ""
    @State private var error = ""
    @State private var busy = false
    @State private var searching = false
    @State private var query = ""
    @FocusState private var typing: Bool

    static let stars = "*", more = "+"
    private var row: DThread? { thread.flatMap { id in client.threads.first { $0.id == id } } }
    private var pick: DeckPick { draft ?? deck?.now ?? DeckPick() }
    private func pages(_ d: ModelDeck) -> [String] {
        (d.stars == nil ? [] : [Self.stars]) + d.agents.map(\.id) + (d.approvals.isEmpty && d.accounts.isEmpty ? [] : [Self.more])
    }

    private func load() async {
        do {
            let d = try await client.modelDeck(thread: thread, choice)
            var next = d
            // what an older hub listed for the other agents stays
            for a in deck?.agents ?? [] where a.listed { if next.agent(a.id)?.listed == false, let was = deck { next.add(a.id, from: was) } }
            deck = next; error = ""
            if page.isEmpty { page = pages(d).contains(start) ? start : d.now.provider }
        } catch { self.error = error.localizedDescription }
    }
    private func more(_ id: String) async {
        guard let a = deck?.agent(id), !a.listed else { return }
        var c = choice; c.set("provider", id)
        do { let d = try await client.modelDeck(thread: thread, c); deck?.add(id, from: d) } catch { self.error = error.localizedDescription }
    }
    private func choose(_ m: DeckModel) {
        guard m.ok else { return }
        var p = pick
        p.provider = m.provider; p.model = m.value
        if p != pick { Haptics.impact(.light) }
        change(p); typing = false
    }
    private func change(_ p: DeckPick) {
        error = ""
        withAnimation(still ? nil : .snappy(duration: 0.25)) { draft = p }
    }
    private func star(_ m: DeckModel) {
        guard let d = deck else { return }
        let on = !d.starred(m)
        deck?.star(m, on); Haptics.impact(.light)
        Task {
            do { try await client.star(provider: m.provider, model: m.value, on: on); error = "" } catch { self.error = error.localizedDescription }
            if let now = try? await client.modelDeck(thread: thread, choice) { deck?.takeStars(now) }
        }
    }
    private func set() {
        guard let d = deck, d.changed(pick), !busy else { return }
        let to = d.settled(pick)
        guard let thread else { choice = d.choice(choice, to); Haptics.success(); dismiss(); return }
        busy = true; error = ""
        Task {
            defer { busy = false }
            do { try await client.setModel(thread, d, to); Haptics.success(); dismiss() } catch { self.error = error.localizedDescription; await reread() }
        }
    }
    /// After a refusal: what the thread is on now, the words of the refusal kept.
    private func reread() async { let said = error; await load(); error = said }

    @ViewBuilder private func models(_ d: ModelDeck) -> some View {
        if searching {
            DeckResults(deck: d, pick: d.settled(pick), query: query, choose: choose, star: star)
        } else {
            VStack(spacing: 0) {
                DeckWheel(deck: d, pages: pages(d), pick: pick, page: $page)
                TabView(selection: $page) {
                    ForEach(pages(d), id: \.self) { p in
                        DeckPage(page: p, deck: d, pick: d.settled(pick), choose: choose, star: star, change: change).tag(p).task { await more(p) }
                    }
                }.tabViewStyle(.page(indexDisplayMode: .never))
            }
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            DeckHead(searching: $searching, query: $query, typing: $typing, held: busy, cancel: { dismiss() })
            if let d = deck {
                // lying on its side there is width to spare and no height: the dock stands beside the models
                GeometryReader { geo in
                    let beside = geo.size.width >= 560 && geo.size.width > geo.size.height
                    let layout = beside ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
                    layout {
                        models(d)
                        DeckDock(deck: d, pick: pick, running: row?.state == "working", busy: busy, error: error, slim: searching && typing && !beside, beside: beside, low: geo.size.height < 400, change: change, set: set)
                            .frame(width: beside ? min(300, geo.size.width * 0.4) : nil)
                    }
                }
            } else if error.isEmpty { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) } else {
                Text(Tr.t(error)).dui(14).foregroundStyle(BackplaneDesign.bad).padding(24).frame(maxWidth: .infinity, maxHeight: .infinity).accessibilityIdentifier("data.picker.error")
            }
        }
        .background(BackplaneDesign.panel)
        .presentationDetents([.large]).presentationDragIndicator(.visible).dataSheet()
        .interactiveDismissDisabled(busy)
        // (another client may move the thread while the sheet is open: what is "now" follows, the draft stays)
        .task(id: [row?.provider ?? "", row?.chip ?? ""]) { await load() }
        #if DEBUG
        .task { await Self.rehearse(client, pages: { page = $0 }, draft: { var p = $0; p.runtime = deck?.now.runtime ?? ""; draft = p }) }
        #endif
    }
    #if DEBUG
    /// BACKPLANE_DECK="<page>[,<provider>/<model>/<effort>]": a page and a draft to look at without hands.
    private static func rehearse(_ client: DataClient, pages: (String) -> Void, draft: (DeckPick) -> Void) async {
        guard let ask = ProcessInfo.processInfo.environment["BACKPLANE_DECK"], !ask.isEmpty else { return }
        try? await Task.sleep(for: .seconds(2))
        let parts = ask.split(separator: ",").map(String.init)
        pages(parts[0])
        if parts.count > 1 { let p = parts[1].split(separator: "/", omittingEmptySubsequences: false).map(String.init); if p.count > 2 { draft(DeckPick(provider: p[0], model: p[1], effort: p[2])) } }
    }
    #endif
}

extension ModelDeck {
    /// A new thread's choice with a draft set: what was not touched stays the hub's to settle.
    func choice(_ was: DNewThreadChoice, _ to: DeckPick) -> DNewThreadChoice {
        var c = was
        let n = settled(now), t = settled(to), other = t.key != n.key
        if other { c.provider = t.provider; c.model = t.model }
        if other || t.effort != n.effort { c.effort = t.effort }
        if other || t.speed != n.speed { c.speed = t.speed }
        if t.runtime != n.runtime { c.runtime = t.runtime }
        return c
    }
}

// MARK: words
enum DeckWords {
    static func name(_ m: DeckModel) -> String { m.value.isEmpty || m.name.isEmpty ? Tr.t("Default") : m.name }
    /// "High"; the words of `model.level.*`, a new level's own.
    static func level(_ value: String, _ label: String = "") -> String {
        let raw = value.isEmpty ? "auto" : value.lowercased()
        let key = raw == "xhigh" && Tr.lang == "en" ? "ios.effort.xhigh" : "model.level." + raw
        let looked = Tr.k(key)
        let word = looked != key ? looked : (label.isEmpty ? raw : label).replacingOccurrences(of: "_", with: " ").replacingOccurrences(of: "-", with: " ")
        return word.prefix(1).uppercased() + word.dropFirst()
    }
    static func agent(_ id: String) -> String {
        switch id {
        case "claude": "Claude"
        case "codex": "Codex"
        case "grok": "Grok"
        case "muse": "Muse"
        case "antigravity": "Antigravity"
        case "opencode": "OpenCode"
        case "pi": "Pi"
        case "omp": "Oh My Pi"
        case "deepseek": "DeepSeek"
        default: id
        }
    }
    /// The hub's reason in the page's language, begun as a sentence.
    static func sentence(_ why: String) -> String { let w = Tr.t(why); return w.prefix(1).uppercased() + w.dropFirst() }
    /// What goes with a model: "High · Fast".
    static func rest(_ d: ModelDeck, _ p: DeckPick) -> String {
        guard let m = d.model(p) else { return "" }
        var out: [String] = []
        if let e = m.efforts.first(where: { $0.value == p.effort }) { out.append(level(e.value, e.label)) }
        if !p.speed.isEmpty, let s = m.speeds.first(where: { $0.value == p.speed }) { out.append(Tr.t(s.label)) }
        return out.joined(separator: " · ")
    }
    static func title(_ d: ModelDeck, _ p: DeckPick) -> String { d.model(p).map(name) ?? (p.model.isEmpty ? Tr.t("Default") : p.model) }
}

// MARK: head
private struct DeckHead: View {
    @Binding var searching: Bool
    @Binding var query: String
    var typing: FocusState<Bool>.Binding
    /// Set is on its way: nothing closes the sheet, as a message written then could run before the approval level chosen with it.
    let held: Bool
    let cancel: () -> Void
    var body: some View {
        HStack(spacing: 8) {
            if searching {
                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass").font(.system(size: 14)).foregroundStyle(BackplaneDesign.faint)
                    TextField(Tr.k("gpui.search.models"), text: $query).dui(16).focused(typing)
                        .textInputAutocapitalization(.never).autocorrectionDisabled().submitLabel(.done).accessibilityIdentifier("data.picker.search")
                }.padding(.horizontal, 12).frame(minHeight: 40).dbox()
                Button { searching = false; query = ""; typing.wrappedValue = false } label: { icon("xmark") }
                    .accessibilityLabel(Tr.t("Close")).accessibilityIdentifier("data.picker.search.close")
            } else {
                Button(action: cancel) { Text(Tr.t("Cancel")).dui(16).foregroundStyle(BackplaneDesign.accent).frame(minHeight: 44).contentShape(Rectangle()) }
                    .disabled(held).opacity(held ? 0.4 : 1).accessibilityIdentifier("data.picker.cancel")
                Spacer()
                Button { searching = true; typing.wrappedValue = true } label: { icon("magnifyingglass") }
                    .accessibilityLabel(Tr.k("gpui.search.models")).accessibilityIdentifier("data.picker.find")
            }
        }
        .buttonStyle(.plain).padding(.leading, 16).padding(.trailing, 6).padding(.top, 8).frame(minHeight: 52)
        .overlay { if !searching { Text(Tr.k("model.deck.title")).dui(16, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1).padding(.top, 8).allowsHitTesting(false).accessibilityAddTraits(.isHeader).accessibilityIdentifier("data.picker.chip") } }
        .dChromeCap()
    }
    private func icon(_ name: String) -> some View { Image(systemName: name).font(.system(size: 17, weight: .medium)).foregroundStyle(BackplaneDesign.text).frame(width: 44, height: 44).contentShape(Rectangle()) }
}

// MARK: the wheel
/// The agents on a curve, the one in the middle the page that is open. It turns under a finger, a tap brings one to the middle, and a page turned below turns it.
private struct DeckWheel: View {
    let deck: ModelDeck
    let pages: [String]
    let pick: DeckPick
    @Binding var page: String
    @Environment(\.accessibilityReduceMotion) private var still
    @State private var at: String?
    private static let item: CGFloat = 72

    var body: some View {
        GeometryReader { geo in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 0) {
                    ForEach(pages, id: \.self) { p in
                        Button { go(p) } label: { disc(p) }
                            .buttonStyle(.plain).frame(width: Self.item)
                            .visualEffect { c, g in
                                let d = (g.frame(in: .scrollView).midX - (g.bounds(of: .scrollView)?.width ?? 0) / 2) / Self.item, far = min(abs(d), 4)
                                return c.scaleEffect(1 - min(far, 1) * 0.26).offset(y: far * far * 1.6).opacity(1 - max(0, far - 1.5) * 0.12)
                            }
                            .accessibilityLabel(streamed(word(p))).accessibilityAddTraits(p == page ? .isSelected : []).accessibilityIdentifier("data.deck." + p)
                    }
                }.scrollTargetLayout()
            }
            .contentMargins(.horizontal, max(0, (geo.size.width - Self.item) / 2), for: .scrollContent)
            .scrollTargetBehavior(.viewAligned).scrollPosition(id: $at, anchor: .center)
        }
        .frame(height: 72)
        .onAppear { at = page }
        .onChange(of: page) { if at != page { withAnimation(still ? nil : .snappy(duration: 0.3)) { at = page } } }
        // the page follows when the wheel rests on one, not at every one it turns past
        .task(id: at) { guard let at, at != page else { return }; try? await Task.sleep(for: .milliseconds(140)); if !Task.isCancelled { go(at) } }
        .sensoryFeedback(trigger: at) { old, _ in old != nil && Haptics.on ? .selection : nil }
    }
    private func go(_ p: String) { guard p != page else { return }; if still { page = p } else { withAnimation(.snappy(duration: 0.3)) { page = p } } }

    private func disc(_ p: String) -> some View {
        let ok = deck.agent(p)?.ok ?? true, here = p == page
        return ZStack {
            Circle().fill(DeckLook.tint(p).opacity(ok ? (here ? 0.2 : 0.1) : 0.05))
            Circle().strokeBorder(here ? DeckLook.tint(p) : .clear, lineWidth: 2)
            switch p {
            case DataPickerSheet.stars: Image(systemName: "star.fill").font(.system(size: 22)).foregroundStyle(BackplaneDesign.accent)
            case DataPickerSheet.more: Image(systemName: "lock.shield").font(.system(size: 22)).foregroundStyle(BackplaneDesign.dim)
            default: ProviderMark(provider: p, size: 28).opacity(ok ? 1 : 0.35)
            }
        }
        .frame(width: 58, height: 58)
        // the agent the thread is on, and the one the draft is on, wherever the wheel stands
        .overlay(alignment: .topTrailing) {
            if p == pick.provider && pick.provider != deck.now.provider { dot(BackplaneDesign.accent) } else if p == deck.now.provider { dot(BackplaneDesign.ok) }
        }
        .frame(width: Self.item, height: 66).contentShape(Rectangle())
    }
    private func dot(_ c: Color) -> some View { Circle().fill(c).frame(width: 12, height: 12).overlay(Circle().strokeBorder(BackplaneDesign.panel, lineWidth: 2)).offset(x: -1, y: 1) }
    private func word(_ p: String) -> String {
        switch p {
        case DataPickerSheet.stars: return Tr.k("gpui.picker.favorites")
        case DataPickerSheet.more: return Tr.k("native.thread.permissions")
        default:
            var w = [DeckWords.agent(p)]
            if let a = deck.agent(p), !a.ok { w.append(Tr.t(a.why)) }
            if p == deck.now.provider { w.append(Tr.k("model.deck.now")) }
            if p == pick.provider, p != deck.now.provider { w.append(Tr.k("model.deck.next")) }
            return w.joined(separator: ", ")
        }
    }
}

enum DeckLook {
    static func tint(_ agent: String) -> Color { ProviderMarks.spec(agent).map { ProviderMarks.swiftColor($0.color) } ?? BackplaneDesign.accent }
}

// MARK: pages
private struct DeckPage: View {
    let page: String
    let deck: ModelDeck
    let pick: DeckPick
    let choose: (DeckModel) -> Void, star: (DeckModel) -> Void, change: (DeckPick) -> Void
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                switch page {
                case DataPickerSheet.stars: favorites
                case DataPickerSheet.more: DeckMore(deck: deck, pick: pick, change: change)
                default: if let a = deck.agent(page) { agent(a) }
                }
            }.padding(.horizontal, 16).padding(.top, 4).padding(.bottom, 20)
        }
        .background(alignment: .topTrailing) {
            // the agent's mark behind its models, large and faint: where you are, without reading
            if deck.agent(page) != nil { ProviderMark(provider: page, size: 132).opacity(0.1).padding(.trailing, 14).allowsHitTesting(false) }
        }
        .clipped()
        .accessibilityElement(children: .contain).accessibilityIdentifier("data.deck.page." + page)
    }
    private func head(_ title: String, _ sub: String) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(streamed(title)).dui(24, weight: .bold).foregroundStyle(BackplaneDesign.text).accessibilityAddTraits(.isHeader)
            if !sub.isEmpty { Text(streamed(sub)).dui(12).foregroundStyle(BackplaneDesign.dim) }
        }
    }
    @ViewBuilder private func agent(_ a: DeckAgent) -> some View {
        head(DeckWords.agent(a.id), !a.ok ? "" : !a.update.isEmpty ? Tr.t(a.update) : a.models.isEmpty ? "" : Tr.model_deck_count(n: a.models.filter { !$0.value.isEmpty }.count))
        if !a.ok {
            HStack(spacing: 10) {
                Image(systemName: "arrow.down.circle.dotted").font(.system(size: 22)).foregroundStyle(BackplaneDesign.faint)
                Text(DeckWords.sentence(a.why)).dui(14).foregroundStyle(BackplaneDesign.dim)
            }.padding(14).frame(maxWidth: .infinity, alignment: .leading).dbox(fill: BackplaneDesign.view, radius: DRadius.card).accessibilityElement(children: .combine).accessibilityIdentifier("data.deck.missing")
        } else if !a.listed { ProgressView().frame(maxWidth: .infinity, minHeight: 80) } else {
            // the agent's own default, whole width; the models it names, side by side
            ForEach(a.models.filter { $0.value.isEmpty }) { m in tile(m) }
            DeckGrid { ForEach(a.models.filter { !$0.value.isEmpty }) { m in tile(m) } }
        }
    }
    @ViewBuilder private var favorites: some View {
        head(Tr.k("gpui.picker.favorites"), "")
        if deck.stars?.isEmpty != false { Text(Tr.k("model.favorites.none")).dui(14).foregroundStyle(BackplaneDesign.dim) }
        DeckGrid { ForEach(deck.stars ?? []) { m in tile(m, mark: true) } }
    }
    private func tile(_ m: DeckModel, mark: Bool = false) -> some View {
        DeckTile(model: m, mark: mark, now: m.key == deck.now.key, picked: m.key == pick.key && pick.key != deck.now.key,
                 star: deck.stars == nil || m.value.isEmpty ? nil : deck.starred(m), choose: { choose(m) }, flip: { star(m) })
    }
}

/// Two tiles side by side on a phone, three on a wide sheet, one at the accessibility text sizes.
private struct DeckGrid<Content: View>: View {
    @Environment(\.dynamicTypeSize) private var textSize
    @ViewBuilder let content: () -> Content
    var body: some View {
        LazyVGrid(columns: textSize.isAccessibilitySize ? [GridItem(.flexible())] : [GridItem(.adaptive(minimum: 148), spacing: 10)], alignment: .leading, spacing: 10, content: content)
    }
}

private struct DeckTile: View {
    let model: DeckModel
    var mark = false
    let now: Bool, picked: Bool
    /// nil: nothing to star.
    let star: Bool?
    let choose: () -> Void, flip: () -> Void
    var body: some View {
        let shape = RoundedRectangle(cornerRadius: DRadius.card, style: .continuous)
        Button(action: choose) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    if mark { ProviderMark(provider: model.provider, size: 16) }
                    if now { tag(Tr.k("model.deck.now"), BackplaneDesign.ok) } else if picked { tag(Tr.k("model.deck.next"), BackplaneDesign.accent) }
                }.frame(height: mark || now || picked ? 18 : 0, alignment: .leading)
                Text(streamed(DeckWords.name(model))).dui(17, weight: .semibold).foregroundStyle(model.ok ? BackplaneDesign.text : BackplaneDesign.faint)
                    // (one word, "GPT-6.3-Astra", is made smaller before it is broken)
                    .lineLimit(DeckWords.name(model).contains(" ") ? 2 : 1).minimumScaleFactor(0.7).multilineTextAlignment(.leading).padding(.trailing, star == nil ? 0 : 26)
                Spacer(minLength: 0)
                let sub = model.ok ? model.sub : DeckWords.sentence(model.why)
                if !sub.isEmpty {
                    if model.ok, !sub.contains(" ") { Text(verbatim: streamed(sub)).dmono(11).lineLimit(1).truncationMode(.middle) }
                    else { Text(streamed(Tr.t(sub))).dui(12).lineLimit(3).multilineTextAlignment(.leading) }
                }
            }
            .foregroundStyle(BackplaneDesign.dim)
            .padding(12).frame(maxWidth: .infinity, minHeight: model.value.isEmpty ? 60 : 84, alignment: .topLeading)
            .background(picked ? BackplaneDesign.accent.opacity(0.14) : .clear).background(BackplaneDesign.view.opacity(0.82)).clipShape(shape)
            .overlay(shape.strokeBorder(picked ? BackplaneDesign.accent : now ? BackplaneDesign.ok : BackplaneDesign.line, lineWidth: picked || now ? 2 : 1))
            .contentShape(shape)
        }
        .buttonStyle(DeckPress()).disabled(!model.ok)
        .accessibilityLabel(streamed(said)).accessibilityAddTraits(picked ? .isSelected : []).accessibilityIdentifier("data.pick.model." + model.key)
        .overlay(alignment: .topTrailing) {
            if let star {
                Button(action: flip) {
                    Image(systemName: star ? "star.fill" : "star").font(.system(size: 15)).foregroundStyle(star ? BackplaneDesign.accent : BackplaneDesign.faint)
                        .contentTransition(.symbolEffect(.replace)).frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain).accessibilityLabel(streamed(Tr.k(star ? "gpui.picker.favorite.remove" : "gpui.picker.favorite.add") + ", " + DeckWords.name(model))).accessibilityIdentifier("data.star." + model.key)
            }
        }
    }
    private var said: String {
        var w = [DeckWords.name(model), model.ok ? model.sub : Tr.t(model.why)]
        if mark { w.insert(DeckWords.agent(model.provider), at: 0) }
        if now { w.append(Tr.k("model.deck.now")) }
        if picked { w.append(Tr.k("model.deck.next")) }
        return w.filter { !$0.isEmpty }.joined(separator: ", ")
    }
    private func tag(_ w: String, _ c: Color) -> some View {
        Text(w).dmono(10, bold: true).foregroundStyle(c).padding(.horizontal, 6).padding(.vertical, 2).background(c.opacity(0.15), in: Capsule()).fixedSize()
    }
}
private struct DeckPress: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { configuration.label.scaleEffect(configuration.isPressed ? 0.97 : 1).animation(.snappy(duration: 0.15), value: configuration.isPressed) }
}

/// Every agent's models the words match.
private struct DeckResults: View {
    let deck: ModelDeck
    let pick: DeckPick
    let query: String
    let choose: (DeckModel) -> Void, star: (DeckModel) -> Void
    private var found: [(agent: DeckAgent, models: [DeckModel])] {
        deck.agents.filter(\.ok).compactMap { a in
            let m = a.models.filter { Swarm.matchesModelQuery(query, fields: [$0.value, DeckWords.name($0), $0.sub, a.id, DeckWords.agent(a.id)]) }
            return m.isEmpty ? nil : (a, m)
        }
    }
    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 10) {
                let all = found
                if all.isEmpty { Text(Tr.k("gpui.nothing.matches")).dui(14).foregroundStyle(BackplaneDesign.dim).accessibilityIdentifier("data.picker.none") }
                ForEach(all, id: \.agent.id) { a, models in
                    HStack(spacing: 8) { ProviderMark(provider: a.id, size: 16); Text(DeckWords.agent(a.id)).dui(14, weight: .semibold).foregroundStyle(BackplaneDesign.text) }.padding(.top, 6)
                    DeckGrid {
                        ForEach(models) { m in
                            DeckTile(model: m, now: m.key == deck.now.key, picked: m.key == pick.key && pick.key != deck.now.key,
                                     star: deck.stars == nil || m.value.isEmpty ? nil : deck.starred(m), choose: { choose(m) }, flip: { star(m) })
                        }
                    }
                }
            }.padding(.horizontal, 16).padding(.vertical, 8)
        }.scrollDismissesKeyboard(.immediately)
    }
}

/// Approvals, the account and what it has left: part of the draft as the model is.
private struct DeckMore: View {
    let deck: ModelDeck
    let pick: DeckPick
    let change: (DeckPick) -> Void
    var body: some View {
        if !deck.approvals.isEmpty {
            DHeading(text: Tr.k("native.thread.permissions"))
            ForEach(deck.approvals) { r in row(r, "runtime", on: r.value == pick.runtime, now: r.value == deck.now.runtime) { var p = pick; p.runtime = r.value; change(p) } }
        }
        // another agent brings its own account
        if !deck.accounts.isEmpty, pick.provider == deck.now.provider {
            DHeading(text: Tr.k("android.account")).padding(.top, 8)
            ForEach(deck.accounts) { r in row(r, "account", on: r.value == pick.account, now: r.value == deck.now.account) { var p = pick; p.account = r.value; change(p) } }
        }
        if !deck.usage.isEmpty, pick.provider == deck.now.provider {
            DHeading(text: Tr.t("Usage")).padding(.top, 8)
            ForEach(deck.usage) { r in Text(streamed(Tr.t(r.label))).dui(13).foregroundStyle(BackplaneDesign.dim) }
        }
    }
    private func row(_ r: DeckRow, _ action: String, on: Bool, now: Bool, _ press: @escaping () -> Void) -> some View {
        let shape = RoundedRectangle(cornerRadius: DRadius.card, style: .continuous), moved = on && !now
        return Button(action: press) {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(streamed(Tr.t(r.label))).dui(15, weight: .medium).foregroundStyle(r.ok ? BackplaneDesign.text : BackplaneDesign.faint)
                    let sub = r.ok ? r.note : r.why
                    if !sub.isEmpty { Text(streamed(Tr.t(sub))).dui(12).foregroundStyle(BackplaneDesign.dim) }
                }.multilineTextAlignment(.leading)
                Spacer(minLength: 8)
                if on { Image(systemName: "checkmark").font(.system(size: 15, weight: .semibold)).foregroundStyle(moved ? BackplaneDesign.accent : BackplaneDesign.ok) }
            }
            .padding(.horizontal, 14).padding(.vertical, 8).frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
            .background(moved ? BackplaneDesign.accent.opacity(0.14) : BackplaneDesign.view).clipShape(shape)
            .overlay(shape.strokeBorder(moved ? BackplaneDesign.accent : BackplaneDesign.line, lineWidth: moved ? 2 : 1)).contentShape(shape)
        }
        .buttonStyle(DeckPress()).disabled(!r.ok).accessibilityAddTraits(on ? .isSelected : []).accessibilityIdentifier("data.pick." + action + "." + r.value)
    }
}

// MARK: the dock
/// Where a page draws its model. Asked of the views as the picker opens: what SwiftUI last reported of the composer is off by the room under it.
@MainActor final class ModelPlace {
    weak var page: UIView?
    let chips = NSHashTable<UIView>.weakObjects()
    /// On the page; null while none is drawn.
    var rect: CGRect {
        guard let page, let window = page.window, let chip = chips.allObjects.first(where: { $0.window === window && !$0.bounds.isEmpty }) else { return .null }
        return chip.convert(chip.bounds, to: page)
    }
}

private struct ModelPage: UIViewRepresentable {
    let place: ModelPlace
    func makeUIView(context: Context) -> UIView { let v = UIView(); v.isUserInteractionEnabled = false; place.page = v; return v }
    func updateUIView(_ v: UIView, context: Context) { place.page = v }
}

/// The picker of a thread's page. On a screen with room for it (an unfolded phone, an iPad) it stands at the composer's model, lower than it is wide, with
/// the chat still there beside it; elsewhere, and once the phone is folded, it is a sheet.
struct ModelPicker: ViewModifier {
    let client: DataClient
    let thread: String
    @Binding var open: Bool
    @Binding var choice: DNewThreadChoice
    let place: ModelPlace
    @Environment(\.horizontalSizeClass) private var width
    /// Open and, where it stands at the model, with the keyboard gone: the model moves down with it, and a popover stays where it came up.
    @State private var shown = false
    @State private var typing = false
    func body(content: Content) -> some View {
        let at = shown ? place.rect : .null
        content.background(ModelPage(place: place).accessibilityHidden(true))
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in typing = true }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidHideNotification)) { _ in typing = false; if open { shown = true } }
            .onChange(of: open) { _, on in
                guard on, typing, width == .regular else { shown = on; return }
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
                // a keyboard that does not go holds nothing up
                Task { try? await Task.sleep(for: .seconds(0.8)); if open { shown = true } }
            }
            .popover(isPresented: Binding(get: { shown }, set: { shown = $0; if !$0 { open = false } }), attachmentAnchor: at.isNull ? .point(.bottom) : .rect(.rect(at)), arrowEdge: .bottom) {
                DataPickerSheet(client: client, thread: thread, choice: $choice).frame(idealWidth: 660, idealHeight: 500)
                    .presentationCompactAdaptation(horizontal: .sheet, vertical: .sheet)
            }
    }
}

private struct DeckDock: View {
    let deck: ModelDeck
    /// As asked; what would be set is the deck's `settled`.
    let pick: DeckPick
    let running: Bool, busy: Bool
    let error: String
    /// The keyboard is up: only the line with Set.
    let slim: Bool
    /// It stands beside the models instead of under them.
    let beside: Bool
    /// A phone on its side: no height for one card over the other.
    let low: Bool
    let change: (DeckPick) -> Void, set: () -> Void
    @Environment(\.dynamicTypeSize) private var textSize
    var body: some View {
        let to = deck.settled(pick), now = deck.settled(deck.now), moved = deck.changed(pick), waits = running && to.provider != now.provider
        VStack(alignment: .leading, spacing: 10) {
            if !slim, let m = deck.model(to) {
                let both = beside || textSize.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8)) : AnyLayout(HStackLayout(alignment: .bottom, spacing: 14))
                both {
                    if m.efforts.isEmpty { Text(streamed(Tr.gpui_picker_no_effort(agent: DeckWords.agent(m.provider)))).dui(13).foregroundStyle(BackplaneDesign.faint).frame(maxWidth: .infinity, minHeight: 60, alignment: .leading) }
                    else { DeckRamp(levels: m.efforts, at: to.effort) { v in var p = pick; p.effort = v; change(p) } }
                    if !m.speeds.isEmpty { DSpeedDial(choices: m.speeds, on: to.speed, size: 50) { v in var p = pick; p.speed = v; change(p) }.fixedSize() }
                }
            }
            if !error.isEmpty { Text(Tr.t(error)).dui(13).foregroundStyle(BackplaneDesign.bad).accessibilityIdentifier("data.picker.error") }
            else if waits { Text(Tr.k("model.deck.busy")).dui(13).foregroundStyle(BackplaneDesign.warn).accessibilityIdentifier("data.picker.busy") }
            if beside { Spacer(minLength: 0) }
            let tall = beside || textSize.isAccessibilitySize
            let line = tall ? AnyLayout(VStackLayout(spacing: 6)) : AnyLayout(HStackLayout(spacing: 6))
            // (at the largest text the two cards stay side by side, or nothing is left for the models)
            let over = beside && !low, cards = over ? AnyLayout(VStackLayout(spacing: 4)) : AnyLayout(HStackLayout(spacing: 6))
            line {
              cards {
                side(now, Tr.k("model.deck.now"), BackplaneDesign.ok, moved: false).accessibilityIdentifier("data.picker.now")
                if moved {
                    if over || !tall { Image(systemName: over ? "arrow.down" : "arrow.right").font(.system(size: 12, weight: .bold)).foregroundStyle(BackplaneDesign.accent).accessibilityHidden(true) }
                    side(to, Tr.k("model.deck.next"), BackplaneDesign.accent, moved: true).transition(.move(edge: .trailing).combined(with: .opacity)).accessibilityIdentifier("data.picker.next")
                }
              }
                Button(action: set) {
                    Group { if busy { ProgressView() } else { Text(Tr.k("common.set")).lineLimit(1) } }.frame(minWidth: 44, maxWidth: tall ? .infinity : nil, minHeight: tall ? 44 : 52, maxHeight: tall ? nil : .infinity)
                }
                .buttonStyle(DButton(primary: true)).disabled(!moved || waits || busy).accessibilityIdentifier("data.picker.set")
                .accessibilityHint(moved ? streamed(DeckWords.title(deck, to)) : "")
            }.fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 16).padding(.top, 10).padding(.bottom, 8)
        .frame(maxHeight: beside ? .infinity : nil)
        .background(BackplaneDesign.raised.ignoresSafeArea(edges: [.bottom, .horizontal])).overlay(alignment: .top) { DLine().ignoresSafeArea(edges: .horizontal) }
    }
    /// One side of the swap: whose model, which, and how hard it thinks; for a change of approvals or account alone, that.
    private func side(_ p: DeckPick, _ cap: String, _ color: Color, moved: Bool) -> some View {
        var rest = [DeckWords.rest(deck, p)]
        if p.runtime != deck.now.runtime || (!moved && deck.settled(pick).runtime != deck.now.runtime), let r = deck.approvals.first(where: { $0.value == p.runtime }) { rest.append(Tr.t(r.label)) }
        let name = DeckWords.title(deck, p), under = rest.filter { !$0.isEmpty }.joined(separator: " · ")
        return VStack(alignment: .leading, spacing: 1) {
            HStack(spacing: 5) {
                ProviderMark(provider: p.provider, size: 12)
                Text(cap).dmono(10, bold: true).foregroundStyle(color)
            }
            Text(streamed(name)).dui(14, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1).minimumScaleFactor(0.8)
            if !under.isEmpty { Text(streamed(under)).dui(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1).minimumScaleFactor(0.8) }
        }
        .padding(.horizontal, 10).padding(.vertical, 5).frame(maxWidth: .infinity, minHeight: 52, maxHeight: .infinity, alignment: .leading)
        .background(moved ? color.opacity(0.14) : BackplaneDesign.view, in: RoundedRectangle(cornerRadius: DRadius.control))
        .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(moved ? color : BackplaneDesign.line, lineWidth: 1))
        .accessibilityElement(children: .ignore).accessibilityLabel(streamed([cap, DeckWords.agent(p.provider), name, under].filter { !$0.isEmpty }.joined(separator: ", ")))
    }
}

/// Effort as a ramp: one step for each level the model takes, a finger slides along it. "Auto", the model's own, is the ring before the first step.
private struct DeckRamp: View {
    let levels: [DeckOption]
    let at: String
    let pick: (String) -> Void
    private var index: Int { levels.firstIndex { $0.value == at } ?? 0 }
    private func go(_ i: Int) { let i = min(max(i, 0), levels.count - 1); if levels[i].value != at { if Haptics.on { UISelectionFeedbackGenerator().selectionChanged() }; pick(levels[i].value) } }
    var body: some View {
        let o = levels[index]
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Text(Tr.k("native.thread.effort")).dui(12).foregroundStyle(BackplaneDesign.dim)
                Text(DeckWords.level(o.value, o.label)).dui(14, weight: .semibold).foregroundStyle(BackplaneDesign.accentText).contentTransition(.interpolate)
            }.lineLimit(1)
            GeometryReader { geo in
                let n = CGFloat(levels.count), w = geo.size.width / n
                HStack(alignment: .bottom, spacing: 0) {
                    ForEach(Array(levels.enumerated()), id: \.offset) { i, l in
                        Group {
                            if l.value.isEmpty { Circle().strokeBorder(index == i ? BackplaneDesign.accent : BackplaneDesign.faint, lineWidth: index == i ? 5 : 2).frame(width: 16, height: 16).padding(.bottom, 2) }
                            else {
                                RoundedRectangle(cornerRadius: 4, style: .continuous)
                                    .fill(i <= index ? BackplaneDesign.accent.opacity(0.45 + 0.55 * Double(i) / Double(max(1, levels.count - 1))) : BackplaneDesign.line)
                                    .frame(height: 10 + (geo.size.height - 10) * CGFloat(i) / max(1, n - 1)).padding(.horizontal, 2)
                            }
                        }.frame(width: w, alignment: .bottom)
                    }
                }
                .frame(width: geo.size.width, height: geo.size.height, alignment: .bottom).contentShape(Rectangle())
                .gesture(DragGesture(minimumDistance: 0).onChanged { v in go(Int((v.location.x / max(1, w)).rounded(.down))) })
            }.frame(height: 44)
        }
        .animation(.snappy(duration: 0.2), value: at)
        .accessibilityElement().accessibilityLabel(Tr.k("native.thread.effort")).accessibilityValue([DeckWords.level(o.value, o.label), Tr.t(o.note)].filter { !$0.isEmpty }.joined(separator: ", "))
        .accessibilityAdjustableAction { d in go(index + (d == .increment ? 1 : -1)) }
        .accessibilityIdentifier("data.pick.effort")
    }
}
