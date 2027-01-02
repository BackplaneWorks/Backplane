import SwiftUI

// The Diff page (feature `codereview`; docs/PHONE-DATA.md `viewer.review`, `viewer.hunk`, `review.code`): the hub's page drawn in one column
// or two, hunks and lines staged, unstaged and discarded, comments written on lines and sent to the thread's agent one at a time or as a
// review. Every decision is the hub's or ReviewModel's (Tests/ReviewModelTests.swift); this file only draws and asks.
// The twins: web/src/viewers/diff-pane.ts, native/gpui/src/screens/diffview.rs.

extension DataClient {
    /// The Diff page of a thread: `scope` thread | unstaged | staged, `context` lines of context around each change.
    func review(_ thread: String, _ scope: String, _ context: Int) async throws -> ReviewModel.Answer {
        try await call("viewer.review", ["thread": thread, "scope": scope, "context": context])
    }
    /// Stage, unstage, discard or undo: one hunk (`hunk`: its id), some of its changed lines (`lines`: their `i`) or the whole file (`hunk: ""`).
    /// The answer is git's words and the page as it is now; a refusal is an error whose message says why.
    func hunk(_ thread: String, scope: String, context: Int, action: String, file: String, hunk: String, lines: [Int] = []) async throws -> ReviewModel.Answer {
        var p: [String: Any] = ["thread": thread, "scope": scope, "context": context, "action": action, "file": file, "hunk": hunk]
        if !lines.isEmpty { p["lines"] = lines }
        return try await call("viewer.hunk", p)
    }
    /// A comment on lines of the diff and the review it is sent in: `op` add | edit | resolve | reopen | drop | send, the rest in `extra`.
    @discardableResult
    func reviewCode(_ thread: String, _ op: String, _ extra: [String: Any] = [:]) async throws -> ReviewModel.CodeAnswer {
        var p = extra; p["thread"] = thread; p["op"] = op
        return try await call("review.code", p)
    }
}

/// A comment being written: on picked lines, as a reply, or an edit of one that waits in the review.
struct DReviewDraft: Identifiable {
    enum Kind: Equatable { case lines(file: String, anchor: ReviewModel.Anchor), reply, edit }
    let id = UUID()
    var kind: Kind
    /// Replies and edits name the comment. Line comments keep the anchor shown when the sheet opened.
    var comment = ""
    /// where it goes, as the person reads it ("src/a.rs:12-14")
    var place: String
    var text = ""
}

/// A Discard that waits for its Yes: what `viewer.hunk` takes, and the lines the dialog names.
struct DReviewDiscard {
    var file: String
    var hunk: String
    var lines: [Int]
    /// the button that does it: Discard, Discard lines, Discard file
    var yes: String
    /// what is lost and where, and that it can be undone
    var detail: String
}

/// A button of the page: small on screen, a 44 pt target.
struct DReviewButton: ButtonStyle {
    var primary = false
    var danger = false
    @Environment(\.isEnabled) private var enabled
    func makeBody(configuration: Configuration) -> some View {
        let solid = primary && enabled
        configuration.label.font(.subheadline.weight(.medium))
            .foregroundStyle(solid ? Kit.onAccent : !enabled ? Kit.tertiary : danger ? Kit.bad : Kit.accent)
            .padding(.horizontal, 8).frame(minHeight: 34)
            .background(solid ? Kit.accentFill : Color.clear, in: Capsule())
            .opacity(configuration.isPressed ? 0.7 : 1)
            .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
    }
}

/// A quiet word that acts (a comment's Reply, Resolve, Delete): text only, a 44 pt target.
struct DReviewLink: ButtonStyle {
    var danger = false
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.font(.subheadline.weight(.medium))
            .foregroundStyle(danger ? BackplaneDesign.bad : BackplaneDesign.accentText)
            .opacity(configuration.isPressed ? 0.6 : 1)
            .padding(.horizontal, 4).frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
    }
}

struct DataReviewDiff: View {
    let client: DataClient
    let thread: DThread
    /// the header's Refresh (and a commit): a new number reads the page again
    let refresh: Int
    /// the hub did not answer `viewer.review` (an older hub): the Diff tab draws its old view
    let unavailable: () -> Void

    @AppStorage("bp.diff.mode") private var modePref = "unified"
    @State private var page: ReviewModel.Page?
    @State private var scope = "thread"
    @State private var context = 3
    @State private var gen = 0
    @State private var loads = 0
    @State private var acting = false
    private var busy: Bool { loads > 0 || acting }
    @State private var shut: Set<String> = []       // files folded away
    @State private var opened: Set<String> = []     // context stretches opened: "<file>:<from>"
    @State private var shown: Set<String> = []      // resolved comments opened
    @State private var pick: ReviewModel.Pick?
    @State private var draft: DReviewDraft?
    @State private var asking: DReviewDiscard?
    @State private var said = ""
    @State private var saidBad = false
    /// the code's size, as dmono(12) scales it
    @ScaledMetric(relativeTo: .footnote) private var codeSize: CGFloat = 12

    var body: some View {
        VStack(spacing: 0) {
            bar
            Divider()
            if !said.isEmpty || !(page?.undo.isEmpty ?? true) { saidLine; Divider() }
            if let p = page {
                GeometryReader { geo in
                    let mode = ReviewModel.effectiveMode(modePref, Double(geo.size.width))
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 0) {
                            // two columns asked for where they do not fit (a phone held upright): one column, and why
                            rows(p, mode, narrow: modePref == "split" && mode != "split")
                        }
                    }
                    .accessibilityIdentifier("data.diff.review")
                }
                if pick != nil { Divider(); pickBar(p) }
            } else { ProgressView().padding(24); Spacer(minLength: 0) }
        }
        .task(id: "\(refresh)|\(gen)") { await load() }
        .sheet(item: $draft) { d in
            DataReviewComposer(draft: d, held: page?.held ?? 0) { text, send in try await submit(d, text, send) }
        }
        // an alert, not a confirmation dialog: on iOS 26 that one is a popover hung from the page's top, far from the button, with no Cancel.
        // It says what is lost, that the file goes back, and that Undo on this page puts it back.
        .alert(Tr.k("gpui.c.dv.discard.title"), isPresented: Binding(get: { asking != nil }, set: { if !$0 { asking = nil } })) {
            Button(asking?.yes ?? Tr.t("Discard"), role: .destructive) {
                if let a = asking { asking = nil; act("discard", a.file, a.hunk, a.lines) }
            }.accessibilityIdentifier("data.diff.discard.confirm")
            Button(Tr.t("Cancel"), role: .cancel) { asking = nil }.accessibilityIdentifier("data.diff.discard.cancel")
        } message: { Text(verbatim: asking?.detail ?? "") }
    }

    // MARK: requests

    private func say(_ text: String, bad: Bool = false) { said = text; saidBad = bad }

    private func load() async {
        loads += 1
        defer { loads -= 1 }
        do {
            let a = try await client.review(thread.id, scope, context)
            // a newer request (another scope, a Refresh) is on its way: its answer is the page
            if Task.isCancelled { return }
            guard let p = a.review else { if page == nil { unavailable() }; return }
            take(p)
        } catch {
            if Task.isCancelled { return }
            // no page yet: an older hub, or one that cannot answer; the old view says what it can
            if page == nil { unavailable() } else { say(error.localizedDescription, bad: true) }
        }
    }

    /// The hub's page, and what it settled on (a scope or context it corrected).
    private func take(_ p: ReviewModel.Page) {
        if let k = pick, !k.survives(page?.files ?? [], p.files) { pick = nil }
        page = p
        if !p.scope.isEmpty { scope = p.scope }
        if p.context > 0 { context = p.context }
    }

    private func reload() { pick = nil; asking = nil; gen += 1 }

    /// What a Discard asks: what is lost (`what`: hunk | lines | file) and where, then that it goes back and can be undone from this page.
    private func discard(_ what: String, _ file: String, _ hunk: String, _ lines: [Int], yes: String, place: String) -> DReviewDiscard {
        let lost = what == "file" ? Tr.k("android.diff.discard.what.file") : what == "lines" ? Tr.k("android.diff.discard.what.lines") : Tr.k("android.diff.discard.what.hunk")
        return DReviewDiscard(file: file, hunk: hunk, lines: lines, yes: yes, detail: lost + "\n" + place + "\n\n" + Tr.k("android.diff.discard.undo"))
    }

    /// One hunk, some lines or a file staged, unstaged, discarded, or the last discard undone: the hub answers with the page as it is now.
    private func act(_ action: String, _ file: String, _ hunk: String, _ lines: [Int] = []) {
        guard !acting else { return }
        acting = true
        Task {
            defer { acting = false }
            do {
                let a = try await client.hunk(thread.id, scope: scope, context: context, action: action, file: file, hunk: hunk, lines: lines)
                pick = nil
                if let p = a.review { take(p) }
                say(Tr.t(a.text))
                if a.review == nil { gen += 1 }
            } catch {
                // refused (the file moved on): the reason, and the page as it is now
                say(error.localizedDescription, bad: true)
                gen += 1
            }
        }
    }

    /// A comment written, changed or sent; then the page again.
    private func code(_ op: String, _ extra: [String: Any], done: String) {
        Task {
            do {
                try await client.reviewCode(thread.id, op, extra)
                say(done)
            } catch { say(error.localizedDescription, bad: true) }
            gen += 1
        }
    }

    private func submit(_ d: DReviewDraft, _ text: String, _ send: Bool) async throws {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        defer { gen += 1 }
        switch d.kind {
        case .edit: try await client.reviewCode(thread.id, "edit", ["id": d.comment, "text": t])
        case .reply: try await client.reviewCode(thread.id, "add", ["parent": d.comment, "text": t])
        case let .lines(file, at):
            try await client.reviewCode(thread.id, "add", ["file": file, "side": at.side, "l0": at.l0, "l1": at.l1, "text": t, "scope": scope, "context": context, "send": send])
            if draft?.id == d.id { pick = nil }
            say(Tr.k(send ? "gpui.c.dv.comment.sent" : "gpui.c.dv.comment.held"))
            return
        }
        say("")
    }

    // MARK: the bar

    /// One row: the scope as a segmented control, Send review while comments wait, and the rest (one column or two, the context, fold all)
    /// under the ellipsis. Where the row does not fit, Send review is its count beside a paper plane; then the row scrolls.
    private var bar: some View {
        ViewThatFits(in: .horizontal) {
            barRow(short: false)
            barRow(short: true)
            ScrollView(.horizontal, showsIndicators: false) { barRow(short: true) }
        }
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).background(BackplaneDesign.panel)
    }

    private func barRow(short: Bool) -> some View {
        HStack(spacing: 8) {
            scopePicker
            if busy { ProgressView().controlSize(.small) }
            Spacer(minLength: 0)
            if let p = page, p.held > 0 {
                let words = Tr.k("gpui.c.dv.send.review") + " · " + String(p.held)
                Button {
                    code("send", [:], done: Tr.k(p.held == 1 ? "gpui.c.dv.comment.sent" : "gpui.c.dv.review.sent"))
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "paperplane.fill").font(.system(size: 10, weight: .semibold))
                        Text(verbatim: short ? String(p.held) : words)
                    }
                }
                .buttonStyle(DReviewButton(primary: true)).accessibilityLabel(words).accessibilityIdentifier("data.diff.send")
            }
            moreMenu
        }.padding(.horizontal, 8)
    }

    /// Thread / Unstaged n / Staged n: one control, the scope shown filled.
    private var scopePicker: some View {
        HStack(spacing: 0) {
            ForEach(page?.scopes ?? []) { s in
                let on = s.id == scope
                Button {
                    if scope != s.id { scope = s.id; draft = nil; reload() }
                } label: {
                    Text(verbatim: Tr.t(s.label) + ((s.n ?? 0) > 0 ? " " + String(s.n ?? 0) : "")).font(.subheadline.weight(.medium)).fixedSize()
                        .foregroundStyle(on ? Kit.ink : Kit.secondary)
                        .padding(.horizontal, 10).frame(minWidth: 44, minHeight: 44)
                        .background(on ? Kit.well : Color.clear, in: Capsule())
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain).accessibilityAddTraits(on ? .isSelected : []).accessibilityIdentifier("data.diff.scope." + s.id)
            }
        }
    }

    /// The ellipsis: one column or two, the lines of context, fold or unfold every file.
    private var moreMenu: some View {
        Menu {
            Section {
                ForEach(["unified", "split"], id: \.self) { m in
                    let word = m == "split" ? Tr.t("Split") : Tr.k("gpui.c.dv.unified")
                    Button { modePref = m } label: { ticked(word, m == modePref) }.accessibilityIdentifier("data.diff.mode." + m)
                }
            }
            Section {
                ForEach(ReviewModel.contexts, id: \.self) { n in
                    Button { if context != n { context = n; opened = []; reload() } } label: { ticked(contextWord(n), n == context) }.accessibilityIdentifier("data.diff.context.\(n)")
                }
            }
            if let p = page, p.files.count > 1 {
                let all = p.files.allSatisfy { shut.contains($0.name) }
                Section {
                    Button(Tr.k(all ? "gpui.c.dv.expand" : "gpui.c.dv.collapse")) { shut = all ? [] : Set(p.files.map { $0.name }) }.accessibilityIdentifier("data.diff.collapse")
                }
            }
        } label: {
            Image(systemName: "ellipsis.circle").font(.title3).foregroundStyle(Kit.accent)
                .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
        }
        .accessibilityLabel(Tr.t("More")).accessibilityIdentifier("data.diff.more")
    }

    @ViewBuilder private func ticked(_ word: String, _ on: Bool) -> some View {
        if on { Label { Text(verbatim: word) } icon: { Image(systemName: "checkmark") } } else { Text(verbatim: word) }
    }

    private func contextWord(_ n: Int) -> String {
        ReviewModel.wholeFile(n) ? Tr.k("gpui.c.dv.whole") : Tr.t("Context") + " " + String(n)
    }

    /// The hub's summary ("2 files, +3 −1"), its + part green and its − part red.
    private func summary(_ p: ReviewModel.Page) -> AttributedString {
        var a = AttributedString(Tr.t(p.summary))
        for (sign, color) in [("+", BackplaneDesign.ok), ("−", BackplaneDesign.bad)] {
            if let r = a.range(of: sign + "[0-9]+", options: [.regularExpression, .backwards]) { a[r].foregroundColor = color }
        }
        return a
    }

    /// What the last action said (git's words, a refusal, a comment sent); and, while the hub can put the last discard back (the page's
    /// `undo`: what it would put back), that and Undo.
    private var saidLine: some View {
        let undo = page?.undo ?? ""
        return HStack(alignment: .center, spacing: 8) {
            Text(verbatim: said.isEmpty ? Tr.t(undo) : said).dmono(11).foregroundStyle(saidBad && !said.isEmpty ? BackplaneDesign.bad : BackplaneDesign.dim).lineLimit(4)
                .frame(maxWidth: .infinity, alignment: .leading).accessibilityIdentifier("data.diff.review.said")
            if !undo.isEmpty {
                Button(Tr.t("Undo")) { act("undo", "", "") }.buttonStyle(DReviewButton()).disabled(busy).accessibilityValue(Tr.t(undo)).accessibilityIdentifier("data.diff.undo")
            }
            if !said.isEmpty {
                Button { said = "" } label: { Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(BackplaneDesign.dim).frame(width: 44, height: 44).contentShape(Rectangle()) }
                    .buttonStyle(.plain).accessibilityLabel(Tr.t("Clear")).accessibilityIdentifier("data.diff.review.said.clear")
            }
        }
        .padding(.leading, 12).padding(.trailing, said.isEmpty ? 8 : 0).frame(minHeight: 44).background(BackplaneDesign.panel)
    }

    // MARK: the page

    @ViewBuilder private func rows(_ p: ReviewModel.Page, _ mode: String, narrow: Bool) -> some View {
        if !p.summary.isEmpty, !p.files.isEmpty {
            Text(summary(p)).dmono(12).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 6).background(BackplaneDesign.panel).accessibilityIdentifier("data.diff.summary")
        }
        if narrow {
            Text(Tr.k("gpui.c.dv.narrow")).dui(12).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 6).background(BackplaneDesign.panel).accessibilityIdentifier("data.diff.narrow")
        }
        if p.files.isEmpty {
            // nothing changed, nothing staged, not a repository: the hub's sentence
            Text(Tr.t(p.summary)).dui(14).foregroundStyle(BackplaneDesign.dim).frame(maxWidth: .infinity, alignment: .leading).padding(16).accessibilityIdentifier("data.diff.empty")
        }
        let loose = ReviewModel.unplaced(p, nil)
        if !loose.isEmpty {
            Text(Tr.k("gpui.c.dv.stray")).dui(12).foregroundStyle(BackplaneDesign.dim).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 8)
            ForEach(loose) { c in card(c, outdated: true) }
        }
        ForEach(Array(p.files.enumerated()), id: \.offset) { fi, f in
            fileRows(p, fi, f, mode)
        }
        if p.more > 0 {
            Text(Tr.k("gpui.c.diff.cut")).dmono(12).foregroundStyle(BackplaneDesign.dim).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 8)
        }
    }

    @ViewBuilder private func fileRows(_ p: ReviewModel.Page, _ fi: Int, _ f: ReviewModel.File, _ mode: String) -> some View {
        let closed = shut.contains(f.name)
        fileHead(p, fi, f, closed)
        Divider()
        if !closed {
            ForEach(ReviewModel.unplaced(p, f.name)) { c in card(c, outdated: true) }
            if f.binary {
                Text(Tr.k("mobile.diff.binary")).dmono(12).foregroundStyle(BackplaneDesign.dim).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 8)
            } else {
                let w = gutter(f)
                let open = openedIn(f.name)
                let items = mode == "split" ? ReviewModel.splitItems(f.lines, opened: open) : ReviewModel.unifiedItems(f.lines, opened: open)
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    switch item {
                    case .fold(let x): foldRow(fi, f, x)
                    case .row(let ri): unifiedRow(p, fi, f, ri, w)
                    case .pair(let s): splitRow(p, fi, f, s, w)
                    }
                }
            }
        }
    }

    /// A file's header: a chevron, its status letter, the full path, +N −M, how much is staged; then what may be done to it.
    private func fileHead(_ p: ReviewModel.Page, _ fi: Int, _ f: ReviewModel.File, _ closed: Bool) -> some View {
        let badge = ReviewModel.statusBadge(f.status)
        let notes = p.comments.filter { $0.file == f.name && $0.state != "resolved" }.count
        return VStack(alignment: .leading, spacing: 0) {
            Button { if closed { shut.remove(f.name) } else { shut.insert(f.name) } } label: {
                HStack(spacing: 6) {
                    Image(systemName: closed ? "chevron.right" : "chevron.down").font(.system(size: 11, weight: .semibold)).foregroundStyle(BackplaneDesign.dim).frame(width: 16)
                    Text(verbatim: badge.letter).dmono(11, bold: true).foregroundStyle(badge.tone == "add" ? BackplaneDesign.ok : badge.tone == "del" ? BackplaneDesign.bad : BackplaneDesign.warn)
                    FlowRow {
                        Text(verbatim: f.name).dmono(12, bold: true)
                            .foregroundStyle(Kit.ink).multilineTextAlignment(.leading)
                        if notes > 0 {
                            Label(String(notes), systemImage: "text.bubble").font(.caption).foregroundStyle(Kit.accent)
                        }
                        Text(verbatim: "+" + String(f.add)).dmono(11).foregroundStyle(Kit.good)
                        Text(verbatim: "−" + String(f.del)).dmono(11).foregroundStyle(Kit.bad)
                    }
                }
                .padding(.horizontal, 8).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityIdentifier("data.diff.file.\(fi)")
            if !f.from.isEmpty {
                Text(verbatim: "← " + f.from).dmono(11).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true).padding(.leading, 30).padding(.trailing, 8).padding(.bottom, 4)
            }
            let opens = f.status != "deleted" && !f.binary
            if !f.acts.isEmpty || stagedWord(f.st) != nil || opens {
                FlowRow {
                    if let w = stagedWord(f.st) { chip(w, BackplaneDesign.ok) }
                    // the file in the person's editor, at its first changed line (a deleted file has none to open)
                    if opens { EditorMenu(client: client, thread: thread.id, path: f.name, line: ReviewModel.firstChanged(f.lines)) }
                    ForEach(f.acts, id: \.self) { a in
                        Button(fileWord(a)) {
                            if a == "discard" { asking = discard("file", f.name, "", [], yes: fileWord(a), place: f.name) } else { act(a, f.name, "") }
                        }
                        .buttonStyle(DReviewButton(danger: a == "discard")).disabled(busy).accessibilityIdentifier("data.diff.file.\(fi)." + a)
                    }
                }.padding(.leading, 30).padding(.trailing, 8)
            }
        }
        .background(BackplaneDesign.panel)
    }

    /// A button's words for an action in this scope (ReviewModel.actLabel's English, through the catalog).
    private func actWord(_ act: String, _ what: String) -> String {
        let english = ReviewModel.actLabel(act, scope, what)
        return Tr.t(english)
    }
    private func hunkWord(_ act: String) -> String { let what = "hunk"; return actWord(act, what) }
    private func fileWord(_ act: String) -> String { let what = "file"; return actWord(act, what) }
    private func linesWord(_ act: String) -> String { let what = "lines"; return actWord(act, what) }

    private func stagedWord(_ st: String) -> String? {
        switch st { case "all": Tr.k("gpui.c.dv.staged"); case "some": Tr.k("gpui.c.dv.partly"); default: nil }
    }

    private func chip(_ word: String, _ color: Color) -> some View {
        Text(verbatim: word).dui(10, weight: .semibold).foregroundStyle(color).padding(.horizontal, 6).padding(.vertical, 2)
            .overlay(RoundedRectangle(cornerRadius: DRadius.pill).strokeBorder(color.opacity(0.55), lineWidth: 1)).fixedSize(horizontal: false, vertical: true)
    }

    /// The gutter's width: four digits, more when the file's numbers are longer.
    private func gutter(_ f: ReviewModel.File) -> CGFloat {
        let top = f.lines.reduce(0) { max($0, max($1.o.count, $1.n.count)) }
        return (CGFloat(max(4, top)) * 6.2 + 6) * codeSize / 12
    }

    // MARK: rows

    /// A hunk's header: its range in the accent and what follows it, how much is staged, and what may be done to the hunk.
    private func hunkHead(_ fi: Int, _ f: ReviewModel.File, _ r: ReviewModel.Row, _ ri: Int) -> some View {
        let parts = ReviewModel.headerParts(r.t)
        let words = FlowRow {
            Text(verbatim: parts.range).dmono(11).foregroundStyle(Kit.accent)
            if !parts.context.isEmpty { Text(verbatim: parts.context).dmono(11).foregroundStyle(Kit.secondary) }
            if let w = stagedWord(r.st) { chip(w, BackplaneDesign.ok) }
        }
        let buttons = FlowRow {
            ForEach(r.a, id: \.self) { a in
                Button(hunkWord(a)) {
                    if a == "discard" { asking = discard("hunk", f.name, r.h, [], yes: hunkWord(a), place: f.name + " " + parts.range) } else { act(a, f.name, r.h) }
                }
                .buttonStyle(DReviewButton(danger: a == "discard")).disabled(busy).accessibilityIdentifier("data.diff.hunk.\(fi).\(ri)." + a)
            }
        }
        return ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) { words; Spacer(minLength: 8); buttons }
            VStack(alignment: .leading, spacing: 0) { words.padding(.top, 6); HStack { Spacer(minLength: 0); buttons } }
        }
        .padding(.horizontal, 8).frame(maxWidth: .infinity, minHeight: r.a.isEmpty ? 28 : 44, alignment: .leading)
        .background(BackplaneDesign.accent.opacity(0.07)).background(BackplaneDesign.panel)
        .overlay(alignment: .top) { Rectangle().fill(BackplaneDesign.line).frame(height: 1) }
        .overlay(alignment: .bottom) { Rectangle().fill(BackplaneDesign.line).frame(height: 1) }
        .accessibilityElement(children: .contain).accessibilityIdentifier("data.diff.hunk.\(fi).\(ri)")
    }

    /// "⋯ 14 unchanged lines": a stretch put away, opened by a tap.
    private func foldRow(_ fi: Int, _ f: ReviewModel.File, _ x: ReviewModel.Fold) -> some View {
        Button { opened.insert(f.name + ":" + String(x.from)) } label: {
            Text(verbatim: "⋯ " + String(x.count) + " " + Tr.k("gpui.c.dv.unchanged")).dmono(11).foregroundStyle(BackplaneDesign.dim)
                .frame(maxWidth: .infinity, minHeight: 44).background(BackplaneDesign.panel).contentShape(Rectangle())
        }
        .buttonStyle(.plain).accessibilityIdentifier("data.diff.fold.\(fi).\(x.from)")
    }

    /// A code line keeps the height of its text: a 44 pt row would show under half the lines. The press area is 44 pt wide.
    /// One row in one column: the staged bar, the old and new numbers (a tap picks the line), the sign, the coloured text, wrapping; then its comments.
    @ViewBuilder private func unifiedRow(_ p: ReviewModel.Page, _ fi: Int, _ f: ReviewModel.File, _ ri: Int, _ w: CGFloat) -> some View {
        let r = f.lines[ri]
        if r.k == 4 { hunkHead(fi, f, r, ri) }
        else if r.k == 3 { note(r) }
        else {
            let on = pick?.holds(f.name, ri) ?? false
            HStack(alignment: .top, spacing: 0) {
                Rectangle().fill(r.s ? BackplaneDesign.ok : Color.clear).frame(width: 3)
                Button { tap(f, ri) } label: {
                    HStack(spacing: 0) {
                        number(r.o, w, r.k, on)
                        number(r.n, w, r.k, on)
                    }.frame(minWidth: Kit.touch, maxHeight: .infinity, alignment: .topTrailing).background(numberFill(r.k, on)).contentShape(Rectangle())
                }
                .buttonStyle(.plain).accessibilityLabel(lineWord(r.n.isEmpty ? r.o : r.n)).accessibilityValue(changeWord(r.k)).accessibilityAddTraits(on ? .isSelected : [])
                .accessibilityIdentifier("data.diff.line.\(fi).\(ri)")
                sign(r.k)
                codeText(r)
            }
            .fixedSize(horizontal: false, vertical: true)
            .background(on ? BackplaneDesign.accent.opacity(0.13) : Color.clear).background(tint(r.k))
            under(p, r)
        }
    }

    /// One row in two columns: the old side and the new, each wrapping in its half; a header or a note across both; then the comments of both.
    @ViewBuilder private func splitRow(_ p: ReviewModel.Page, _ fi: Int, _ f: ReviewModel.File, _ s: ReviewModel.SplitRow, _ w: CGFloat) -> some View {
        if let full = s.full {
            if full.k == 4 { hunkHead(fi, f, full, s.li) } else { note(full) }
        } else {
            HStack(alignment: .top, spacing: 0) {
                half(fi, f, s.left, s.li, w, old: true)
                Rectangle().fill(BackplaneDesign.line).frame(width: 1)
                half(fi, f, s.right, s.ri, w, old: false)
            }
            .fixedSize(horizontal: false, vertical: true)
            if let l = s.left, s.li != s.ri { under(p, l) }
            if let r = s.right { under(p, r) }
        }
    }

    @ViewBuilder private func half(_ fi: Int, _ f: ReviewModel.File, _ r: ReviewModel.Row?, _ ri: Int, _ w: CGFloat, old: Bool) -> some View {
        if let r {
            let on = pick?.holds(f.name, ri) ?? false
            HStack(alignment: .top, spacing: 0) {
                Rectangle().fill(r.s ? BackplaneDesign.ok : Color.clear).frame(width: 3)
                Button { tap(f, ri) } label: {
                    number(old ? r.o : r.n, w, r.k, on).frame(minWidth: Kit.touch, maxHeight: .infinity, alignment: .topTrailing).background(numberFill(r.k, on)).contentShape(Rectangle())
                }
                .buttonStyle(.plain).accessibilityLabel(lineWord(old ? r.o : r.n)).accessibilityValue(changeWord(r.k)).accessibilityAddTraits(on ? .isSelected : [])
                .accessibilityIdentifier("data.diff.line.\(fi).\(ri)." + (old ? "o" : "n"))
                sign(r.k)
                codeText(r)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(on ? BackplaneDesign.accent.opacity(0.13) : Color.clear).background(tint(r.k))
        } else {
            // the side has no line here
            Rectangle().fill(BackplaneDesign.raised.opacity(0.5)).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func tap(_ f: ReviewModel.File, _ ri: Int) {
        pick = ReviewModel.tap(pick, file: f.name, row: ri, lines: f.lines)
    }

    /// The context stretches of a file that are opened: their `from`.
    private func openedIn(_ file: String) -> Set<Int> {
        Set(opened.compactMap { $0.hasPrefix(file + ":") ? Int($0.dropFirst(file.count + 1)) : nil })
    }

    /// What VoiceOver says of a line number: "Line 12", then whether the line was added or removed.
    private func lineWord(_ n: String) -> String { Int(n).map { Tr.ios_diff_line(n: $0) } ?? n }
    private func changeWord(_ k: Int) -> String { k == 1 ? Tr.k("ios.diff.line.added") : k == 2 ? Tr.k("ios.diff.line.removed") : "" }

    /// One line up or down, for a tap that landed beside the line meant.
    private func nudge(_ k: ReviewModel.Pick, _ f: ReviewModel.File, _ by: Int, _ place: String) -> some View {
        let next = ReviewModel.nudge(k, by: by, lines: f.lines, opened: openedIn(f.name))
        return Button { if let next { pick = next } } label: {
            Image(systemName: by < 0 ? "chevron.up" : "chevron.down").font(.subheadline.weight(.semibold)).dynamicTypeSize(...DynamicTypeSize.accessibility1)
                .foregroundStyle(next == nil ? Kit.tertiary : Kit.accent).frame(width: Kit.touch, height: Kit.touch).contentShape(Rectangle())
        }
        .buttonStyle(.plain).disabled(next == nil)
        .accessibilityLabel(Tr.k(by < 0 ? "ios.diff.pick.up" : "ios.diff.pick.down")).accessibilityValue(streamed(place))
        .accessibilityIdentifier(by < 0 ? "data.diff.sel.up" : "data.diff.sel.down")
    }

    private func number(_ n: String, _ w: CGFloat, _ k: Int, _ on: Bool) -> some View {
        Text(verbatim: n.isEmpty ? " " : n).dmono(10).lineLimit(1)
            .foregroundStyle(on ? BackplaneDesign.text : k == 1 ? BackplaneDesign.ok : k == 2 ? BackplaneDesign.bad : Kit.secondary)
            .frame(width: w, alignment: .trailing).padding(.vertical, 2).padding(.trailing, 3)
    }
    private func numberFill(_ k: Int, _ on: Bool) -> Color {
        on ? BackplaneDesign.accent.opacity(0.34) : k == 1 ? BackplaneDesign.ok.opacity(0.2) : k == 2 ? BackplaneDesign.bad.opacity(0.2) : BackplaneDesign.panel
    }
    private func sign(_ k: Int) -> some View {
        Text(verbatim: k == 1 ? "+" : k == 2 ? "−" : " ").dmono(12).foregroundStyle(k == 1 ? BackplaneDesign.ok : k == 2 ? BackplaneDesign.bad : Kit.secondary)
            .frame(width: 14 * codeSize / 12).padding(.vertical, 1)
    }
    private func tint(_ k: Int) -> Color {
        k == 1 ? BackplaneDesign.ok.opacity(0.12) : k == 2 ? BackplaneDesign.bad.opacity(0.12) : .clear
    }

    /// The line's text in the hub's colours: a kind of word its colour, a changed word on a stronger green or red. It wraps, nothing is cut:
    /// the line's own indentation is the first line's indent, and what wraps goes under it, two characters further in (DReviewCode).
    private func codeText(_ r: ReviewModel.Row) -> some View {
        DReviewCode(text: Self.attributed(r, codeSize))
            .frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 1).padding(.trailing, 8)
    }

    private static func attributed(_ r: ReviewModel.Row, _ size: CGFloat) -> NSAttributedString {
        let font = Mono.uiFont(size: size)
        let ink = UIColor(BackplaneDesign.text)
        let mark = UIColor((r.k == 2 ? BackplaneDesign.bad : BackplaneDesign.ok).opacity(0.38))
        var runs = r.g.isEmpty ? [ReviewModel.Run(0, r.t)] : r.g
        // the leading blanks are the indent, not text: a long first word then stays on the first line, and what wraps hangs under it
        var cols = 0
        while let first = runs.first {
            var t = Substring(first.text)
            while let c = t.first, c == " " || c == "\t" { cols += c == "\t" ? 4 : 1; t = t.dropFirst() }
            if t.isEmpty { runs.removeFirst() } else { runs[0].text = String(t); break }
        }
        let out = NSMutableAttributedString()
        for run in runs {
            var at: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: wordColor(run.kind).map { UIColor($0) } ?? ink]
            if run.changed && r.k != 0 { at[.backgroundColor] = mark }
            out.append(NSAttributedString(string: run.text, attributes: at))
        }
        if out.length == 0 { out.append(NSAttributedString(string: " ", attributes: [.font: font])) }
        let cell = ("0" as NSString).size(withAttributes: [.font: font]).width
        let para = NSMutableParagraphStyle()
        para.lineBreakMode = .byWordWrapping
        para.firstLineHeadIndent = CGFloat(min(cols, 40)) * cell
        // deep code on a narrow screen: what wraps keeps room to be read
        para.headIndent = CGFloat(min(cols, 12) + 2) * cell
        out.addAttribute(.paragraphStyle, value: para, range: NSRange(location: 0, length: out.length))
        return out
    }

    /// 1 keyword, 2 string, 3 comment, 4 number, 5 type, 6 function: the desktop's colours for them.
    private static func wordColor(_ kind: Int) -> Color? {
        switch kind {
        case 1: PhaseColor.input
        case 2: BackplaneDesign.warn
        case 3: Kit.secondary
        case 4: PhaseColor.queued
        case 5: BackplaneDesign.accentText
        case 6: PhaseColor.waiting
        default: nil
        }
    }

    /// A note of the diff ("\ No newline at end of file"), the hub's words.
    private func note(_ r: ReviewModel.Row) -> some View {
        Text(verbatim: Tr.t(r.t)).dmono(11).italic().foregroundStyle(Kit.secondary)
            .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 2)
    }

    // MARK: comments

    /// The comments whose last line a row is.
    @ViewBuilder private func under(_ p: ReviewModel.Page, _ r: ReviewModel.Row) -> some View {
        ForEach(r.c, id: \.self) { id in
            if let c = p.comments.first(where: { $0.id == id }) { card(c, outdated: false) }
        }
    }

    private func who(_ by: String) -> String {
        switch by { case "", "person", "you": Tr.t("You"); case "agent": Tr.t("Agent"); default: by }
    }

    /// A comment on its line: who wrote it, where, whether it waits in the review, was sent or is resolved; its text and replies; what may be
    /// done. A resolved one folds to its first line; one whose lines left the diff is Outdated and keeps the lines it was written on.
    private func card(_ c: ReviewModel.Comment, outdated: Bool) -> some View {
        let edge = c.state == "held" ? BackplaneDesign.warn : c.state == "resolved" ? BackplaneDesign.ok : PhaseColor.input
        let folded = c.state == "resolved" && !shown.contains(c.id)
        return VStack(alignment: .leading, spacing: 6) {
            FlowRow {
                chip(c.state == "held" ? Tr.k("gpui.c.dv.pending") : c.state == "resolved" ? Tr.t("Resolved") : Tr.k("gpui.c.dv.sent"), edge)
                if outdated { chip(Tr.k("gpui.c.dv.outdated"), Kit.secondary) }
                Text(verbatim: who(c.by)).dui(12, weight: .medium).foregroundStyle(BackplaneDesign.text)
                Text(verbatim: dAgo(c.at * 1000)).dui(11).foregroundStyle(Kit.secondary)
                if folded {
                    Button(Tr.t("Show")) { shown.insert(c.id) }.buttonStyle(DReviewLink()).accessibilityIdentifier("data.diff.comment." + c.id + ".show")
                }
            }
            Text(verbatim: c.place).dmono(11).foregroundStyle(BackplaneDesign.dim)
            if !folded {
                if outdated && !c.snip.isEmpty {
                    Text(verbatim: c.snip.split(separator: "\n", omittingEmptySubsequences: false).prefix(8).joined(separator: "\n")).dmono(11).foregroundStyle(BackplaneDesign.dim)
                        .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading).padding(6).dbox(radius: DRadius.pill)
                }
                DataMarkdown(text: c.text, thread: thread.id, baseSize: 13)
                ForEach(c.replies) { r in
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(verbatim: who(r.by)).dui(11, weight: .medium).foregroundStyle(BackplaneDesign.dim)
                            Text(verbatim: dAgo(r.at * 1000)).dui(11).foregroundStyle(Kit.secondary)
                        }
                        DataMarkdown(text: r.text, thread: thread.id, baseSize: 13)
                    }
                    .padding(.leading, 10).overlay(alignment: .leading) { Rectangle().fill(BackplaneDesign.line).frame(width: 1) }
                }
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        if c.state == "resolved" {
                            Button(Tr.t("Hide")) { shown.remove(c.id) }.buttonStyle(DReviewButton()).accessibilityIdentifier("data.diff.comment." + c.id + ".hide")
                            Button(Tr.t("Reopen")) { code("reopen", ["id": c.id], done: "") }.buttonStyle(DReviewButton()).accessibilityIdentifier("data.diff.comment." + c.id + ".reopen")
                        } else {
                            Button(Tr.t("Reply")) { draft = DReviewDraft(kind: .reply, comment: c.id, place: c.place) }
                                .buttonStyle(DReviewButton()).accessibilityIdentifier("data.diff.comment." + c.id + ".reply")
                            if c.state == "held" {
                                Button(Tr.t("Edit")) { draft = DReviewDraft(kind: .edit, comment: c.id, place: c.place, text: c.text) }
                                    .buttonStyle(DReviewButton()).accessibilityIdentifier("data.diff.comment." + c.id + ".edit")
                                Button(Tr.k("gpui.c.dv.send.now")) { code("send", ["ids": [c.id]], done: Tr.k("gpui.c.dv.comment.sent")) }
                                    .buttonStyle(DReviewButton()).accessibilityIdentifier("data.diff.comment." + c.id + ".send")
                            }
                            Button(Tr.t("Resolve")) { code("resolve", ["id": c.id], done: "") }.buttonStyle(DReviewButton()).accessibilityIdentifier("data.diff.comment." + c.id + ".resolve")
                        }
                        // the one that loses the comment stands apart from the rest
                        Button(Tr.t("Delete")) { code("drop", ["id": c.id], done: "") }.buttonStyle(DReviewButton(danger: true)).padding(.leading, 10).accessibilityIdentifier("data.diff.comment." + c.id + ".delete")
                    }
                }
            }
        }
        .padding(.horizontal, 10).padding(.top, 8).padding(.bottom, folded ? 8 : 2)
        .frame(maxWidth: 760, alignment: .leading)
        // the page's ground, not the panel's: a code span of the comment (drawn on the raised grey) shows on it
        .background(BackplaneDesign.background, in: RoundedRectangle(cornerRadius: DRadius.control))
        .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1))
        .overlay(alignment: .leading) { Rectangle().fill(edge).frame(width: 3).padding(.vertical, 6) }
        .opacity(c.state == "resolved" ? 0.8 : 1)
        .padding(.horizontal, 8).padding(.vertical, 6)
        .frame(maxWidth: .infinity, alignment: .leading).background(BackplaneDesign.panel)
        .accessibilityElement(children: .contain).accessibilityIdentifier("data.diff.comment." + c.id)
    }

    // MARK: the picked lines

    /// The lines picked: where they are, Comment, what may be done to the changed lines among them, and Clear.
    @ViewBuilder private func pickBar(_ p: ReviewModel.Page) -> some View {
        if let k = pick, let f = p.files.first(where: { $0.name == k.file }) {
            let at = ReviewModel.commentAnchor(f.lines, k.a, k.b)
            let target = ReviewModel.lineTarget(f.lines, k.a, k.b)
            let place = at.map { ReviewModel.place(f.name, $0) } ?? f.name
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 0) {
                    ScrollView(.horizontal, showsIndicators: false) {
                        Text(verbatim: place).dmono(11).foregroundStyle(Kit.ink)
                            .accessibilityIdentifier("data.diff.sel.place")
                    }.defaultScrollAnchor(.trailing).fixedSize(horizontal: false, vertical: true)
                        .padding(.leading, 12).padding(.trailing, 8)
                    nudge(k, f, -1, place)
                    nudge(k, f, 1, place)
                }.padding(.trailing, 4)
                if k.a == k.b {
                    Text(Tr.k("gpui.c.dv.hint.pick")).dui(11).foregroundStyle(Kit.secondary).padding(.horizontal, 12)
                }
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 12) {
                        if let at {
                            Button(Tr.t("Comment")) { draft = DReviewDraft(kind: .lines(file: f.name, anchor: at), place: place) }
                                .buttonStyle(DReviewButton(primary: true)).accessibilityIdentifier("data.diff.sel.comment")
                        }
                        if let t = target {
                            ForEach(t.acts, id: \.self) { a in
                                Button(linesWord(a)) {
                                    if a == "discard" { asking = discard("lines", f.name, t.hunk, t.lines, yes: linesWord(a), place: place) } else { act(a, f.name, t.hunk, t.lines) }
                                }
                                .buttonStyle(DReviewButton(danger: a == "discard")).disabled(busy).accessibilityIdentifier("data.diff.sel." + a)
                            }
                        }
                        Button(Tr.t("Clear")) { pick = nil }.buttonStyle(DReviewButton()).accessibilityIdentifier("data.diff.sel.clear")
                    }.padding(.horizontal, 8)
                }
            }
            .background(BackplaneDesign.panel).accessibilityElement(children: .contain).accessibilityIdentifier("data.diff.sel")
        }
    }
}

/// A line of code as a label: SwiftUI's Text has no hanging indent, a paragraph style has (first line at the code's own indentation, what
/// wraps two characters further in).
private struct DReviewCode: UIViewRepresentable {
    let text: NSAttributedString
    func makeUIView(context: Context) -> UILabel {
        let l = UILabel()
        l.numberOfLines = 0; l.lineBreakMode = .byWordWrapping; l.backgroundColor = .clear
        l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal); l.setContentHuggingPriority(.defaultLow, for: .horizontal)
        l.setContentCompressionResistancePriority(.required, for: .vertical); l.setContentHuggingPriority(.required, for: .vertical)
        return l
    }
    func updateUIView(_ l: UILabel, context: Context) { if l.attributedText != text { l.attributedText = text } }
    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UILabel, context: Context) -> CGSize? {
        let given = proposal.width.flatMap { $0.isFinite && $0 > 0 ? $0 : nil }
        let fit = uiView.sizeThatFits(CGSize(width: given ?? 10_000, height: .greatestFiniteMagnitude))
        return CGSize(width: given ?? ceil(fit.width), height: ceil(fit.height))
    }
}

/// A code review sent from the Diff page, in the thread (a note with `card: "review"`): its heading ("Code review" strong, "· 1 comment on
/// 1 file" dim) and the whole of it as Markdown (each place as code, the lines as a diff block that scrolls sideways, the comment), never cut.
struct DataReviewNote: View {
    let entry: DEntry
    let thread: String
    let copy: [DCopyPiece]?
    let allowRelativePaths: Bool
    var body: some View {
        let label = Tr.t(entry.label)
        let dot = label.range(of: " · ")
        VStack(alignment: .leading, spacing: 8) {
            if !label.isEmpty {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Image(systemName: "text.bubble").font(.system(size: 12, weight: .semibold)).foregroundStyle(PhaseColor.input)
                    Text(verbatim: dot.map { String(label[..<$0.lowerBound]) } ?? label).dui(14, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1).layoutPriority(1)
                    if let dot { Text(verbatim: "· " + String(label[dot.upperBound...])).dui(12).foregroundStyle(BackplaneDesign.dim).lineLimit(2) }
                    Spacer(minLength: 0)
                }
            }
            DataMarkdown(text: entry.text, thread: thread, entry: entry.id, copy: copy, baseSize: 13, allowRelativePaths: allowRelativePaths)
            Text(verbatim: dStamp(entry.at)).dmono(11).foregroundStyle(Kit.secondary)
        }
        .padding(.leading, 14).padding(.trailing, 10).padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.control))
        .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1))
        .overlay(alignment: .leading) { Rectangle().fill(PhaseColor.input).frame(width: 3).padding(.vertical, 6) }
        .padding(.vertical, 4)
        .accessibilityElement(children: .contain).accessibilityIdentifier("data.entry.review")
    }
}

/// The comment being written: where it goes, a Markdown field, Add to review and Send now (a reply posts, an edit saves).
struct DataReviewComposer: View {
    let draft: DReviewDraft
    /// comments already waiting in the review
    let held: Int
    /// the text, and whether to send it now
    let done: (String, Bool) async throws -> Void
    @State private var save = ReviewModel.CommentSave()
    private func submit(_ send: Bool) {
        guard !empty, save.begin() else { return }
        let words = text
        Task {
            do {
                try await done(words, send)
                if save.finish(error: nil) { dismiss() }
            } catch { _ = save.finish(error: error.localizedDescription) }
        }
    }
    @State private var text = ""
    @FocusState private var typing: Bool
    @Environment(\.dismiss) private var dismiss
    private var empty: Bool { text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    var body: some View {
        GeometryReader { bounds in
            ScrollView {
                composer.frame(minHeight: bounds.size.height, alignment: .topLeading)
            }
        }
        .chatSurface(BackplaneDesign.panel)
        .onAppear { if text.isEmpty { text = draft.text }; typing = true }
        .presentationDetents([.medium, .large]).dataSheet()
        .accessibilityElement(children: .contain).accessibilityIdentifier("data.diff.composer")
    }

    private var composer: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text(verbatim: draft.kind == .edit ? Tr.k("gpui.c.dv.edit.comment") : draft.kind == .reply ? Tr.t("Reply") : Tr.t("Comment")).dui(15, weight: .semibold).foregroundStyle(BackplaneDesign.text)
                Spacer(minLength: 0)
                Button(Tr.t("Cancel")) { dismiss() }.buttonStyle(DReviewLink()).accessibilityIdentifier("data.diff.composer.cancel")
            }
            if let reason = save.refusal { Text(verbatim: reason).dui(13).foregroundStyle(BackplaneDesign.bad).textSelection(.enabled) }
            ScrollView(.horizontal, showsIndicators: false) {
                Text(verbatim: draft.place).dmono(12).foregroundStyle(Kit.secondary)
                    .accessibilityIdentifier("data.diff.composer.place")
            }.defaultScrollAnchor(.trailing).fixedSize(horizontal: false, vertical: true)
            ZStack(alignment: .topLeading) {
                TextEditor(text: $text).dui(15).scrollContentBackground(.hidden).padding(6).focused($typing).disabled(save.busy).accessibilityIdentifier("data.diff.composer.text")
                if text.isEmpty {
                    Text(Tr.k("gpui.c.dv.placeholder")).dui(15).foregroundStyle(Kit.secondary).padding(.horizontal, 11).padding(.vertical, 14).allowsHitTesting(false)
                }
            }
            .frame(minHeight: 120, maxHeight: .infinity).dbox(BackplaneDesign.accent)
            if case .lines = draft.kind {
                Text(Tr.k("gpui.c.dv.write.hint")).dui(11).foregroundStyle(Kit.secondary)
            }
            FlowRow(spacing: 8) {
                if case .lines = draft.kind {
                    Button(Tr.k("gpui.c.dv.send.now")) { submit(true) }.buttonStyle(.kitPlain).disabled(empty || save.busy).accessibilityIdentifier("data.diff.composer.send")
                }
                Button(draft.kind == .edit ? Tr.t("Save") : draft.kind == .reply ? Tr.t("Reply") : Tr.k("gpui.c.dv.add")) { submit(false) }
                    .buttonStyle(.kitFilled).disabled(empty || save.busy).accessibilityIdentifier("data.diff.composer.add")
            }
        }
        .padding(16)
    }
}
