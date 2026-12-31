import SwiftUI
import UIKit

// Terminals on the phone (feature `terms`): the card in a thread, the full screen, and the Terminals screen of a project or the hub. The hub streams a terminal only while
// one of these is up (TermStore); every redraw is a push of bytes, never a timer.

/// The terminal's state in the hub's words, flat.
private struct TermState: View {
    let state: String
    var body: some View {
        Text(Tr.t(state)).dmono(11).lineLimit(1)
            .foregroundStyle(TermCard.live(state) ? BackplaneDesign.ok : state.hasPrefix("exited 0") ? BackplaneDesign.dim : state.hasPrefix("exited") || state == "failed to start" ? BackplaneDesign.bad : BackplaneDesign.dim)
    }
}

// MARK: the card

/// A few rows of a terminal's screen, drawn as the last screen held.
private struct TermCardSurface: UIViewRepresentable {
    let screen: TermScreen
    let rev: Int
    func makeUIView(context: Context) -> TermSurface { let v = TermSurface(); v.isUserInteractionEnabled = false; return v }
    private func fit(_ width: CGFloat) -> CGFloat {
        let cols = max(CGFloat(screen.vt.cols), 20)
        return min(max((width / (cols * TermSurface.aspect)).rounded(.down), 6), 11)
    }
    private var shown: Int { min(8, screen.vt.rows) }
    func updateUIView(_ v: TermSurface, context: Context) {
        let r = TermCard.rows(screen.vt.lines(0), cursor: screen.vt.cursor, n: shown)
        v.lines = r.lines; v.cursor = r.cursorRow.map { (screen.vt.cursor.x, $0) }
        v.isAccessibilityElement = true; v.accessibilityLabel = Tr.t("Terminal screen"); v.accessibilityValue = r.lines.map { $0.runs.map(\.text).joined() }.joined(separator: "\n")
        _ = rev
    }
    func sizeThatFits(_ proposal: ProposedViewSize, uiView v: TermSurface, context: Context) -> CGSize? {
        let w = proposal.width ?? 320
        v.fontSize = fit(w)
        return CGSize(width: w, height: CGFloat(shown) * v.lh)
    }
}

struct DataTermCard: View {
    let client: DataClient
    let info: DTermInfo
    @State private var seen = false

    var body: some View {
        let screen = client.terms.screen(info.key, cols: info.cols, rows: info.rows)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "terminal").font(.system(size: 12)).foregroundStyle(BackplaneDesign.dim)
                Text(info.title.isEmpty ? Tr.t("Terminal") : info.title).dmono(12, bold: true).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.tail)
                Spacer(minLength: 4)
                if screen.missing { Text(Tr.t("gone")).dmono(11).foregroundStyle(BackplaneDesign.dim).fixedSize() } else { TermState(state: screen.state).fixedSize().accessibilityIdentifier("term.card.state") }
                if screen.live {
                    Button { client.terms.stop(info.key) } label: { Text(Tr.t("Stop")).dmono(11, bold: true).foregroundStyle(BackplaneDesign.bad).padding(.horizontal, 10).frame(minHeight: 32).overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1)).contentShape(Rectangle()) }
                        .buttonStyle(.plain).fixedSize().disabled(screen.stop.busy).accessibilityIdentifier("term.card.stop")
                }
            }.padding(.horizontal, 10).frame(minHeight: 40).background(BackplaneDesign.raised)
            if screen.live, !screen.stop.problem.isEmpty {
                Text(Tr.t(screen.stop.problem)).dmono(11).foregroundStyle(BackplaneDesign.bad).padding(.horizontal, 10)
            }
            StreamerCover { TermCardSurface(screen: screen, rev: screen.rev).accessibilityIdentifier("term.card.screen") }
        }
        .clipShape(RoundedRectangle(cornerRadius: DRadius.card)).overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(BackplaneDesign.line, lineWidth: 1))
        .contentShape(Rectangle())
        .onTapGesture { client.terms.open(info.key, title: info.title) }
        .modifier(TermVisible(seen: $seen, key: info.key, terms: client.terms, cols: info.cols, rows: info.rows))
        .padding(.vertical, 4).accessibilityElement(children: .contain).accessibilityIdentifier("data.entry.term")
    }
}

/// Watch the terminal while it is on screen (from iOS 18 the scroll position decides; before it, the thread being open does).
private struct TermVisible: ViewModifier {
    @Binding var seen: Bool
    let key: String
    let terms: TermStore
    let cols: Int, rows: Int
    private func set(_ on: Bool) { guard on != seen else { return }; seen = on; if on { terms.want(key, cols: cols, rows: rows) } else { terms.unwant(key) } }
    func body(content: Content) -> some View {
        if #available(iOS 18, *) {
            content.onScrollVisibilityChange(threshold: 0.05) { set($0) }.onDisappear { set(false) }
        } else {
            content.onAppear { set(true) }.onDisappear { set(false) }
        }
    }
}

// MARK: full screen

/// What the bar reaches of the UIKit view.
@MainActor final class TermHandle { weak var surface: TermInputSurface? }

private struct TermInputRepresentable: UIViewRepresentable {
    let key: String
    let screen: TermScreen
    let rev: Int
    let scroll: Int
    let fontSize: CGFloat
    let terms: TermStore
    let handle: TermHandle
    let onFont: (CGFloat) -> Void
    let onScroll: (Int) -> Void

    func makeUIView(context: Context) -> TermInputSurface {
        let v = TermInputSurface()
        v.fontSize = fontSize; handle.surface = v
        v.vt = { [screen] in screen.vt }
        v.onBytes = { [terms, key] in terms.write(key, $0) }
        v.onGrid = { [terms, key] c, r in terms.resize(key, cols: c, rows: r) }
        v.onFontSize = { onFont($0) }
        return v
    }
    func updateUIView(_ v: TermInputSurface, context: Context) {
        v.fontSize = fontSize
        v.onScroll = { [weak v] in if let v { onScroll(v.scroll) } }
        let history = screen.vt.history
        let sc = min(v.scroll, history)
        let lines = screen.vt.lines(sc)
        v.lines = lines
        let c = screen.vt.cursor
        v.cursor = c.visible && sc == 0 ? (c.x, c.y) : nil
        v.accessibilityValue = lines.map { $0.runs.map(\.text).joined() }.joined(separator: "\n")
        _ = rev; _ = scroll
    }
}

struct DuoTerminal: View {
    let client: DataClient
    let thread: DThread
    @State private var key = ""
    @State private var problem = ""
    @State private var retry = 0

    var body: some View {
        Group {
            if !key.isEmpty {
                TermFullView(client: client, route: TermRoute(key: key, title: thread.title), embedded: true)
            } else if problem.isEmpty {
                ProgressView()
            } else {
                VStack {
                    Text(verbatim: problem)
                    Button(Tr.t("Retry")) { retry += 1 }.buttonStyle(DButton())
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: retry) {
            guard key.isEmpty else { return }
            problem = ""
            do { key = try await client.terms.chatShell(ChatTerm.key(thread: thread.id)) }
            catch { if !Task.isCancelled { problem = error.localizedDescription } }
        }
    }
}

struct TermFullView: View {
    let client: DataClient
    let route: TermRoute
    var embedded = false
    @AppStorage("term.font") private var font = 12.0
    @State private var scroll = 0
    @State private var selecting = false
    @State private var selection = ""
    @State private var reconnecting = false
    @State private var handle = TermHandle()
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let terms = client.terms
        let screen = terms.screen(route.key)
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                if !embedded { Button { terms.closeMachine(route.key); dismiss() } label: { Image(systemName: "xmark").frame(width: 44, height: 44).foregroundStyle(BackplaneDesign.dim).contentShape(Rectangle()) }.buttonStyle(.plain).accessibilityLabel(Tr.t("Close")).accessibilityIdentifier("term.close") }
                VStack(alignment: .leading, spacing: 1) {
                    Text(terms.machineLinks[route.key] != nil ? route.title : screen.title.isEmpty ? (route.title.isEmpty ? Tr.t("Terminal") : route.title) : screen.title).dmono(13, bold: true).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.tail)
                    TermState(state: terms.machineLinks[route.key] != nil
                        ? (client.conn != .online || screen.missing ? "Disconnected" : screen.live ? "Connected" : screen.state.isEmpty ? "Connecting" : "Disconnected · " + Tr.t(screen.state))
                        : (screen.missing ? "gone" : screen.state)).accessibilityIdentifier("term.state")
                }
                .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                .layoutPriority(1)
                if scroll > 0 { Button { handle.surface?.scrollToBottom() } label: { Image(systemName: "arrow.down.to.line").frame(width: 40, height: 44).foregroundStyle(BackplaneDesign.accent).contentShape(Rectangle()) }.buttonStyle(.plain).accessibilityLabel(Tr.t("Jump to the end")).accessibilityIdentifier("term.bottom") }
                Button { handle.surface?.pasteFromButton() } label: { Image(systemName: "doc.on.clipboard").frame(width: 40, height: 44).foregroundStyle(BackplaneDesign.dim).contentShape(Rectangle()) }.buttonStyle(.plain).accessibilityLabel(Tr.t("Paste")).accessibilityIdentifier("term.paste")
                if let link = terms.machineLinks[route.key], client.conn == .online, !reconnecting, screen.missing || (!screen.state.isEmpty && !screen.live) {
                    Button {
                        reconnecting = true
                        Task {
                            defer { reconnecting = false }
                            do { try await terms.openMachine(link, name: route.title, replacing: route.key) } catch { terms.notice = error.localizedDescription }
                        }
                    } label: { Text(Tr.k("ios.reconnect")).dmono(12, bold: true).foregroundStyle(BackplaneDesign.accent).padding(.horizontal, 8).frame(minHeight: 36).contentShape(Rectangle()) }.buttonStyle(.plain).fixedSize().accessibilityLabel(Tr.k("ios.reconnect"))
                }
                Button {
                    selection = screen.vt.lines(scroll).map { $0.runs.map(\.text).joined() }.joined(separator: "\n")
                    selecting = true
                } label: { Image(systemName: "selection.pin.in.out").frame(width: 40, height: 44).foregroundStyle(BackplaneDesign.dim).contentShape(Rectangle()) }.buttonStyle(.plain).accessibilityLabel(Tr.k("native.text.select.action"))
                if screen.live { Button { terms.stop(route.key) } label: { Text(Tr.t("Stop")).dmono(12, bold: true).foregroundStyle(BackplaneDesign.bad).padding(.horizontal, 10).frame(minHeight: 36).overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1)).contentShape(Rectangle()) }.buttonStyle(.plain).fixedSize().disabled(screen.stop.busy).accessibilityIdentifier("term.stop") }
            }.padding(.horizontal, 6).frame(minHeight: 48).background(BackplaneDesign.panel)
            if screen.live, !screen.stop.problem.isEmpty {
                Text(Tr.t(screen.stop.problem)).dmono(11).foregroundStyle(BackplaneDesign.bad).padding(.horizontal, 10)
            }
            // what Run in terminal could not do here
            if !terms.notice.isEmpty { Text(Tr.t(terms.notice)).dmono(11).foregroundStyle(BackplaneDesign.warn).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 10).padding(.vertical, 4).background(BackplaneDesign.panel).accessibilityIdentifier("term.notice") }
            StreamerCover { TermInputRepresentable(key: route.key, screen: screen, rev: screen.rev, scroll: scroll, fontSize: font, terms: terms, handle: handle, onFont: { font = $0 }, onScroll: { scroll = $0 }) }
        }
        .background(Color(red: 0x0d / 255, green: 0x0f / 255, blue: 0x12 / 255))
        .sheet(isPresented: $selecting) {
            NavigationStack {
                ScrollView { Text(verbatim: streamed(selection)).dmono(13).textSelection(.enabled).padding() }
                    .navigationTitle(Tr.k("native.text.select.title"))
                    .toolbar { Button(Tr.t("Close")) { selecting = false } }
            }
        }
        .preferredColorScheme(.dark)
        .environment(\.colorScheme, .dark)
        .onAppear { terms.forgetSize(route.key); terms.want(route.key); handle.surface?.announceGrid() }
        .onDisappear { terms.unwant(route.key) }
    }
}

// MARK: the Terminals screen

struct DataTermsView: View {
    let client: DataClient
    let project: String
    @State private var rows: [DTermRow] = []
    @State private var listing = TermListLoad()
    @State private var creating = false
    @State private var error = ""

    private func load() async {
        let id = listing.begin()
        do {
            let r = try await client.terms.list(project: project)
            if !Task.isCancelled, listing.finish(id) { rows = r }
        } catch {
            if !Task.isCancelled { _ = listing.finish(id, error: error.localizedDescription) }
        }
    }
    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Button { Task { creating = true; defer { creating = false }
                    do { let k = try await client.terms.newShell(project: project, cols: 80, rows: 24); error = ""; client.terms.open(k, title: Tr.t("Shell")); await load() }
                    catch { self.error = error.localizedDescription } } } label: { Text(Tr.t("New shell")) }
                    .buttonStyle(DButton(primary: true)).disabled(creating).accessibilityIdentifier("terms.new")
                Spacer(minLength: 0)
            }.padding(10)
            if !error.isEmpty { Text(Tr.t(error)).dmono(12).foregroundStyle(BackplaneDesign.bad).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 10) }
            DLine()
            if !listing.problem.isEmpty {
                HStack {
                    Text(Tr.t(listing.problem)).dmono(12).foregroundStyle(BackplaneDesign.bad)
                    Button(Tr.t("Retry")) { Task { await load() } }.buttonStyle(DButton(compact: true))
                }.padding(10)
            }
            if rows.isEmpty {
                if listing.problem.isEmpty { Text(Tr.t(listing.loaded ? "No terminals." : "Loading…")).dmono(12).foregroundStyle(BackplaneDesign.dim).frame(maxWidth: .infinity, alignment: .leading).padding(14) }
                Spacer(minLength: 0)
            } else {
                List {
                    ForEach(rows) { r in
                        Button { client.terms.open(r.key, title: r.title) } label: {
                            HStack(spacing: 8) {
                                Image(systemName: "terminal").font(.system(size: 12)).foregroundStyle(BackplaneDesign.dim)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(r.title.isEmpty ? Tr.t("Terminal") : r.title).dmono(13, bold: true).foregroundStyle(BackplaneDesign.text).lineLimit(1)
                                    HStack(spacing: 8) { TermState(state: r.state); Text(Tr.t(r.kind)).dmono(11).foregroundStyle(BackplaneDesign.faint) }
                                }
                                Spacer(minLength: 0)
                            }.padding(.horizontal, 12).frame(minHeight: 50).contentShape(Rectangle())
                        }.buttonStyle(.plain).dataRow().accessibilityIdentifier("terms.row")
                    }
                }.modifier(BackplaneListSurface())
            }
        }
        .background(BackplaneDesign.panel)
        .dataBar(Tr.t("Terminals"))
        .task(id: client.conn == .online) { await load() }
        .refreshable { await load() }
        .onChange(of: client.terms.fullscreen == nil) { _, closed in if closed { Task { await load() } } }
    }
}
