import SwiftUI

// A conversation's rows: what the person said, what the agent said, and what it did in between.
// Words stand on the page; only the person's own message has a surface. Work is one quiet line until it is opened.

/// The conversation's own sizes.
enum ChatType {
    /// DataMarkdown's base: prose is a size up (15), the same as the person's words.
    static let words: CGFloat = 14
    static let bubble: CGFloat = 18
}

struct FoldScrollKey: EnvironmentKey {
    static let defaultValue: ScrollViewProxy? = nil
}
extension EnvironmentValues {
    var foldScroll: ScrollViewProxy? {
        get { self[FoldScrollKey.self] }
        set { self[FoldScrollKey.self] = newValue }
    }
}

private struct FoldCollapse: View {
    let target: String
    let close: () -> Void
    @Environment(\.foldScroll) private var scroll

    var body: some View {
        Button {
            close()
            // Let the stack shrink first. With no anchor SwiftUI moves only
            // far enough to reveal the summary if it was offscreen.
            DispatchQueue.main.async { scroll?.scrollTo(target) }
        } label: {
            HStack(spacing: 8) {
                Image(systemName: "chevron.up").font(.system(size: 11)).frame(width: 12)
                Text(Tr.k("gpui.c.term.collapse")).dui(13)
            }.foregroundStyle(Kit.secondary).padding(.horizontal, 10).frame(minHeight: 44).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityIdentifier("data.collapse." + target)
    }
}

/// A run of work (thoughts, tool calls, design changes) as one quiet line: what kind, how much, and while it runs what it is doing now.
struct DataFoldRow: View {
    let client: DataClient
    let thread: String
    let fold: DFold
    @Binding var openRuns: Set<String>
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private var open: Bool { openRuns.contains(fold.id) }
    private var symbol: String {
        ChatRowModel.symbol(tools: fold.items.filter { $0.kind == "tool" }.map { $0.tool?.name ?? "" },
                            steps: fold.items.filter { $0.kind == "step" }.count, live: fold.live)
    }

    private var line: some View {
        HStack(spacing: 8) {
            ZStack {
                if fold.live { DWorkingSquare(still: reduceMotion).frame(width: WorkingSquare.side, height: WorkingSquare.side) }
                else { Image(systemName: symbol).font(.system(size: 12)).foregroundStyle(Kit.tertiary) }
            }.frame(width: 18)
            Text(Tr.t(fold.label)).dui(13).foregroundStyle(fold.live ? Kit.ink : Kit.secondary).lineLimit(1)
            Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold)).foregroundStyle(Kit.tertiary)
                .rotationEffect(.degrees(open ? 90 : 0))
            Spacer(minLength: 0)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(reduceMotion ? nil : .snappy(duration: 0.2)) { DataFold.toggle(fold.id, in: &openRuns) }
            } label: { line.dTapArea(height: 36) }
            .buttonStyle(.plain).dChromeCap().accessibilityLabel(streamed(Tr.t(fold.label))).accessibilityValue(Tr.t(open ? "open" : "shut")).accessibilityIdentifier("data.fold." + fold.id)
            if open { opened }
        }.accessibilityIdentifier("data.entry.tool")
    }

    private var opened: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(fold.items) { e in
                if DataFold.isThought(e) {
                    let key = "thought:" + e.id
                    DataThoughtRow(client: client, thread: thread, entry: e, open: Binding(
                        get: { openRuns.contains(key) },
                        set: { if $0 { openRuns.insert(key) } else { openRuns.remove(key) } }
                    ))
                } else { DataToolRow(entry: e, thread: thread) }
            }
            if DataFold.needsCollapse(fold.items) {
                FoldCollapse(target: "fold:" + fold.id) { DataFold.toggle(fold.id, in: &openRuns) }
            }
        }
        .padding(.leading, 17).padding(.top, 4)
        .overlay(alignment: .leading) { Capsule().fill(Kit.hairline).frame(width: 2).padding(.leading, 8) }
    }
}

extension DEntry {
    /// The entries as the conversation shows them: nothing said twice, and a reply that is the turn's error marked as one (ChatRowModel.once).
    static func once(_ all: [DEntry]) -> [DEntry] {
        let told = ChatRowModel.once(all.map { e -> ChatRowModel.Line in
            switch e.kind {
            case "user": .init(id: e.id, kind: .user)
            case "assistant": .init(id: e.id, kind: .reply, words: e.text)
            case "ask": .init(id: e.id, kind: .ask)
            case "tool": .init(id: e.id, kind: e.tone == "error" ? .other : .tool, words: e.tool?.name ?? "")
            case "note" where e.tone == "error" && e.label == "result": .init(id: e.id, kind: .turnError, words: e.text)
            default: .init(id: e.id, kind: .other)
            }
        })
        guard !told.gone.isEmpty || !told.failed.isEmpty else { return all }
        return all.compactMap { e in
            if told.gone.contains(e.id) { return nil }
            guard told.failed.contains(e.id) else { return e }
            var e = e; e.tone = "error"; return e
        }
    }
}

/// The time, over the first message of a stretch (ChatRowModel.stamped); every message's own time is in its long-press menu.
struct ChatStamp: View {
    let at: Int
    var body: some View {
        Text(dStamp(at)).dui(11, weight: .medium).monospacedDigit().foregroundStyle(Kit.tertiary)
            .frame(maxWidth: .infinity).padding(.top, 6).dChromeCap().accessibilityIdentifier("data.stamp")
    }
}

/// What stands under a thread's messages: the reply still being written, or what an empty thread says; "Working…"; the end to scroll to.
/// It alone reads `client.paras`, so a new paragraph does not run the thread's view, and every message in it, again.
struct DThreadTail: View {
    let client: DataClient; let thread: String; let empty, working: Bool
    let follow: () -> Void // more of the reply is here: a reader at the end stays there
    var body: some View {
        let paras = client.paras(thread)
        VStack(alignment: .leading, spacing: 8) { // (as between the messages)
            ForEach(paras) { DParaRow(client: client, thread: thread, para: $0) }
            if !paras.isEmpty { EmptyView() }
            else if empty && client.loadedThreads.contains(thread) { Text(Tr.t("Start a conversation.")).dui(15).foregroundStyle(Kit.secondary).padding(.top, 40).frame(maxWidth: .infinity, alignment: .leading) }
            else if empty { DLoading(text: Tr.t(client.conn == .online ? "Loading…" : "Connecting to the hub…")).padding(.top, 40) }
            if working { DWorkingRow() }
            // Include the six-point inset in the scroll target so a later
            // content-size clamp lands at the same offset as scrollTo.
            Color.clear.frame(height: 7).id("end")
        }
        .onChange(of: paras) { _, _ in follow() }
    }
}

/// A reply still being written: a message's Markdown (streamer mode included) in the message's place, with no footer and no menu.
private struct DParaRow: View {
    let client: DataClient; let thread: String; let para: LivePara
    var body: some View {
        let relative = dThreadAllowsRelativePaths(client, thread)
        VStack(alignment: .leading, spacing: 6) { // (as between a message's blocks)
            ForEach(Array(para.pieces.enumerated()), id: \.offset) { _, text in DataMarkdown(text: text, thread: thread, baseSize: ChatType.words, allowRelativePaths: relative) }
        }
        .padding(.vertical, 4).frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain).accessibilityIdentifier("data.para")
    }
}

@MainActor func dThreadAllowsRelativePaths(_ client: DataClient, _ thread: String) -> Bool {
    guard let p = client.threads.first(where: { $0.id == thread })?.project else { return false }
    return !p.isEmpty && p != "_chats" && p != "scratch" && !p.hasPrefix("_")
}

/// A thought the agent sent (data/1 `folds`, #1325): shut, its first line beside a chevron, as Settings' Show thinking says ("folded"); a tap opens the
/// whole of it as Markdown, selectable, and shuts it again. The desktop's screens/thought.rs.
struct DataThoughtRow: View {
    let client: DataClient
    let thread: String
    let entry: DEntry
    @Binding var open: Bool
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Button { open.toggle() } label: {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: "brain").font(.system(size: 11)).foregroundStyle(Kit.tertiary).frame(width: 16)
                    if open { Text(Tr.t(entry.label.isEmpty ? "thinking" : entry.label)).dui(13, weight: .medium).foregroundStyle(Kit.secondary) }
                    else { Text(DataFold.thoughtLine(entry.text)).dui(13).italic().foregroundStyle(Kit.secondary).lineLimit(1) }
                    Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold)).foregroundStyle(Kit.tertiary).rotationEffect(.degrees(open ? 90 : 0))
                    Spacer(minLength: 0)
                }.frame(minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityLabel(streamed(Tr.t("thinking") + ": " + DataFold.thoughtLine(entry.text))).accessibilityValue(Tr.t(open ? "open" : "shut")).accessibilityIdentifier("data.thought." + entry.id)
            if open {
                DataMarkdown(text: entry.text, thread: thread, entry: entry.id, images: [], copy: Copyable.list(entry.copy, hubHasCopy: client.has("copy")), allowRelativePaths: dThreadAllowsRelativePaths(client, thread), links: entry.links)
                    .padding(.leading, 24)
                    .accessibilityIdentifier("data.thought.body")
                if DataFold.detailLines(entry.text) >= 8 {
                    FoldCollapse(target: "thought:" + entry.id) { open = false }.padding(.leading, 12)
                }
            }
        }.frame(maxWidth: .infinity, alignment: .leading).accessibilityElement(children: .contain).accessibilityIdentifier("data.entry.thought").id("thought:" + entry.id)
    }
}

struct DataToolRow: View {
    let entry: DEntry
    let thread: String
    @State private var whole = false
    @Environment(\.dataSubThread) private var subThread
    private var name: String { entry.kind == "step" ? "" : entry.tool?.name ?? "tool" }
    private var symbol: String { entry.kind == "step" ? "square.and.pencil" : ChatRowModel.symbol(tool: name) }
    private var icon: some View { Image(systemName: symbol).font(.system(size: 11)).foregroundStyle(Kit.tertiary).frame(width: 16).accessibilityHidden(true) }
    private var what: String { entry.kind == "step" ? Tr.t(entry.label.isEmpty ? "Design change" : entry.label) : (entry.tool?.summary ?? "").isEmpty ? "" : entry.text }
    var body: some View {
        // an Agent call opens its subagent's own view (feature subview)
        if let sub = entry.tool?.sub, !sub.isEmpty, !subThread.isEmpty {
            NavigationLink(value: DSubRoute(thread: subThread, key: sub)) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    icon
                    Text(name).dui(12, weight: .semibold).foregroundStyle(Kit.ink)
                    Text(what).dui(13).foregroundStyle(Kit.secondary).lineLimit(2)
                    Spacer(minLength: 0)
                    Text(Tr.k("ios.handoff.open")).dui(13, weight: .medium).foregroundStyle(Kit.accent); Image(systemName: "chevron.right").font(.system(size: 11)).foregroundStyle(Kit.accent)
                }.frame(minHeight: 44).contentShape(Rectangle())
            }.buttonStyle(.plain).accessibilityIdentifier("data.tool.sub.\(sub)")
        } else {
            VStack(alignment: .leading, spacing: 0) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    icon
                    if !name.isEmpty { Text(name).dui(12, weight: .semibold).foregroundStyle(Kit.ink) }
                    #if DEBUG && targetEnvironment(simulator)
                    if LinkGate.active?.candidate == true {
                        DLinkText(text: what, size: 12, mono: true, thread: thread, links: entry.links)
                            .foregroundStyle(Kit.secondary).lineLimit(whole ? nil : 3)
                    } else {
                        Text(what).dmono(12).foregroundStyle(Kit.secondary).lineLimit(whole ? nil : 3).textSelection(.enabled)
                    }
                    #else
                    Text(what).dmono(12).foregroundStyle(Kit.secondary).lineLimit(whole ? nil : 3).textSelection(.enabled)
                    #endif
                    if !subThread.isEmpty, ["read","edit","write","read_file","write_file"].contains(name.lowercased()), !what.isEmpty, !what.contains("\n") {
                        EditorMenu(client: DataClient.shared, thread: subThread, path: what, link: true)
                    }
                    Spacer(minLength: 0)
                }.padding(.vertical, 3).contentShape(Rectangle()).onTapGesture { whole.toggle() }
                if whole && DataFold.detailLines(what) >= 8 {
                    FoldCollapse(target: "tool:" + entry.id) { whole = false }.padding(.leading, 12)
                }
            }.id("tool:" + entry.id)
        }
    }
}

/// A message's time: the clock today, the day too on another (in the app's language), adding the year when it differs from the current local year.
func dStamp(_ ms: Int) -> String { dStampFormat(ms: ms) }

struct DataEntryRow: View {
    let client: DataClient
    let thread: String
    let entry: DEntry
    var goTo: (String) -> Void = { _ in }   // a reply's chip: to the message it answers
    var reply: (DReplyRef) -> Void = { _ in }   // Reply on this message (feature `reply`): the composer's strip
    @State private var restoring: DRestore?   // Restore to before this, pressed: its confirm is up
    @State private var deleting = false   // Delete message, pressed: its confirm is up
    @State private var selecting = false   // Select text, pressed: the words stand selectable (SelectText.swift)
    @ScaledMetric(relativeTo: .footnote) private var said: CGFloat = 15   // DLinkText's size
    @State private var noteOpen = false   // a long hub note (the worktree, uncommitted design files) opened whole by a tap
    @Environment(\.duoDense) private var dense
    @Environment(\.colorSchemeContrast) private var contrast
    /// Sent by voice a moment ago: Undo stands under it.
    private var undoable: Bool {
        guard let r = client.voice.recent, r.thread == thread else { return false }
        return entry.clientId == r.cid || entry.id == r.cid || entry.id == "local:" + r.cid
    }
    /// A sent message has a line under it only when there is something to say: how it was spoken, that it is on its way, or that it did not go.
    private var hasFoot: Bool { entry.sending || entry.failed || entry.voice != nil || undoable }
    private var noteLong: Bool { entry.text.count > 90 || entry.text.contains("\n") }

    /// The message a Reply here answers, when the hub takes replies
    private var replyRef: DReplyRef? { client.has("reply") ? ReplyDraft.of(id: entry.id, kind: entry.kind, text: entry.text, live: entry.live) : nil }
    // long-press: Reply, Copy and Select text; none while its words are being selected (the handles need the touch)
    @ViewBuilder private func menu(select: Bool = true) -> some View {
        if !dStamp(entry.at).isEmpty { Text(dStamp(entry.at)) }
        if let r = replyRef { Button(Tr.t("Reply"), systemImage: "arrowshape.turn.up.left") { reply(r) }.accessibilityIdentifier("data.entry.reply.menu") }
        if !entry.text.isEmpty { Button(Tr.t("Copy"), systemImage: "doc.on.doc") { UIPasteboard.general.string = entry.text } }
        if select, !entry.live, !entry.text.isEmpty { DSelectButton(on: $selecting) }
        // Delete message (feature `delete`): asked first; the hub deletes it everywhere
        if canDelete { Button(Tr.t("Delete message"), systemImage: "trash", role: .destructive) { deleting = true }.accessibilityIdentifier("data.entry.delete") }
    }
    /// Delete is offered on the person's and the agent's logged messages, when the hub takes deletes
    private var canDelete: Bool { client.has("delete") && MessageDelete.of(id: entry.id, kind: entry.kind, live: entry.live, sending: entry.sending) }
    var body: some View {
        Group { row }
            .confirmationDialog(Tr.t("Delete this message?"), isPresented: $deleting, titleVisibility: .visible) {
                Button(Tr.t("Delete"), role: .destructive) { Task { await client.deleteMessage(thread, entry.id) } }.accessibilityIdentifier("data.entry.delete.yes")
                Button(Tr.t("Cancel"), role: .cancel) {}
            } message: { Text(Tr.t("It is removed from this conversation on every device. An agent that already read it still remembers it.")) }
    }
    @ViewBuilder private var row: some View {
        switch entry.kind {
        case "user":
            HStack(alignment: .bottom) { Spacer(minLength: 44)
                VStack(alignment: .trailing, spacing: 3) {
                    if let r = entry.replyTo {
                        Button { goTo(r.id) } label: { Text(Tr.gpui_b_in_reply_to(quote: r.quote)).dui(12).foregroundStyle(Kit.secondary).lineLimit(1).truncationMode(.tail) }
                            .buttonStyle(.plain).accessibilityIdentifier("data.entry.replyto")
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(Array(entry.localImages.enumerated()), id: \.offset) { _, d in DataLocalImage(data: d) }
                        if entry.localImages.isEmpty { ForEach(entry.attachments) { a in DataAttachmentImage(client: client, attachment: a) } }
                        ForEach(entry.attached, id: \.self) { f in
                            if VideoMedia.isVideo(name: f.name) {
                                DataVideoChip(client: client, file: f, thread: thread).accessibilityIdentifier("data.entry.video")
                            } else {
                                DataFileChip(name: f.name).accessibilityIdentifier("data.entry.file")
                                DFileActions(file: f, thread: thread)
                            }
                        }
                        if selecting { DSelectText(text: DSelectable.plain(streamed(entry.text), size: said, color: Kit.ink), on: $selecting, fill: false) }
                        else if !entry.text.isEmpty {
                            // its reference words as pills in the words' place (feature skillrefs); a message without one is drawn as before
                            let refs = client.has("skillrefs") ? entry.pills : [:]
                            if refs.isEmpty || streamed(entry.text) != entry.text { DLinkText(text: entry.text, thread: thread, links: entry.links).foregroundStyle(Kit.ink).lineSpacing(3) }
                            else { DSkillText(text: entry.text, refs: refs, links: entry.links, thread: thread, open: { client.openRef($0) }) }
                        }
                    }.padding(.horizontal, 13).padding(.vertical, dense ? 7 : 9)
                    .background(Kit.card, in: RoundedRectangle(cornerRadius: ChatType.bubble, style: .continuous))
                    .clipShape(RoundedRectangle(cornerRadius: ChatType.bubble, style: .continuous))
                    .overlay { if contrast == .increased { RoundedRectangle(cornerRadius: ChatType.bubble, style: .continuous).strokeBorder(Kit.secondary, lineWidth: 1) } }
                    .contentShape(.contextMenuPreview, RoundedRectangle(cornerRadius: ChatType.bubble, style: .continuous))
                    // long-press: Reply, Copy, and Restore to before this when the hub has the snapshot before the turn this message started
                    .contextMenu { if !selecting { menu(); if let r = entry.restore { Button(Tr.t("Restore to before this"), systemImage: "clock.arrow.circlepath") { restoring = r }.accessibilityIdentifier("data.entry.restore") } } }
                    .confirmationDialog(Tr.t("Restore the project to before this message?"), isPresented: Binding(get: { restoring != nil }, set: { if !$0 { restoring = nil } }), titleVisibility: .visible, presenting: restoring) { r in
                        Button(Tr.t("Restore"), role: .destructive) { Task { await client.restore(thread, r) } }
                        Button(Tr.t("Cancel"), role: .cancel) {}
                    } message: { r in Text(r.info + "\n" + Tr.t("Restoring makes a new commit. The project as it is now is kept as a commit too.")) }
                    if !entry.launched.isEmpty {
                        DataLaunchedPills(client: client, thread: thread, items: entry.launched)
                    }
                    if hasFoot { HStack(spacing: 6) {
                        // spoken: the mic, and how sure the engine was (edited when typed in); just sent by voice: Undo, for a moment
                        if let v = entry.voice {
                            Image(systemName: "mic").font(.system(size: 10)).foregroundStyle(Kit.tertiary)
                                .accessibilityLabel(streamed(Tr.voice_mark_tip(stt: v.stt, conf: String(Int((v.conf ?? 0) * 100))) + (v.edited ? " · " + Tr.t("edited") : ""))).accessibilityIdentifier("data.entry.voice")
                            if let c = v.conf { Text("\(Int(c * 100))%" + (v.edited ? " · " + Tr.t("edited") : "")).dui(11).monospacedDigit().foregroundStyle(Kit.tertiary) }
                        }
                        if undoable {
                            Button(Tr.t("Undo")) { client.voice.unsend() }.dui(12, weight: .medium).foregroundStyle(Kit.accent).accessibilityIdentifier("data.entry.undo")
                        }
                        if entry.sending { Text(Tr.t("Sending…")).dui(12).foregroundStyle(Kit.tertiary) }
                        else if entry.failed {
                            Button(Tr.t("Not sent · Retry")) { client.retry(thread, entry) }.dui(12, weight: .medium).foregroundStyle(Kit.bad).accessibilityIdentifier("data.entry.retry")
                            // apart: one of the two cannot be undone
                            Button(Tr.t("Remove")) { client.removeNotSent(thread, entry) }.dui(12, weight: .medium).foregroundStyle(Kit.secondary).padding(.leading, 10).accessibilityIdentifier("data.entry.remove")
                        }
                    }.dChromeCap() }
                }
            }.padding(.top, dense ? 6 : 10).padding(.bottom, dense ? 2 : 4).modifier(DReplySwipe(ref: replyRef, on: !selecting, reply: reply)).accessibilityIdentifier("data.entry.user")
        case "assistant":
            if let push = entry.push, !push.items.isEmpty {
                DataPushCard(client: client, thread: thread, entry: entry, push: push)
                    .contentShape(Rectangle()).contextMenu { menu(select: false) }.modifier(DReplySwipe(ref: replyRef, reply: reply))
                    .accessibilityElement(children: .contain).accessibilityIdentifier("data.entry.push")
            } else {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
            if entry.tone == "error" { Image(systemName: "exclamationmark.triangle").font(.system(size: 13)).foregroundStyle(Kit.bad).accessibilityLabel(Tr.t("failed")) }
            VStack(alignment: .leading, spacing: 4) {
                DataMarkdown(text: entry.text, thread: thread, entry: entry.imageEntry.isEmpty ? entry.id : entry.imageEntry, images: entry.live ? [] : entry.images, copy: Copyable.list(entry.copy, hubHasCopy: client.has("copy")), textColor: entry.tone == "error" ? Kit.bad : BackplaneDesign.text, toneKey: entry.tone == "error" ? "bad" : "text", baseSize: ChatType.words, allowRelativePaths: dThreadAllowsRelativePaths(client, thread), links: entry.links, selecting: $selecting)
                // the pictures the reply names (the hub lists them as attachments); tap for the full size
                ForEach(entry.attachments) { a in DataAttachmentImage(client: client, attachment: a) }
                ForEach(entry.files.filter { $0.open == "download" || VideoMedia.isVideo(name: $0.name) }, id: \.path) { f in
                    let file = DAttachedFile(name: f.name, path: f.path)
                    if VideoMedia.isVideo(name: f.name) {
                        DataVideoChip(client: client, file: file, thread: thread)
                    } else {
                        DataFileChip(name: f.name)
                        DFileActions(file: file, thread: thread)
                    }
                }
                if !entry.launched.isEmpty {
                    DataLaunchedPills(client: client, thread: thread, items: entry.launched)
                }
            }
            }.padding(.vertical, dense ? 2 : 4).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle()).contextMenu { if !selecting { menu() } }.modifier(DReplySwipe(ref: replyRef, on: !selecting, reply: reply))
            .accessibilityElement(children: .contain).accessibilityIdentifier("data.entry.assistant")
            }
        case "tool", "step":
            DataToolRow(entry: entry, thread: thread).accessibilityIdentifier("data.entry.tool")
        case "ask":
            DataAskCard(client: client, thread: thread, entry: entry)
        case "term" where client.has("terms") && entry.term != nil:
            DataTermCard(client: client, info: entry.term!)
        case "handoff" where entry.handoff != nil:
            DataHandoffCard(client: client, thread: thread, handoff: entry.handoff!)
        case "note" where entry.card == "review":
            // a code review sent from the Diff page: its heading and the whole of it, never cut
            DataReviewNote(entry: entry, thread: thread, copy: Copyable.list(entry.copy, hubHasCopy: client.has("copy")), allowRelativePaths: dThreadAllowsRelativePaths(client, thread))
        default:
            if entry.label == "exit" || (entry.tone == "error" && entry.text.localizedCaseInsensitiveContains("exited with code")) {
                let code = entry.text.components(separatedBy: CharacterSet.decimalDigits.inverted).last(where: { !$0.isEmpty }) ?? ""
                let exitTag = code.isEmpty ? "" : "\(Tr.t("exit")) \(code)"
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.triangle").font(.system(size: 13)).foregroundStyle(Kit.warn)
                    Text(Tr.t("Agent stopped unexpectedly")).dui(13).foregroundStyle(Kit.secondary)
                    if !exitTag.isEmpty { Text(exitTag).dui(12).foregroundStyle(Kit.tertiary) }
                    Spacer(minLength: 0)
                }.padding(.vertical, 4)
            } else {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: entry.tone == "error" ? "exclamationmark.triangle" : "info.circle")
                    .font(.system(size: 13))
                    .foregroundStyle(entry.tone == "error" ? Kit.bad : Kit.tertiary)
                    .padding(.top, 2)
                VStack(alignment: .leading, spacing: 2) {
                    if !entry.label.isEmpty, entry.label != "result" { Text(Tr.t(entry.label)).dui(12, weight: .medium).foregroundStyle(Kit.tertiary) }
                    if entry.text.contains("`") || !(entry.copy ?? []).isEmpty {
                        DataMarkdown(text: Tr.t(entry.text), thread: thread, copy: Copyable.list(entry.copy, hubHasCopy: client.has("copy")),
                                     textColor: entry.tone == "error" ? Kit.bad : Kit.secondary,
                                     toneKey: entry.tone == "error" ? "bad" : "dim", baseSize: 13, mono: false, allowRelativePaths: dThreadAllowsRelativePaths(client, thread))
                    } else {
                        DLinkText(text: Tr.t(entry.text), size: 13, thread: thread)
                    }
                }
                Spacer(minLength: 0)
            }.foregroundStyle(entry.tone == "error" ? Kit.bad : Kit.secondary).padding(.vertical, 4)
            // wrap up to 3 lines instead of truncating with "…"; a tap opens longer notes whole
            .lineLimit(noteLong && !noteOpen ? 3 : nil)
            .contentShape(Rectangle())
            .onTapGesture { if noteLong { noteOpen.toggle() } }
            }
        }
    }
}
