import SwiftUI

// A conversation's rows: what the person said, what the agent said, and what it did in between.
// Words stand on the page; only the person's own message has a surface. Work is one quiet line until it is opened.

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
            }.foregroundStyle(BackplaneDesign.dim).padding(.horizontal, 10).frame(minHeight: 40).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityIdentifier("data.collapse." + target)
    }
}

struct DataFoldRow: View {
    let client: DataClient
    let thread: String
    let fold: DFold
    @Binding var openRuns: Set<String>
    private var open: Bool { openRuns.contains(fold.id) }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Button { DataFold.toggle(fold.id, in: &openRuns) } label: {
                HStack(spacing: 8) {
                    Image(systemName: open ? "chevron.down" : "chevron.right").font(.system(size: 11)).foregroundStyle(BackplaneDesign.dim).frame(width: 12)
                    Text(Tr.t(fold.label)).dui(13).foregroundStyle(BackplaneDesign.dim).lineLimit(1)
                    Spacer(minLength: 0)
                }.padding(.horizontal, 10).frame(minHeight: 38).overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(BackplaneDesign.line, lineWidth: 1)).contentShape(RoundedRectangle(cornerRadius: DRadius.card))
            }
            .buttonStyle(.plain).dChromeCap().accessibilityLabel(streamed(Tr.t(fold.label))).accessibilityValue(Tr.t(open ? "open" : "shut")).accessibilityIdentifier("data.fold." + fold.id)
            if open {
                ForEach(fold.items) { e in
                    if DataFold.isThought(e) {
                        let key = "thought:" + e.id
                        DataThoughtRow(client: client, thread: thread, entry: e, open: Binding(
                            get: { openRuns.contains(key) },
                            set: { if $0 { openRuns.insert(key) } else { openRuns.remove(key) } }
                        ))
                    } else { DataToolRow(entry: e) }
                }.padding(.leading, 8)
                if DataFold.needsCollapse(fold.items) {
                    FoldCollapse(target: "fold:" + fold.id) { DataFold.toggle(fold.id, in: &openRuns) }
                }
            }
        }.accessibilityIdentifier("data.entry.tool")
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
            else if empty && client.loadedThreads.contains(thread) { Text(Tr.t("Start a conversation.")).dui(15).foregroundStyle(BackplaneDesign.dim).padding(.top, 40).frame(maxWidth: .infinity, alignment: .leading) }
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
            ForEach(Array(para.pieces.enumerated()), id: \.offset) { _, text in DataMarkdown(text: text, thread: thread, allowRelativePaths: relative) }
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
                    Image(systemName: open ? "chevron.down" : "chevron.right").font(.system(size: 10)).foregroundStyle(BackplaneDesign.faint).frame(width: 12)
                    Text(Tr.t(entry.label.isEmpty ? "thinking" : entry.label)).dmono(12, bold: true).foregroundStyle(BackplaneDesign.faint)
                    if !open { Text(DataFold.thoughtLine(entry.text)).dmono(12).foregroundStyle(BackplaneDesign.dim).lineLimit(1) }
                    Spacer(minLength: 0)
                }.padding(.vertical, 3).frame(minHeight: 32).contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityLabel(streamed(Tr.t("thinking") + ": " + DataFold.thoughtLine(entry.text))).accessibilityValue(Tr.t(open ? "open" : "shut")).accessibilityIdentifier("data.thought." + entry.id)
            if open {
                DataMarkdown(text: entry.text, thread: thread, entry: entry.id, images: [], copy: Copyable.list(entry.copy, hubHasCopy: client.has("copy")), allowRelativePaths: dThreadAllowsRelativePaths(client, thread), links: entry.links)
                    .opacity(0.85).padding(.leading, 10).overlay(alignment: .leading) { Rectangle().fill(BackplaneDesign.line).frame(width: 1) }.padding(.leading, 6)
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
    @State private var whole = false
    @Environment(\.dataSubThread) private var subThread
    private var name: String { entry.kind == "step" ? "" : entry.tool?.name ?? "tool" }
    private var what: String { entry.kind == "step" ? Tr.t(entry.label.isEmpty ? "Design change" : entry.label) : (entry.tool?.summary ?? "").isEmpty ? "" : entry.text }
    var body: some View {
        // an Agent call opens its subagent's own view (feature subview)
        if let sub = entry.tool?.sub, !sub.isEmpty, !subThread.isEmpty {
            NavigationLink(value: DSubRoute(thread: subThread, key: sub)) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(name).dmono(12, bold: true).foregroundStyle(BackplaneDesign.text)
                    Text(what).dmono(12).foregroundStyle(BackplaneDesign.dim).lineLimit(2)
                    Spacer(minLength: 0)
                    Text(Tr.k("ios.handoff.open")).dmono(12).foregroundStyle(BackplaneDesign.accent); Image(systemName: "chevron.right").font(.system(size: 11)).foregroundStyle(BackplaneDesign.accent)
                }.padding(.vertical, 3).contentShape(Rectangle())
            }.buttonStyle(.plain).accessibilityIdentifier("data.tool.sub.\(sub)")
        } else {
            VStack(alignment: .leading, spacing: 0) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    if !name.isEmpty { Text(name).dmono(12, bold: true).foregroundStyle(BackplaneDesign.text) }
                    Text(what).dmono(12).foregroundStyle(BackplaneDesign.dim).lineLimit(whole ? nil : 3).textSelection(.enabled)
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
    /// A dense thread has the clock beside a sent message, not on a line of its own; a stamp with its day, and one with more to say, keep the line.
    private var besideStamp: String? {
        guard dense, !entry.sending, !entry.failed, entry.voice == nil else { return nil }
        if let r = client.voice.recent, r.thread == thread { return nil }
        let s = dStamp(entry.at)
        return s.count <= 5 ? s : nil
    }
    private var noteLong: Bool { entry.text.count > 90 || entry.text.contains("\n") }

    /// The message a Reply here answers, when the hub takes replies
    private var replyRef: DReplyRef? { client.has("reply") ? ReplyDraft.of(id: entry.id, kind: entry.kind, text: entry.text, live: entry.live) : nil }
    // long-press: Reply, Copy and Select text; none while its words are being selected (the handles need the touch)
    @ViewBuilder private func menu(select: Bool = true) -> some View {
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
            HStack(alignment: .bottom) { Spacer(minLength: 32)
                if let s = besideStamp { Text(s).dmono(11).foregroundStyle(BackplaneDesign.faint).fixedSize().padding(.bottom, 8).dChromeCap() }
                VStack(alignment: .trailing, spacing: 3) {
                    if let r = entry.replyTo {
                        Button { goTo(r.id) } label: { Text(Tr.gpui_b_in_reply_to(quote: r.quote)).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1).truncationMode(.tail) }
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
                        if selecting { DSelectText(text: DSelectable.plain(streamed(entry.text), size: said, color: BackplaneDesign.text), on: $selecting, fill: false) }
                        else if !entry.text.isEmpty {
                            // its reference words as pills in the words' place (feature skillrefs); a message without one is drawn as before
                            let refs = client.has("skillrefs") ? entry.pills : [:]
                            if refs.isEmpty || streamed(entry.text) != entry.text { DLinkText(text: entry.text, thread: thread, links: entry.links).foregroundStyle(BackplaneDesign.text).lineSpacing(3) }
                            else { DSkillText(text: entry.text, refs: refs, links: entry.links, thread: thread, open: { client.openRef($0) }) }
                        }
                    }.padding(.horizontal, 10).padding(.vertical, dense ? 6 : 8).dbox(fill: BackplaneDesign.raised, radius: DRadius.card)
                    // long-press: Reply, Copy, and Restore to before this when the hub has the snapshot before the turn this message started
                    .contextMenu { if !selecting { menu(); if let r = entry.restore { Button(Tr.t("Restore to before this"), systemImage: "clock.arrow.circlepath") { restoring = r }.accessibilityIdentifier("data.entry.restore") } } }
                    .confirmationDialog(Tr.t("Restore the project to before this message?"), isPresented: Binding(get: { restoring != nil }, set: { if !$0 { restoring = nil } }), titleVisibility: .visible, presenting: restoring) { r in
                        Button(Tr.t("Restore"), role: .destructive) { Task { await client.restore(thread, r) } }
                        Button(Tr.t("Cancel"), role: .cancel) {}
                    } message: { r in Text(r.info + "\n" + Tr.t("Restoring makes a new commit. The project as it is now is kept as a commit too.")) }
                    if !entry.launched.isEmpty {
                        DataLaunchedPills(client: client, thread: thread, items: entry.launched)
                    }
                    if besideStamp == nil { HStack(spacing: 6) {
                        // spoken: the mic, and how sure the engine was (edited when typed in); just sent by voice: Undo, for a moment
                        if let v = entry.voice {
                            Image(systemName: "mic").font(.system(size: 10)).foregroundStyle(BackplaneDesign.faint)
                                .accessibilityLabel(streamed(Tr.voice_mark_tip(stt: v.stt, conf: String(Int((v.conf ?? 0) * 100))) + (v.edited ? " · " + Tr.t("edited") : ""))).accessibilityIdentifier("data.entry.voice")
                            if let c = v.conf { Text("\(Int(c * 100))%" + (v.edited ? " · " + Tr.t("edited") : "")).dmono(10).foregroundStyle(BackplaneDesign.faint) }
                        }
                        if let r = client.voice.recent, r.thread == thread, entry.clientId == r.cid || entry.id == r.cid || entry.id == "local:" + r.cid {
                            Button(Tr.t("Undo")) { client.voice.unsend() }.dmono(11).foregroundStyle(BackplaneDesign.accent).accessibilityIdentifier("data.entry.undo")
                        }
                        if entry.sending { Text(Tr.t("Sending…")).dui(12).foregroundStyle(BackplaneDesign.faint) }
                        else if entry.failed {
                            Button(Tr.t("Not sent · Retry")) { client.retry(thread, entry) }.dui(12, weight: .medium).foregroundStyle(BackplaneDesign.bad).accessibilityIdentifier("data.entry.retry")
                            // apart: one of the two cannot be undone
                            Button(Tr.t("Remove")) { client.removeNotSent(thread, entry) }.dui(12, weight: .medium).foregroundStyle(BackplaneDesign.dim).padding(.leading, 10).accessibilityIdentifier("data.entry.remove")
                        }
                        else { Text(dStamp(entry.at)).dmono(12).foregroundStyle(BackplaneDesign.faint) }
                    }.dChromeCap() }
                }
            }.padding(.vertical, dense ? 2 : 4).modifier(DReplySwipe(ref: replyRef, on: !selecting, reply: reply)).accessibilityIdentifier("data.entry.user")
        case "assistant":
            if let push = entry.push, !push.items.isEmpty {
                DataPushCard(client: client, thread: thread, entry: entry, push: push)
                    .contentShape(Rectangle()).contextMenu { menu(select: false) }.modifier(DReplySwipe(ref: replyRef, reply: reply))
                    .accessibilityElement(children: .contain).accessibilityIdentifier("data.entry.push")
            } else {
            VStack(alignment: .leading, spacing: 4) {
                DataMarkdown(text: entry.text, thread: thread, entry: entry.imageEntry.isEmpty ? entry.id : entry.imageEntry, images: entry.live ? [] : entry.images, copy: Copyable.list(entry.copy, hubHasCopy: client.has("copy")), allowRelativePaths: dThreadAllowsRelativePaths(client, thread), links: entry.links, selecting: $selecting)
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
                if !entry.live, !dense { HStack(spacing: 8) { Text(dStamp(entry.at)).dmono(12).foregroundStyle(BackplaneDesign.faint) }.dChromeCap() }
            // (dense: a long press says when)
            }.padding(.vertical, dense ? 2 : 4).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle()).contextMenu { if !selecting { if dense, !dStamp(entry.at).isEmpty { Text(dStamp(entry.at)) }; menu() } }.modifier(DReplySwipe(ref: replyRef, on: !selecting, reply: reply))
            .accessibilityElement(children: .contain).accessibilityIdentifier("data.entry.assistant")
            }
        case "tool", "step":
            DataToolRow(entry: entry).accessibilityIdentifier("data.entry.tool")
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
                    Image(systemName: "exclamationmark.triangle").font(.system(size: 13)).foregroundStyle(BackplaneDesign.warn)
                    Text(Tr.t("Agent stopped unexpectedly")).dui(13).foregroundStyle(BackplaneDesign.dim)
                    if !exitTag.isEmpty { Text(exitTag).dmono(11).foregroundStyle(BackplaneDesign.faint) }
                    Spacer(minLength: 0)
                }.padding(.vertical, 4)
            } else {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: entry.tone == "error" ? "exclamationmark.triangle" : "info.circle")
                    .font(.system(size: 13))
                    .foregroundStyle(entry.tone == "error" ? BackplaneDesign.bad : BackplaneDesign.faint)
                    .padding(.top, 2)
                VStack(alignment: .leading, spacing: 2) {
                    if !entry.label.isEmpty { Text(Tr.t(entry.label)).dmono(11).foregroundStyle(BackplaneDesign.faint) }
                    if entry.text.contains("`") || !(entry.copy ?? []).isEmpty {
                        DataMarkdown(text: Tr.t(entry.text), thread: thread, copy: Copyable.list(entry.copy, hubHasCopy: client.has("copy")),
                                     textColor: entry.tone == "error" ? BackplaneDesign.bad : BackplaneDesign.dim,
                                     toneKey: entry.tone == "error" ? "bad" : "dim", baseSize: 13, mono: false, allowRelativePaths: dThreadAllowsRelativePaths(client, thread))
                    } else {
                        DLinkText(text: Tr.t(entry.text), size: 13, thread: thread)
                    }
                }
                Spacer(minLength: 0)
            }.foregroundStyle(entry.tone == "error" ? BackplaneDesign.bad : BackplaneDesign.dim).padding(.vertical, 4)
            // wrap up to 3 lines instead of truncating with "…"; a tap opens longer notes whole
            .lineLimit(noteLong && !noteOpen ? 3 : nil)
            .contentShape(Rectangle())
            .onTapGesture { if noteLong { noteOpen.toggle() } }
            }
        }
    }
}
