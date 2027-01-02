import SwiftUI

// Updates that came from elsewhere (docs/PHONE-DATA.md `push`): one of them, or a burst, in one card on the ground. Unread it says what it is, what
// happened and what can be opened; read, it is a line that opens again. What needs the person is said by its symbol and its words, not by colour alone.

/// A line of a push card's Markdown (its headline, its folded body, its next step): bold, code and links drawn, a link opening what it names.
struct DPushInline: View {
    let md: String
    let thread: String
    var size: CGFloat = 14
    var bold = false
    var color: Color = Kit.ink
    @ScaledMetric(relativeTo: .footnote) private var unit: CGFloat = 13
    var body: some View {
        Text(dMdInline(streamed(md), size: unit * size / 13, bold: bold, textColor: color, ui: true, allowRelativePaths: false))
            .foregroundStyle(color).lineSpacing(2).multilineTextAlignment(.leading)
            .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
            .environment(\.openURL, OpenURLAction { url in dMdOpen(url, thread: thread) })
    }
}

/// Several unread updates in a thread: how many, how many need the person, and Mark all read. One alone has its own check, so it needs no bar.
struct DataPushBar: View {
    let client: DataClient
    let thread: String
    let entries: [DEntry]
    var body: some View {
        let unread = entries.filter { $0.push != nil && !client.pushAcked($0) }
        let count = unread.reduce(0) { $0 + ($1.push?.items.count ?? 0) }
        let needs = unread.reduce(0) { $0 + ($1.push?.items.filter { $0.kind == "needs_you" }.count ?? 0) }
        if unread.count > 1 {
            HStack(spacing: 8) {
                Image(systemName: needs > 0 ? "exclamationmark.bubble.fill" : "tray.full").font(.system(size: 12)).foregroundStyle(needs > 0 ? Kit.warn : Kit.secondary).accessibilityHidden(true)
                Text([Tr.push_card_unread(n: String(count)), needs > 0 ? Tr.push_card_needyou(n: String(needs)) : ""].filter { !$0.isEmpty }.joined(separator: " · "))
                    .dui(13, weight: .medium).foregroundStyle(Kit.ink)
                Spacer(minLength: 8)
                Button(Tr.k("push.card.markallread")) { client.pushAckAll(thread, entries) }
                    .buttonStyle(.plain).dui(13, weight: .semibold).foregroundStyle(Kit.accent).frame(minHeight: Kit.touch).contentShape(Rectangle())
                    .accessibilityIdentifier("push.ackall")
            }
            .padding(.horizontal, 14).background(Kit.ground)
            .dChromeCap().accessibilityElement(children: .contain).accessibilityIdentifier("push.bar")
        }
    }
}

struct DataPushCard: View {
    let client: DataClient
    let thread: String
    let entry: DEntry
    let push: DPush
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var expanded = false
    @State private var openRows: Set<Int> = []
    @State private var openAcked = false
    private var isAcked: Bool { client.pushAcked(entry) }
    private var several: Bool { push.items.count > 1 }

    private func toggleAck() {
        let next = !isAcked
        if next { openAcked = false }
        withAnimation(reduceMotion ? nil : Kit.Motion.quick) { client.pushAck(entry, next) }
    }
    /// A button's link: an address outside Backplane (a pull request, a release) opens in the browser; a thread, a room or a file is the hub's to
    /// resolve (it knows only its own addresses, and said "That link does not open here." to a pull request).
    private func open(_ url: String) {
        let t = url.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let u = URL(string: t) ?? t.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed).flatMap(URL.init(string:)) else { return }
        if dPushLinkIsWeb(t) { UIApplication.shared.open(u) } else { client.openLink(u, thread: thread) }
    }

    var body: some View {
        if isAcked && !openAcked, let first = push.items.first { receipt(first) } else { card }
    }

    // MARK: read

    private func receipt(_ first: DPushItem) -> some View {
        Button { withAnimation(reduceMotion ? nil : Kit.Motion.quick) { openAcked = true } } label: {
            HStack(spacing: 8) {
                Image(systemName: "tray").font(.system(size: 12)).foregroundStyle(Kit.tertiary).frame(width: 18)
                Text(several ? updates : first.title).dui(13).foregroundStyle(Kit.secondary).lineLimit(1)
                Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold)).foregroundStyle(Kit.tertiary)
                Spacer(minLength: 0)
            }.dTapArea(height: 36)
        }.buttonStyle(.plain).accessibilityValue(Tr.t("shut")).accessibilityIdentifier("push.receipt")
    }
    private var updates: String { ChatRowModel.sentence(Tr.push_card_updates(n: String(push.items.count))) }

    // MARK: unread, or opened again

    private var card: some View {
        VStack(alignment: .leading, spacing: 8) {
            head
            if several { ForEach(Array(push.items.enumerated()), id: \.offset) { i, item in row(i, item) } }
            else if let item = push.items.first {
                DPushInline(md: item.titleText, thread: thread, size: 15, bold: true)
                detail(item, folds: true, open: expanded) { withAnimation(reduceMotion ? nil : Kit.Motion.quick) { expanded.toggle() } }
            }
        }
        .kitCard(padding: 14).padding(.vertical, 4)
        .accessibilityElement(children: .contain).accessibilityIdentifier("push.card")
    }

    private var head: some View {
        HStack(spacing: 8) {
            if several { kind(push.urgent ? "warn" : push.items.first?.tone ?? "dim", updates + needing) }
            else if let item = push.items.first { kind(item.tone, ChatRowModel.sentence(item.badge)) }
            if !several, let item = push.items.first { origin(item) }
            Spacer(minLength: 0)
            if several {
                Button(Tr.k(expanded ? "push.card.collapse" : "push.card.expand")) { withAnimation(reduceMotion ? nil : Kit.Motion.quick) { expanded.toggle() } }
                    .buttonStyle(.plain).dui(13, weight: .medium).foregroundStyle(Kit.accent).lineLimit(1).dTapArea(height: 24).accessibilityIdentifier("push.expand")
            }
            ackButton
        }
    }
    private var needing: String {
        let n = push.items.filter { $0.kind == "needs_you" }.count
        return n > 0 ? " · " + Tr.push_card_needyou(n: String(n)) : ""
    }

    /// What an update is: a symbol and its word.
    private func kind(_ tone: String, _ label: String) -> some View {
        let (symbol, color): (String, Color) = switch tone {
        case "warn": ("exclamationmark.bubble.fill", Kit.warn)
        case "ok": ("checkmark.circle.fill", Kit.good)
        case "bad": ("xmark.octagon.fill", Kit.bad)
        case "accent": ("info.circle.fill", Kit.accent)
        default: ("info.circle", Kit.secondary)
        }
        return HStack(spacing: 6) {
            Image(systemName: symbol).font(.system(size: 13)).foregroundStyle(isAcked ? Kit.tertiary : color).accessibilityHidden(true)
            Text(label).dui(13, weight: .semibold).foregroundStyle(isAcked ? Kit.secondary : color).lineLimit(1)
        }.layoutPriority(1)
    }
    /// Where it is from: the project, else the sender.
    @ViewBuilder private func origin(_ item: DPushItem) -> some View {
        HStack(spacing: 5) {
            if let p = item.project, !p.title.isEmpty {
                if p.icon == "backplane" { BrandMark(size: 13) }
                else { Image(systemName: dataBadgeSymbol(p.icon)).font(.system(size: 12, weight: .medium)).foregroundStyle(Color(css: p.css) ?? Kit.good) }
            }
            Text([item.project?.title ?? "", item.source].filter { !$0.isEmpty }.joined(separator: " · ")).dui(13).foregroundStyle(Kit.secondary).lineLimit(1)
        }
    }
    private var ackButton: some View {
        Button { toggleAck() } label: {
            Image(systemName: isAcked ? "envelope.badge" : "checkmark").font(.system(size: 14, weight: .semibold)).foregroundStyle(Kit.secondary).dTapSquare(24)
        }.buttonStyle(.plain).accessibilityLabel(streamed(Tr.k(isAcked ? "push.card.markunread" : "push.card.markread"))).accessibilityIdentifier("push.ack")
    }

    /// One of several: its title alone, opened by a tap; what needs the person is open from the start.
    private func row(_ i: Int, _ item: DPushItem) -> some View {
        let must = item.kind == "needs_you"
        let more = !item.bodyText.isEmpty || !item.nextText.isEmpty || !item.checks.isEmpty || !item.shownLinks.isEmpty || item.title.count > 44
        let isOpen = expanded || must || openRows.contains(i)
        let folds = more && !must && !expanded
        return VStack(alignment: .leading, spacing: 8) {
            Rectangle().fill(Kit.hairline).frame(height: 1)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 8) { kind(item.tone, ChatRowModel.sentence(item.badge)); origin(item) }
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    if isOpen { DPushInline(md: item.titleText, thread: thread, size: 15, bold: true) }
                    else { Text(item.title).dui(15).foregroundStyle(Kit.ink).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading) }
                    if folds { Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Kit.tertiary).rotationEffect(.degrees(isOpen ? 90 : 0)) }
                }
            }
            .frame(minHeight: Kit.touch).contentShape(Rectangle())
            .onTapGesture { if folds { withAnimation(reduceMotion ? nil : Kit.Motion.quick) { openRows.formSymmetricDifference([i]) } } }
            .accessibilityAddTraits(folds ? .isButton : [])
            if isOpen { detail(item, folds: false, open: true) {} }
        }.accessibilityElement(children: .contain).accessibilityIdentifier("push.row")
    }

    /// The body (its preview while folded), the next step, the links and the checks of one item.
    @ViewBuilder private func detail(_ item: DPushItem, folds: Bool, open isOpen: Bool, toggle: @escaping () -> Void) -> some View {
        if !item.bodyText.isEmpty {
            if folds && !isOpen && !item.previewMd.isEmpty { DPushInline(md: item.previewMd, thread: thread, size: 14).lineLimit(4) }
            else { DataMarkdown(text: item.bodyText, thread: thread, baseSize: 13, allowRelativePaths: false) }
            if folds && !item.previewMd.isEmpty {
                Button(Tr.k(isOpen ? "push.card.less" : "push.card.more"), action: toggle)
                    .buttonStyle(.plain).dui(14, weight: .semibold).foregroundStyle(Kit.accent).dTapArea(height: 28).accessibilityIdentifier("push.more")
            }
        }
        if !item.nextText.isEmpty {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: "arrow.turn.down.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Kit.accent)
                    .accessibilityLabel(ChatRowModel.sentence(Tr.k("push.card.next")))
                DPushInline(md: item.nextText, thread: thread, size: 14)
            }
        }
        if item.checks == "passed" || item.checks == "failed" {
            let passed = item.checks == "passed"
            Label(Tr.k(passed ? "push.card.checks.passed" : "push.card.checks.failed"), systemImage: passed ? "checkmark.circle.fill" : "xmark.octagon.fill")
                .dui(13, weight: .medium).foregroundStyle(passed ? Kit.good : Kit.bad)
        }
        let links = item.shownLinks
        if !links.isEmpty {
            FlowRow(spacing: 8) {
                ForEach(Array(links.enumerated()), id: \.offset) { i, l in
                    Button(l.label) { open(l.url) }
                        .buttonStyle(KitButton(kind: item.kind == "needs_you" && i == 0 && !isAcked ? .filled : .tinted)).accessibilityIdentifier("push.link")
                }
            }
        }
    }
}
