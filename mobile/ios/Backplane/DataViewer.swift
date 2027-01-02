import SwiftUI
import UniformTypeIdentifiers
import PDFKit
import WebKit

// The viewer over a thread on the phone (the same tabs as the desktop's right rail and the Android app's DataViewer.kt): Board, Schematic, 3D, Mech, Files, Browser,
// on the data/1 viewer requests (native/host/src/data/ext.rs). Plots and models arrive as the hub's own binary frames (DataClient routes them to `plots`)
// and are drawn by the app's Metal view (PlotCanvasView: pinch, pan, orbit, tap to inspect).

/// `file` and `line`: a link to a file (src/x.rs:12) opens the viewer at it
struct DViewerRoute: Hashable { var id: String; var file = ""; var line = 0; var tab = "" }   // tab: the page to open on (the project page's Board / Schematic / 3D / Files)
struct DEntryRow: Decodable, Identifiable { var dir: Bool; var size: Int; var name: String; var id: String { name }
    enum CodingKeys: String, CodingKey { case dir, size, name }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); dir = c.bool(.dir); size = c.int(.size); name = c.str(.name) } }
struct DEntries: Decodable { var entries: [DEntryRow]
    enum CodingKeys: String, CodingKey { case entries }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); entries = (try? c.decode([DEntryRow].self, forKey: .entries)) ?? [] } }
/// A board of the viewer's picker (the hub's `boards`): `pcb` and `sch` are the paths its pages watch, "" for the project's own board (`isDefault`), whose pages follow the project.
/// `project`: what the panels beside this board are of (the hub's `mgmt.watch` path), for the panels when this app draws them.
struct DBoardRow: Decodable, Equatable, Identifiable { var label: String; var value: String; var isDefault: Bool; var pcb: String; var sch: String; var project: String
    var id: String { value }
    enum CodingKeys: String, CodingKey { case label, value, isDefault = "default", pcb, sch, project }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); label = c.str(.label); value = c.str(.value); isDefault = c.bool(.isDefault); pcb = c.str(.pcb); sch = c.str(.sch); project = c.str(.project) } }
struct DProjectFiles: Decodable { var root: String; var pcb: String; var sch: String; var cad: String; var edaBackends: [String]; var boards: [DBoardRow]
    var activeBoard: String
    var sexcrandr: Bool
    var systems: [DBoardSystem]   // a hub from before them sends none
    enum CodingKeys: String, CodingKey { case root, pcb, sch, cad, edaBackends, boards, activeBoard, sexcrandr, systems }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); root = c.str(.root); pcb = c.str(.pcb); sch = c.str(.sch); cad = c.str(.cad); edaBackends = (try? c.decode([String].self, forKey: .edaBackends)) ?? []; boards = (try? c.decode([DBoardRow].self, forKey: .boards)) ?? []; activeBoard = c.str(.activeBoard); sexcrandr = c.bool(.sexcrandr); systems = (try? c.decode([DBoardSystem].self, forKey: .systems)) ?? [] }
    func board(_ picked: String) -> DBoardRow? {
        let key = BoardPreference.resolve(boards.map(\.value), explicit: picked, saved: "",
                                          active: activeBoard, projectDefault: boards.first(where: \.isDefault)?.value ?? "")
        return boards.first { $0.value == key }
    }
}
struct DMech: Decodable { var parts: [String]
    enum CodingKeys: String, CodingKey { case parts }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); parts = (try? c.decode([String].self, forKey: .parts)) ?? [] } }
struct DSolidCraftWebInstall: Decodable { var state: String; var note: String; var done: Int64; var total: Int64
    enum CodingKeys: String, CodingKey { case state, note, done, total }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); state = c.str(.state); note = c.str(.note); done = Int64(c.int(.done)); total = Int64(c.int(.total)) } }
struct DSolidCraftWebStatus: Decodable { var installed: Bool; var version: String; var size: Int64; var installing: Bool; var copy: Bool; var install: DSolidCraftWebInstall?
    enum CodingKeys: String, CodingKey { case installed, version, size, installing, copy, install }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); installed = c.bool(.installed); version = c.str(.version); size = Int64(c.int(.size)); installing = c.bool(.installing); copy = c.bool(.copy); install = try? c.decodeIfPresent(DSolidCraftWebInstall.self, forKey: .install) } }
/// `viewer.layers`: what a press does, and what to draw; the rules are the hub's (present/viewer.rs `layer_reply`).
struct DLayerRow: Decodable, Hashable { var layer: Int; var name: String; var on: Bool; var active: Bool }
struct DLayers: Decodable, Equatable {
    var own: UInt32; var focus: String; var off: UInt32; var dim: UInt32; var lift: Int; var layerBits: UInt32
    var layerHead: String; var layerMode: Int; var layerModes: Bool; var layerReset: Bool; var layerList: [DLayerRow]; var layerMarks: [DLayerRow]
}
/// `viewer.watch`: the thread's folder and the keys of the plots the view shows (an older hub names none)
struct DWatch: Decodable { var root: String; var keys: [String]
    enum CodingKeys: String, CodingKey { case root, keys }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); root = c.str(.root); keys = (try? c.decode([String].self, forKey: .keys)) ?? [] } }
struct DRef: Decodable, Hashable { var kind: String; var label: String; var commit: String }
struct DRefs: Decodable { var refs: [DRef] }
struct DInfo: Decodable { var info: String
    enum CodingKeys: String, CodingKey { case info }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); info = c.str(.info) } }

/// A board's name (its file's stem) and the folder it is in, from the hub's label (`Nodes/NodeGimbal/X/X`): the name always shows whole.
func boardName(_ label: String) -> (String, String) { if let i = label.lastIndex(of: "/") { return (String(label[label.index(after: i)...]), String(label[..<i])) }; return (label, "") }

extension DataClient {
    func viewerFiles(_ thread: String) async -> DProjectFiles? { try? await call("viewer.files", ["thread": thread]) }
    func setViewerEda(_ thread: String, backend: String) async -> DProjectFiles? { try? await call("viewer.eda", ["thread": thread, "backend": backend]) }
    func viewerRail(_ thread: String, page: String = "", diff: Bool = false) async -> DViewerRailReply? {
        try? await call("viewer.rail", ["thread": thread, "page": page, "diff": diff, "system": true])
    }
    func viewerRailProject(_ project: String, page: String = "", diff: Bool = false, prefer: String = "", ensure: Bool = false) async -> DViewerRailReply? {
        var p: [String: Any] = ["project": project, "page": page, "diff": diff, "system": true]
        if !prefer.isEmpty { p["prefer"] = prefer }
        if ensure { p["ensure"] = true }
        return try? await call("viewer.rail", p)
    }
    // A queued stop must not cancel a newer viewer, even on the same thread.
    func stopWatching(_ thread: String) {
        let token = plots.stop()
        Task { [weak self] in
            guard let self, self.plots.current(token) else { return }
            let _: DWatch? = try? await self.call("viewer.watch", ["thread": thread, "kind": ""])
        }
    }
    /// A viewer (tab, file, thread) opens: the last one's plots go at once and late ones for it are dropped (PlotStore.begin/shown);
    /// a 3D view shows its own cached model once the hub names that model's file among the view's.
    func watch(_ thread: String, kind: String, path: String = "", board: String = "", tree: String = "") async throws {
        var p: [String: Any] = ["thread": thread, "kind": kind]; if !path.isEmpty { p["path"] = path }; if !board.isEmpty { p["board"] = board }; if !tree.isEmpty { p["tree"] = tree }
        if kind == "schematic" || kind == "split" { p["sheets"] = true }
        if !kind.isEmpty { p["patch"] = true } // a changed 3D model comes as a patch of the one held (BytePatch.swift)
        if kind.hasPrefix("3d") { p["levels"] = PlotMesh.roughMost } // a STEP comes roughly first
        let slot = kind.hasPrefix("3d") ? [hubName, thread, kind, path].joined(separator: "|") : ""
        let begun = plots.begin(slot), serial = begun.serial
        if !begun.kept.isEmpty { p["kept"] = begun.kept }
        let pages = PlotStore.pages(kind: kind, project: threads.first { $0.id == thread }?.project ?? thread, path: path, board: board)
        if !kind.isEmpty {
            let token = serial
            var full = p
            full["force"] = true
            full.removeValue(forKey: "kept")
            plots.watchWhole = { [weak self] key in
                Task { @MainActor in
                    guard let self, self.plots.needsRecovery(key, token) else { return }
                    struct Reply: Decodable { var subscribed: Bool }
                    let reply: Reply? = try? await self.call("viewer.resync", ["key": key])
                    // Older hubs only support a forced watch. Keep the failed
                    // frame and its Retry action until a replacement arrives.
                    if reply?.subscribed != true && self.plots.needsRecovery(key, token) {
                        let _: DWatch? = try? await self.call("viewer.watch", full)
                    }
                }
            }
            if has("keptChunks"), PlotStore.shows2D(kind: kind, path: path) { p["keptChunks"] = plots.keptChunkHashes(pages) }
        }
        do {
            let r: DWatch = try await call("viewer.watch", p)
            if plots.current(serial) {
                let keys = r.keys.isEmpty ? PlotStore.keys(kind: kind, root: r.root, path: path) : r.keys
                plots.opened(pages, keys); plots.shown(keys, of: serial)
            }
        } catch { plots.failed(of: serial); throw error }
    }
    func layers(_ kind: String, present: UInt32, own: UInt32, focus: String, action: String = "", value: String = "") async -> DLayers? {
        try? await call("viewer.layers", ["kind": kind, "present": present, "off": own, "focus": focus, "action": action, "value": value])
    }
    func refs(_ thread: String) async -> [DRef] { ((try? await call("viewer.refs", ["thread": thread]) as DRefs)?.refs) ?? [] }
    func compare(_ thread: String, kind: String, commit: String, bits: UInt32, path: String) async throws {
        _ = try await call("viewer.compare", ["thread": thread, "kind": kind, "commit": commit, "bits": bits, "path": path], as: DEmpty.self)
    }
    func info(_ key: String, at: Int, idx: Int) async -> String { ((try? await call("viewer.info", ["key": key, "at": at, "idx": idx]) as DInfo)?.info) ?? "" }
    func entries(_ thread: String, path: String) async throws -> [DEntryRow] { (try await call("files.entries", ["thread": thread, "path": path]) as DEntries).entries }
    func mech(_ thread: String) async -> [String] { ((try? await call("mech.list", ["thread": thread]) as DMech)?.parts) ?? [] }
    func solidCraftWebStatus() async throws -> DSolidCraftWebStatus { try await call("solidcraft.web.status", [:]) }
    func solidCraftWebInstall() async throws -> DSolidCraftWebStatus { try await call("solidcraft.web.install", ["consent": true]) }
    func solidCraftHubBase() -> (baseURL: URL, token: String)? {
        guard let link,
              let tok = Pairing.token(link),
              !tok.isEmpty,
              let base = Pairing.http(link, path: "", token: false) else { return nil }
        return (base, tok)
    }
    func solidCraftWebLaunch(thread: String, path: String, light: Bool) -> (url: URL, token: String)? {
        guard let link,
              let tok = Pairing.token(link),
              !tok.isEmpty,
              let url = Pairing.http(link, path: "/solidcraft-web/", query: [
                  URLQueryItem(name: "thread", value: thread),
                  URLQueryItem(name: "path", value: path),
                  URLQueryItem(name: "theme", value: light ? "light" : "dark"),
              ], token: false) else { return nil }
        return (url, tok)
    }
    func browser(_ thread: String, _ op: String, _ extra: [String: Any] = [:]) async throws {
        var p = extra; p["thread"] = thread; p["op"] = op
        _ = try await call("browser", p, as: DEmpty.self)
    }
    func fetch(_ path: String, query: [URLQueryItem] = []) async -> Data? {
        guard let link, let u = Pairing.http(link, path: path, query: query), let (d, r) = try? await URLSession.shared.data(from: u), (r as? HTTPURLResponse)?.statusCode == 200 else { return nil }
        return d
    }
    func fileBytes(_ thread: String, _ path: String) async -> Data? { await fetch("/files/get", query: [URLQueryItem(name: "thread", value: thread), URLQueryItem(name: "path", value: path)]) }
    /// The Files editor over data/1 (the hub's files/explore.rs): a text file with its SHA-256, and the save guarded by it.
    func fileLoad(_ thread: String, _ path: String) async -> DFileLoaded? { try? await call("files.load", ["thread": thread, "path": path], as: DFileLoaded.self) }
    func fileSave(_ thread: String, _ path: String, text: String, base: String) async throws -> DFileSaved { try await call("files.act", ["thread": thread, "op": "save", "path": path, "text": text, "base": base], as: DFileSaved.self) }

}

private let tabs = ["Board", "Schematic", "3D", "Gerbers", "Split", "Mech", "System", "Files", "Diff", "Review", "Browser"]

/// The Viewer the Metal view wants, with the defaults the hub's own view would send; only what the data app decides (layers, the picked piece) varies.
private func plainViewer(open: String, source: String, picked: String, off: UInt32, dim: UInt32, lift: Int, light: Bool = false) -> Viewer? {
    // strings are encoded, never pasted in: a quote in one (a pick's candidates were JSON) made the whole Viewer nil and the canvas vanished
    func q(_ s: String) -> String { (try? JSONSerialization.data(withJSONObject: [s])).flatMap { String(data: $0, encoding: .utf8) }.map { String($0.dropFirst().dropLast()) } ?? "\"\"" }
    let bg = AeTheme.background(light: light, open: open)
    let look = AeTheme.look(light: light, open: open).map(String.init).joined(separator: ",")
    let j = """
    {"open":\(q(open)),"key":"","layers":\(q(source)),"bg":\(bg),"look":[\(look)],"fade":220,"margin":0.9,"zmin":0.5,"zmax":0.5,"tap":14,"top":[],"bottom":[],"slab":2060099,"fov":35,
     "picked":\(q(picked)),"off":\(off),"dim":\(dim),"lift":\(lift)}
    """
    return try? JSONDecoder().decode(Viewer.self, from: Data(j.utf8))
}

// Retained by the thread while the person returns to chat. A fresh thread gets its own session.
@MainActor final class DesignSession {
    var scope: BoardPreference?
    var tab = ""
    var board = ""
    var sheet = ""
    var instance = ""
    var drafts: [String: DesignDraft] = [:]
    /// The agent's step the viewer was opened to see
    var live: AgentActivity?
}

/// Everything inside reads the pane's own height as its vertical size class, not the window's (the keyboard does not count).
private struct DShortPane: ViewModifier {
    @Binding var short: Bool
    let vertical: UserInterfaceSizeClass?
    func body(content: Content) -> some View {
        content
            .environment(\.verticalSizeClass, vertical)
            .background {
                Color.clear
                    .onGeometryChange(for: Bool.self) { $0.size.height > 0 && $0.size.height < 430 } action: { short = $0 }
                    .ignoresSafeArea(.keyboard)
            }
    }
}

/// The viewer's bar. At the side it holds Back or Close and what the page on show adds; the title would bring a row at the top back, and the tabs say where one is.
private struct ViewerBar: ViewModifier {
    let title: String
    let hidden: Bool
    @Environment(\.barEdge) private var barEdge
    @Environment(\.duoClose) private var close
    func body(content: Content) -> some View {
        if barEdge != nil {
            content.navigationBarTitleDisplayMode(.inline).navigationBarBackButtonHidden(close != nil)
                .toolbar { if let close { BarClose(act: close) } }.barGround(title: false, side: ViewerLook.current == .today ? BackplaneDesign.panel : Kit.ground)
        } else {
            content.dataBar(title).toolbar(hidden ? .hidden : .visible, for: .navigationBar)
        }
    }
}

struct DataViewerView: View {
    @Environment(\.duoClose) private var paneClose
    @Environment(\.dismiss) private var dismiss
    @Environment(\.duoDense) private var duoDense
    @Environment(\.dynamicTypeSize) private var typeSize
    /// One row for the title bar and the strip under it: beside a thread, and on a short screen. The large text sizes keep both.
    private var oneBar: Bool { (paneClose != nil || duoDense) && !typeSize.isAccessibilitySize }
    /// The system's bar stands at the side and takes no height: Back (or a pane's Close) and the page's actions are in it, not in rows of ours.
    @Environment(\.barEdge) private var barEdge
    private let session: DesignSession?
    @Environment(\.verticalSizeClass) private var windowVertical
    /// The viewer's own height is short: a phone on its side, or the upper half of a half-folded one. The window's size class knows only the first.
    @State private var short = false
    private var verticalSize: UserInterfaceSizeClass? { short ? .compact : windowVertical }
    let client: DataClient
    let thread: DThread
    var openFile = ""
    var line = 0
    @State private var tab: String
    @State private var lastDesignTab = "Board"
    @State private var target: (tab: String, path: String)?
    @State private var files: DProjectFiles?
    @State private var railState = ViewerRailState()
    @State private var railRefreshTick = 0
    @State private var filesListingSig = ""
    // the project's boards (two or more: the hub's `boards`): a pick shows that board on Board, Schematic, 3D and Split, as the desktop's Boards menu does
    @State private var boardPick = ""
    private var preference: BoardPreference {
        BoardPreference(hub: client.usingKey, project: thread.project, thread: thread.id)
    }
    @State private var loadedScope: BoardPreference?
    @State private var linkedBoard = ""
    private func accept(_ reply: DProjectFiles, scope: BoardPreference) {
        guard scope == preference else { return }
        let available = reply.boards.map(\.value)
        let saved = scope.saved(in: available)
        let file = DesignFocus.relative(target?.path ?? "", root: reply.root)
        let selected = file.isEmpty ? nil : reply.boards.first {
            $0.value == file || DesignFocus.relative($0.isDefault ? reply.sch : $0.sch, root: reply.root) == file
        }
        if let selected { linkedBoard = selected.value }
        let next = BoardPreference.resolve(available, explicit: linkedBoard, saved: saved,
                                           active: reply.activeBoard, projectDefault: reply.boards.first(where: \.isDefault)?.value ?? "") ?? ""
        files = reply
        loadedScope = scope
        boardPick = next
    }
    @State private var sheetPick = ""
    @State private var instance = ""
    @State private var standaloneRoot = ""
    @State private var choosing: String?
    @State private var mgmtOpen = ""
    @State private var focus: DesignFocus?
    @State private var drafts: [String: DesignDraft] = [:]

    @State private var pendingSheet: String?
    private var sheets: [DSheet] {
        guard let files else { return [] }
        let boardTop = files.board(boardPick)?.sch ?? ""
        let top = standaloneRoot.isEmpty ? (boardTop.isEmpty ? files.sch : boardTop) : standaloneRoot
        let cur = target?.tab == "Schematic" ? target!.path : sheetPick
        return client.hierarchy.sheets(root: files.root, top: top, current: cur)
    }

    private func selectBoard(for path: String, in files: DProjectFiles) {
        let file = DesignFocus.relative(path, root: files.root)
        guard !file.isEmpty else { return }
        if let selected = files.boards.first(where: {
            let sch = $0.isDefault ? files.sch : $0.sch
            return $0.value == file || DesignFocus.relative(sch, root: files.root) == file
        }) {
            linkedBoard = selected.value
            boardPick = selected.value
        }
    }

    private func openSheet(_ id: String) {
        let root = files?.root ?? ""
        let boardTop = files?.board(boardPick)?.sch ?? ""
        let topSch = boardTop.isEmpty ? (files?.sch ?? "") : boardTop
        if standaloneRoot.isEmpty, target?.tab == "Schematic",
           let first = sheets.first, !DSheet.fileMatches(first.file, topSch, root: root) {
            standaloneRoot = first.file
        }
        let row = sheets.first { $0.id == id }
            ?? sheets.first { !$0.cycle && DSheet.fileMatches($0.file, id, root: root) }
            ?? sheets.first { DSheet.fileMatches($0.file, id, root: root) }
        let file = row?.file ?? id
        instance = row?.id ?? ""
        target = nil
        let isTop = row?.ordinal == 0 || (sheets.first.map { DSheet.fileMatches($0.file, file, root: root) } ?? false)
        if isTop {
            sheetPick = standaloneRoot.isEmpty ? "" : standaloneRoot
        } else {
            sheetPick = file
        }
        if pendingSheet != nil || focus?.point != nil || focus?.name == "g" { focus = nil }
        pendingSheet = nil
    }

    private func locate(_ destination: String, _ spot: DesignFocus, _ sheet: String) {
        let page = destination.isEmpty ? tab : destination
        mgmtOpen = ""
        pendingSheet = nil
        if page == "Schematic", !sheet.isEmpty {
            let match = DSheet.match(sheets, path: sheet)
            sheetPick = match?.file == sheets.first?.file ? "" : match?.file ?? ""
            instance = match?.id ?? ""
            if match == nil && sheet != "/" { pendingSheet = sheet }
        }
        target = nil
        var selected = spot
        selected.page = page
        focus = selected
        tab = page
        railState = railState.onLocalSelect()
    }
    /// To the page and file an agent works on.
    private func goLive(_ step: AgentActivity) {
        guard !step.tab.isEmpty else { return }
        mgmtOpen = ""; pendingSheet = nil; focus = nil
        if step.tab == "Schematic" { instance = "" }
        target = step.path.isEmpty ? nil : (step.tab, step.path)
        if let files, !step.path.isEmpty { selectBoard(for: step.path, in: files) }
        tab = step.tab
        railState = railState.onLocalSelect()
    }
    init(client: DataClient, thread: DThread, openFile: String = "", line: Int = 0, tab openTab: String = "", session: DesignSession? = nil) {
        let scope = BoardPreference(hub: client.usingKey, project: thread.project, thread: thread.id)
        self.session = session
        let session = session?.scope == scope ? session : nil
        _boardPick = State(initialValue: session?.board ?? "")
        _instance = State(initialValue: session?.instance ?? "")
        _sheetPick = State(initialValue: session?.sheet ?? "")
        _drafts = State(initialValue: session?.drafts ?? [:])
        self.client = client; self.thread = thread; self.openFile = openFile; self.line = line
        // a linked file opens where it belongs: a board or schematic in its tab, a model in Mech, anything else previewed in Files
        let e = ext(openFile)
        _tab = State(initialValue: openFile.isEmpty ? "Files" : e == "kicad_pcb" || e == "pcbdoc" ? "Board" : e == "kicad_sch" || e == "schdoc" ? "Schematic" : cadExt.contains(e) ? "Mech" : "Files")
        _target = State(initialValue: e == "kicad_pcb" || e == "pcbdoc" ? ("Board", openFile) : e == "kicad_sch" || e == "schdoc" ? ("Schematic", openFile) : cadExt.contains(e) ? ("Mech", openFile) : nil)
        _railState = State(initialValue: ViewerRailState(threadId: thread.id))
        // a page asked for by name (the project page's buttons) is the person's own pick: the rail's reply keeps it
        let initial = !openFile.isEmpty ? "" : (openTab.isEmpty ? session?.tab ?? "" : openTab)
        if !initial.isEmpty && tabs.contains(initial) { _tab = State(initialValue: initial); _railState = State(initialValue: ViewerRailState(threadId: thread.id).onLocalSelect()) }
    }
    /// The board the Render button draws, on the tabs that show one.
    private var renderPath: String? {
        RenderBoard.path(tab: tab, explicit: target?.tab == "Board" ? target?.path : nil, selected: files?.board(boardPick)?.pcb, fallback: files?.pcb)
    }
    private func renderHeader(_ path: String, inBar: Bool) -> some View {
        RenderHeader(client: client, thread: thread.id, pcb: path, supported: files?.sexcrandr == true, inBar: inBar)
            .id(client.usingKey + "|" + thread.id + "|" + path)
    }
    /// Gerbers and Split, offered from the board's and the schematic's tab: at the strip's end, or among its tabs in the one bar.
    @ViewBuilder private func boardTools(_ gerbersToggle: DViewerGerbersToggle, _ splitToggle: DViewerSplitToggle) -> some View {
        if gerbersToggle.visible {
            Rectangle().fill(BackplaneDesign.line).frame(width: 1, height: 22)
            Button {
                let out = railState.toggleGerbers(currentTab: tab)
                railState = out.state
                if out.tabChanged {
                    target = nil
                    tab = out.tab
                }
            } label: {
            if oneBar { DuoEditorTab(tab: "Gerbers", label: Tr.t("Gerbers"), active: gerbersToggle.active).background(BackplaneDesign.panel) } else {
                VStack(spacing: 0) {
                    Text(Tr.t("Gerbers"))
                        .dui(13, weight: gerbersToggle.active ? .semibold : .regular)
                        .foregroundStyle(gerbersToggle.active ? BackplaneDesign.accent : BackplaneDesign.dim)
                        .padding(.horizontal, 10)
                        .frame(minHeight: 42)
                    Rectangle()
                        .fill(gerbersToggle.active ? BackplaneDesign.accent : Color.clear)
                        .frame(height: 2)
                }
                .background(BackplaneDesign.panel)
            }
            }
            .fixedSize(horizontal: true, vertical: false)
            .accessibilityIdentifier("data.vtab.Gerbers")
            .accessibilityAddTraits(gerbersToggle.active ? [.isSelected] : [])
        }
        if splitToggle.visible {
            Rectangle().fill(BackplaneDesign.line).frame(width: 1, height: 22)
            Button {
                let out = railState.toggleSplit(currentTab: tab, lastDesignTab: lastDesignTab)
                railState = out.state
                if out.tabChanged {
                    target = nil
                    tab = out.tab
                }
            } label: {
            if oneBar { DuoEditorTab(tab: "Split", label: Tr.t("Split"), active: splitToggle.active).background(BackplaneDesign.panel) } else {
                VStack(spacing: 0) {
                    Image(systemName: "rectangle.split.2x1")
                        .font(.system(size: 15, weight: splitToggle.active ? .semibold : .regular))
                        .foregroundStyle(splitToggle.active ? BackplaneDesign.accent : BackplaneDesign.dim)
                        .frame(width: 44, height: 42)
                    Rectangle()
                        .fill(splitToggle.active ? BackplaneDesign.accent : Color.clear)
                        .frame(width: 44, height: 2)
                }
                .background(BackplaneDesign.panel)
            }
            }
            .fixedSize(horizontal: true, vertical: false)
            .accessibilityIdentifier("data.vtab.Split")
            .accessibilityLabel(Tr.t("Split"))
            .accessibilityAddTraits(splitToggle.active ? [.isSelected] : [])
        }
    }
    @ViewBuilder private var whyRow: some View {
            if !railState.disabledWhy.isEmpty {
                Text(Tr.t(railState.disabledWhy)).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 6)
                    .background(BackplaneDesign.background).accessibilityIdentifier("data.vtab.why")
            }
    }
    /// Today's rows over a page.
    @ViewBuilder private func oldHead(strip: [DViewerRailTab], gerbersToggle: DViewerGerbersToggle, splitToggle: DViewerSplitToggle, scope: BoardPreference, board: DBoardRow?, schPath: String) -> some View {
            // the strip scrolls on a phone: the tab on show is brought into view (on open, on a change), and a fade at the end says there is more
            HStack(spacing: 0) {
                if oneBar, paneClose == nil, barEdge == nil {
                    Button { dismiss() } label: { DuoBarIcon(name: "chevron.left", color: BackplaneDesign.text) }
                        .buttonStyle(.plain).accessibilityLabel(Tr.t("Back")).accessibilityIdentifier("data.back")
                }
                ScrollViewReader { proxy in
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 0) {
                        ForEach(Array(strip.enumerated()), id: \.element.id) { idx, item in
                            if idx > 0 && !item.group.isEmpty && !strip[idx - 1].group.isEmpty && item.group != strip[idx - 1].group {
                                Rectangle()
                                    .fill(BackplaneDesign.line)
                                    .frame(width: 1, height: 18)
                                    .padding(.horizontal, 2)
                            }
                            let t = item.tab
                            let active = ViewerRail.isTabLit(item, currentTab: tab, entries: railState.entries)
                            let label = Tr.t(item.label.isEmpty ? t : item.label)
                            Button {
                                let out = railState.tap(item, currentTab: tab)
                                railState = out.state
                                if out.tabChanged {
                                    mgmtOpen = ""
                                    if ViewerRail.isSplitDesignTab(out.tab) { lastDesignTab = out.tab }
                                    target = nil
                                    tab = out.tab
                                    if out.stopWatch { client.stopWatching(thread.id) }
                                }
                            } label: {
                                if oneBar { DuoEditorTab(tab: t, label: label, active: active, disabled: item.disabled, badge: item.badge).background(BackplaneDesign.panel) } else { VStack(spacing: 0) {
                                    HStack(spacing: 5) {
                                        Text(label).dui(15, weight: active ? .semibold : .regular)
                                            .foregroundStyle(active ? BackplaneDesign.accent : item.disabled ? BackplaneDesign.faint : BackplaneDesign.dim)
                                        if let badge = item.badge {
                                            DViewerRailBadgeView(badge: badge)
                                        }
                                    }
                                    .padding(.horizontal, 10)
                                    .frame(minWidth: 44, minHeight: 42)
                                    Rectangle()
                                        .fill(active ? BackplaneDesign.accent : Color.clear)
                                        .frame(height: 2)
                                }
                                .background(BackplaneDesign.panel) }
                            }
                            .accessibilityIdentifier("data.vtab." + t)
                            .accessibilityAddTraits(active ? [.isSelected] : [])
                            .accessibilityValue(
                                item.disabled
                                    ? (item.why.isEmpty ? Tr.t("Disabled") : Tr.t("Disabled") + ": " + Tr.t(item.why))
                                    : (item.badge.map { $0.isDot ? "" : $0.text } ?? "")
                            )
                            .accessibilityHint(item.disabled ? Tr.t(item.why) : "")
                            .id(t)
                        }
                        if oneBar {
                            boardTools(gerbersToggle, splitToggle)
                            if let path = renderPath { renderHeader(path, inBar: true) }
                        }
                    }
                }
                .onChange(of: tab, initial: true) { _, t in
                    if ViewerRail.isSplitDesignTab(t) { lastDesignTab = t }
                    withAnimation { proxy.scrollTo(t, anchor: .center) }
                }
                .clipped() // (a list runs on under a bar at the side: no tabs behind its buttons)
                }
                .overlay(alignment: .trailing) {
                    LinearGradient(colors: [BackplaneDesign.panel.opacity(0), BackplaneDesign.panel], startPoint: .leading, endPoint: .trailing).frame(width: 12).allowsHitTesting(false)
                }
                if !oneBar { boardTools(gerbersToggle, splitToggle) }
                if oneBar, client.streamer { StreamerBadge(compact: true) }
                if oneBar, barEdge == nil, let paneClose {
                    Rectangle().fill(BackplaneDesign.line).frame(width: 1, height: 22)
                    Button(action: paneClose) { DuoBarIcon(name: "xmark", color: BackplaneDesign.text) }
                        .buttonStyle(.plain).accessibilityLabel(Tr.k("duo.viewer.close")).accessibilityIdentifier("duo.pane.close")
                }
            }
            .background(BackplaneDesign.panel)
            .dChromeCap().barHead()
            whyRow
            DLine()
            if let backends = files?.edaBackends, backends.count > 1, ["Board", "Schematic", "3D", "Split"].contains(tab) {
                HStack(spacing: 8) {
                    Text(Tr.k("eda.backend")).dmono(11).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: true, vertical: false)
                    Spacer(minLength: 4)
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(backends, id: \.self) { b in
                                let on = files?.cad == b
                                Button {
                                    guard !on else { return }
                                    Task {
                                        if let updated = await client.setViewerEda(thread.id, backend: b) {
                                            guard scope == preference else { return }
                                            linkedBoard = ""
                                            sheetPick = ""
                                            target = nil
                                            accept(updated, scope: scope)
                                            railRefreshTick += 1
                                        }
                                    }
                                } label: {
                                    Text(b == "kicad" ? Tr.t("KiCad") : b)
                                        .dmono(12, bold: on)
                                        .foregroundStyle(on ? BackplaneDesign.onAccent : BackplaneDesign.text)
                                        .padding(.horizontal, 12)
                                        .frame(minWidth: 44, minHeight: 44)
                                        .background(on ? BackplaneDesign.accent : BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
                                        .overlay(RoundedRectangle(cornerRadius: DRadius.control).stroke(on ? BackplaneDesign.accent : BackplaneDesign.line, lineWidth: 1))
                                        .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityIdentifier("data.viewer.eda.\(b)")
                                .accessibilityAddTraits(on ? [.isSelected] : [])
                            }
                        }
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(BackplaneDesign.panel)
                .dChromeCap()
                DLine()
            }
            if !oneBar, let path = renderPath { renderHeader(path, inBar: false) }
            let pickerLayout = verticalSize == .compact || oneBar ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
            if verticalSize != .compact || mgmtOpen.isEmpty {
                pickerLayout {
                    if let on = board, ["Board", "Schematic", "3D", "Split"].contains(tab) {
                        let bn = boardName(on.label)
                        DataPickerHead(what: Tr.t("Board"), name: bn.0, sub: bn.1, compact: oneBar) { choosing = "boards" }.accessibilityIdentifier("data.viewer.boards")
                    }
                    if (tab == "Schematic" || tab == "Split"), sheets.count > 1 {
                        let root = files?.root ?? ""
                        let on = DSheet.active(sheets, path: schPath, instanceId: instance, root: root) ?? sheets[0]
                        let parent = DSheet.parent(sheets, of: on)
                        DataPickerHead(
                            what: Tr.t("Sheet"),
                            name: on.name,
                            sub: Tr.ios_viewer_sheets_n(n: sheets.count),
                            compact: oneBar,
                            upAction: parent.map { p in { openSheet(p.id) } },
                            upLabel: parent?.name ?? ""
                        ) { choosing = "sheets" }.accessibilityIdentifier("data.viewer.sheets")
                    }
                }
            }
    }
    private func newHead(_ nav: ViewerNav) -> some View {
        ViewerHead(nav: nav, look: ViewerLook.current, back: paneClose == nil && barEdge == nil ? { dismiss() } : nil,
                   close: barEdge == nil ? paneClose : nil, streamer: client.streamer) {
            if let path = renderPath { renderHeader(path, inBar: true) }
        }.barHead()
    }
    private func openPage(_ item: DViewerRailTab) {
        let out = railState.tap(item, currentTab: tab)
        railState = out.state
        guard out.tabChanged else { return }
        mgmtOpen = ""
        if ViewerRail.isSplitDesignTab(out.tab) { lastDesignTab = out.tab }
        target = nil
        tab = out.tab
        if out.stopWatch { client.stopWatching(thread.id) }
    }
    private func toggled(_ out: ViewerRailTapOutcome) {
        railState = out.state
        if out.tabChanged { target = nil; tab = out.tab }
    }
    private func setBackend(_ b: String, scope: BoardPreference) {
        guard files?.cad != b else { return }
        Task {
            if let updated = await client.setViewerEda(thread.id, backend: b) {
                guard scope == preference else { return }
                linkedBoard = ""; sheetPick = ""; target = nil
                accept(updated, scope: scope)
                railRefreshTick += 1
            }
        }
    }
    private func pickBoard(_ v: String, scope: BoardPreference) {
        guard scope == loadedScope, scope == preference, let files, files.boards.contains(where: { $0.value == v }) else { return }
        scope.pick(v, available: files.boards.map(\.value))
        linkedBoard = ""; boardPick = v; target = nil; sheetPick = ""; instance = ""; standaloneRoot = ""
    }
    private func makeNav(strip: [DViewerRailTab], gerbers: DViewerGerbersToggle, split: DViewerSplitToggle, scope: BoardPreference) -> ViewerNav {
        let design = ViewerLook.design.contains(tab)
        let board = design ? files?.board(boardPick) : nil
        let all = tab == "Schematic" || tab == "Split" ? sheets : []
        let shown = target?.tab == "Schematic" ? target!.path : (sheetPick.isEmpty ? (board?.sch ?? "") : sheetPick)
        let sheet = all.count > 1 ? DSheet.active(all, path: shown, instanceId: instance, root: files?.root ?? "") ?? all.first : nil
        let entries = railState.entries, now = tab
        return ViewerNav(
            pages: strip, tab: tab, lit: { ViewerRail.isTabLit($0, currentTab: now, entries: entries) }, openPage: openPage,
            gerbers: gerbers, split: split,
            toggleGerbers: { toggled(railState.toggleGerbers(currentTab: tab)) },
            toggleSplit: { toggled(railState.toggleSplit(currentTab: tab, lastDesignTab: lastDesignTab)) },
            backends: design ? files?.edaBackends ?? [] : [], backend: files?.cad ?? "", setBackend: { setBackend($0, scope: scope) },
            boards: design ? files?.boards ?? [] : [], board: board, pickBoard: { pickBoard($0, scope: scope) },
            sheets: all, sheet: sheet, parent: sheet.flatMap { DSheet.parent(all, of: $0) }, openSheet: openSheet, browse: { choosing = $0 })
    }
    /// BOM, Checks and Plan; with the dock, the pages' button stands beside them.
    private func lowerEdge(_ nav: ViewerNav, project: String) -> some View {
        HStack(alignment: .bottom, spacing: 0) {
            if ViewerLook.current == .dock, mgmtOpen.isEmpty { ViewerPlacesButton(nav: nav).layoutPriority(1) }
            if client.has("mgmt") {
                DataMgmtStrip(client: client, project: project, home: files?.root ?? "", thread: thread.id, open: $mgmtOpen, locate: locate)
            } else if ViewerLook.current == .dock { Spacer(minLength: 0) }
        }
        .background(ViewerLook.current == .dock ? Kit.ground : .clear)
    }
    /// What floats at the drawing's upper corner: Back and Render over the dock's bare pages, the board and sheet with the strip.
    @ViewBuilder private func corner(_ nav: ViewerNav) -> some View {
        if ViewerLook.current == .dock, ViewerLook.bare.contains(tab), mgmtOpen.isEmpty {
            HStack(spacing: Kit.Space.small) {
                if barEdge == nil {
                    if let paneClose {
                        KitIconButton(symbol: "xmark", label: Tr.k("duo.viewer.close"), action: paneClose).accessibilityIdentifier("duo.pane.close").kitFloating(in: Circle())
                    } else { ViewerBack { dismiss() }.kitFloating(in: Circle()) }
                }
                if let path = renderPath, files?.sexcrandr == true { renderHeader(path, inBar: true).kitFloating(in: Capsule()) }
                if client.streamer { StreamerBadge(compact: true) }
            }
            .padding(Kit.Space.small).dChromeCap()
        } else if ViewerLook.current == .strip, ["Board", "Schematic"].contains(tab), mgmtOpen.isEmpty, nav.hasPlace {
            ViewerPlaceMenu(nav: nav).kitFloating(in: Capsule()).padding(Kit.Space.small).dChromeCap()
        }
    }
    var body: some View {
        let hasRail = client.has("rail")
        let hasProjectRail = client.has("rail.project")
        let hasGerbers = client.has("gerbers")
        let online = client.conn == .online
        let liveThread = client.threads.first { $0.id == thread.id }
        let scope = preference
        let designStep = client.entries[thread.id]?.last(where: { $0.kind == "step" })?.id ?? ""
        let filesKey = [client.usingKey, thread.project, thread.id, String(online), liveThread?.state ?? "", designStep, filesListingSig]
        // Keep shell creation behind a deliberate tap. Never auto-select it on open or on a rail refresh.
        let terminal = paneClose != nil && client.has("termChat") && liveThread != nil
        let strip = railState.strip(hasRail: hasRail, gerbersSupported: hasGerbers) + (terminal ? [
            DViewerRailTab(id: "terminal", tab: "Terminal", label: Tr.k("palette.terminal"), group: "tools", disabled: false, on: tab == "Terminal", why: "")
        ] : [])
        let splitToggle = railState.splitToggle(hasRail: hasRail, currentTab: tab)
        let gerbersToggle = railState.gerbersToggle(hasRail: hasRail, gerbersSupported: hasGerbers, currentTab: tab)
        let railKey = [
            thread.id,
            online ? "1" : "0",
            hasRail ? "1" : "0",
            hasProjectRail ? "1" : "0",
            hasGerbers ? "1" : "0",
            liveThread?.state ?? "",
            String(liveThread?.state == "working" ? 0 : (liveThread?.updatedAt ?? 0)),
            files?.root ?? "",
            files?.pcb ?? "",
            files?.sch ?? "",
            String(files?.boards.count ?? 0),
            client.plots.frame?.key ?? "",
            client.plots.frame?.none ?? "",
            client.plots.mesh?.none ?? "",
            filesListingSig,
            String(railRefreshTick),
        ].joined(separator: "|")
        let look = ViewerLook.current
        let bare = look == .dock && ViewerLook.bare.contains(tab) && mgmtOpen.isEmpty
        let nav = makeNav(strip: strip, gerbers: gerbersToggle, split: splitToggle, scope: scope)
        VStack(spacing: 0) {
            let board = files?.board(boardPick)
            let pcbPath = target?.tab == "Board" ? target!.path : (board?.pcb ?? "")
            let schPath = target?.tab == "Schematic" ? target!.path : (sheetPick.isEmpty ? (board?.sch ?? "") : sheetPick)
            if look == .today {
                oldHead(strip: strip, gerbersToggle: gerbersToggle, splitToggle: splitToggle, scope: scope, board: board, schPath: schPath)
            } else if !bare {
                newHead(nav)
            }
            if look != .today { whyRow }
            if look == .strip, ["3D", "Split"].contains(tab), nav.hasPlace { ViewerPlaceMenu(nav: nav).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, Kit.Space.small).background(Kit.ground) }
            let shownTarget = target?.tab == tab ? target?.path : nil
            let panelsOf = PlanFloorplannerLogic.resolveMgmtProject(
                targetPath: shownTarget,
                selectedBoard: board.map { PlanBoardRef(value: $0.value, pcb: $0.pcb, sch: $0.sch, project: $0.project) },
                boards: (files?.boards ?? []).map { PlanBoardRef(value: $0.value, pcb: $0.pcb, sch: $0.sch, project: $0.project) },
                root: files?.root ?? ""
            )
            Group {
                switch tab {
                case "Board":
                    ZStack(alignment: .bottom) {
                        DataPlotTab(client: client, thread: thread, kind: "board", path: pcbPath, has: files == nil || !(files?.pcb ?? "").isEmpty || board != nil || target != nil, none: "No board in this project yet", file: pcbPath.isEmpty ? files?.pcb ?? "" : pcbPath, root: files?.root ?? "", go: goLive, focus: $focus, drafts: $drafts)
                            .id("board|" + pcbPath)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                            .padding(.bottom, client.has("mgmt") || look == .dock ? 44 : 0).allowsHitTesting(mgmtOpen.isEmpty).accessibilityHidden(!mgmtOpen.isEmpty)
                        lowerEdge(nav, project: panelsOf)
                    }
                case "Schematic":
                    ZStack(alignment: .bottom) {
                        DataPlotTab(client: client, thread: thread, kind: "schematic", path: schPath, has: files == nil || !(files?.sch ?? "").isEmpty || board != nil || target != nil, none: "No schematic in this project yet", tree: standaloneRoot.isEmpty ? (board?.sch ?? "") : standaloneRoot, openSheet: openSheet, sheets: sheets, sheetInstance: instance, awaitingSheet: pendingSheet, file: schPath.isEmpty ? files?.sch ?? "" : schPath, root: files?.root ?? "", go: goLive, focus: $focus, drafts: $drafts)
                            .id("sch|" + schPath)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                            .padding(.bottom, client.has("mgmt") || look == .dock ? 44 : 0).allowsHitTesting(mgmtOpen.isEmpty).accessibilityHidden(!mgmtOpen.isEmpty)
                        lowerEdge(nav, project: panelsOf)
                    }
                // unknown files (no hub yet) still open the 3D view: it shows the model it showed last
                case "3D": DataPlotTab(client: client, thread: thread, kind: "3d", path: board?.pcb ?? "", has: files == nil || !(files?.pcb ?? "").isEmpty || board != nil, none: "No board in this project yet", go: goLive, focus: $focus, drafts: $drafts)
                case "Gerbers": VStack(spacing: 0) { DataPlotTab(client: client, thread: thread, kind: "gerbers", path: "", has: true, none: "No Gerber files in this project yet", focus: $focus, drafts: $drafts); if look == .dock { lowerEdge(nav, project: "") } }
                case "Split": DataSplitTab(client: client, thread: thread, files: files, board: board, sheetPick: sheetPick, sheetInstance: instance, standaloneRoot: standaloneRoot, sheets: sheets, openSheet: openSheet)
                case "Terminal": DuoTerminal(client: client, thread: thread).id(thread.id)
                case "Diff": DataDiffTab(client: client, thread: thread)
                case "Review": DataReviewTab(client: client, thread: thread)
                case "Mech": DataMechTab(client: client, thread: thread, open: target?.tab == "Mech" ? target!.path : nil, go: goLive, drafts: $drafts)
                case "System": DataSystemTab(systems: files?.systems, openAssembly: { rel in target = ("Mech", rel); tab = "Mech"; railState = railState.onLocalSelect() }) { rel in target = ("Board", rel); tab = "Board"; railState = railState.onLocalSelect() }
                case "Files": DataFilesTab(
                    client: client,
                    thread: thread,
                    start: ["kicad_pcb", "kicad_sch", "pcbdoc", "schdoc"].contains(ext(openFile)) ? "" : openFile,
                    line: line,
                    refreshKey: "\(liveThread?.state ?? "")|\(liveThread?.updatedAt ?? 0)",
                    onListingChanged: { filesListingSig = $0 }
                ) { target = $0; tab = $0.tab; railState = railState.onLocalSelect() }
                case "Browser": DataBrowserTab(client: client, thread: thread)
                case "": Color.clear
                default: DataBrowserTab(client: client, thread: thread)
                }
            }
            .overlay(alignment: .topLeading) { corner(nav) }
        }
        .modifier(DShortPane(short: $short, vertical: verticalSize))
        .onAppear {
            if let step = session?.live { session?.live = nil; goLive(step) }
            #if DEBUG
            client.agentLive.act(thread: thread.id)
            #endif
        }
        .background(BackplaneDesign.background)
        // (beside its thread the title is already there)
        .modifier(ViewerBar(title: paneClose != nil ? Tr.t("Viewer") : thread.title.isEmpty ? Tr.t("New thread") : thread.title, hidden: oneBar || look != .today))
        .onChange(of: hasRail) { _, now in
            railState = railState.onFeatureChanged(hasRail: now)
        }
        .task(id: filesKey) {
            if let loadedScope, loadedScope != scope {
                files = nil; self.loadedScope = nil; linkedBoard = ""; boardPick = ""; target = nil
                sheetPick = ""; instance = ""; focus = nil
            }
            guard online else { return }
            if files == nil {
                // a slow or dropped answer is asked again (three tries): without it the picker and the pages' files never came until the viewer was reopened
                for i in 0..<3 {
                    let reply = await client.viewerFiles(thread.id)
                    guard !Task.isCancelled else { return }
                    if let reply { accept(reply, scope: scope); break }
                    try? await Task.sleep(nanoseconds: UInt64(1_500_000_000 * (i + 1)))
                    guard !Task.isCancelled else { return }
                }
            } else if let updated = await client.viewerFiles(thread.id), !Task.isCancelled {
                accept(updated, scope: scope)
            }
            if !client.has("rail") && !(files?.pcb ?? "").isEmpty && tab == "Files" && openFile.isEmpty && railState.localSelectionSeq == 0 { tab = "Board" }
            #if DEBUG || BP_MEASURE
            // a check without hands: BACKPLANE_VTAB opens that tab (BACKPLANE_SELECT=viewer:<thread> opens the viewer)
            if let t = ProcessInfo.processInfo.environment["BACKPLANE_VTAB"], tabs.contains(t) { tab = t; railState = railState.onLocalSelect() }
            #endif
        }
        .task(id: railKey) {
            if !hasRail {
                railState = railState.onFeatureChanged(hasRail: false)
                return
            }
            guard online else { return }
            let (nextState, req) = railState.beginRequest(threadId: thread.id, hasRail: true)
            railState = nextState
            let got: DViewerRailReply?
            switch ViewerRail.railTarget(threadId: thread.id, hasProjectRail: hasProjectRail) {
            case .project(let pid):
                if let projReply = await client.viewerRailProject(pid, page: ViewerRail.idForTab(tab), diff: tab == "Diff") {
                    got = projReply
                } else {
                    got = await client.viewerRail(thread.id, page: ViewerRail.idForTab(tab), diff: tab == "Diff")
                }
            case .thread(let tid):
                got = await client.viewerRail(tid, page: ViewerRail.idForTab(tab), diff: tab == "Diff")
            }
            if let got {
                let out = railState.onReply(
                    req,
                    entries: got.rail,
                    has: got.has,
                    hasRail: client.has("rail"),
                    gerbersSupported: client.has("gerbers"),
                    currentTab: tab,
                    hasFileLink: !openFile.isEmpty,
                    openedTab: target?.tab ?? ""
                )
                if out.refetch {
                    railRefreshTick += 1
                } else if out.accepted {
                    railState = out.state
                    if out.stopWatch {
                        client.stopWatching(thread.id)
                    }
                    if out.tab != tab { target = nil }
                    tab = out.tab
                }
            } else {
                railState = railState.onFailure(req, hasRail: client.has("rail"))
            }
        }
        .onDisappear {
            session?.scope = scope
            session?.tab = tab
            session?.board = boardPick
            session?.sheet = sheetPick
            session?.instance = instance
            session?.drafts = drafts
            client.stopWatching(thread.id)
        }
        .onChange(of: target?.path) { _, path in
            // A file selected in Files must also drive the picker, 3D and BOM.
            if let path, let files { selectBoard(for: path, in: files) }
        }
        .onChange(of: files?.boards) { _, _ in
            if let path = target?.path, let files { selectBoard(for: path, in: files) }
        }
        .onChange(of: sheets) { _, rows in
            if let path = pendingSheet, let match = DSheet.match(rows, path: path) {
                pendingSheet = nil
                sheetPick = match.file == rows.first?.file ? "" : match.file
                instance = match.id
            }
        }
        .onChange(of: focus) { _, next in if next == nil { pendingSheet = nil } }
        .onChange(of: boardPick) { _, _ in pendingSheet = nil; sheetPick = ""; instance = ""; standaloneRoot = ""; focus = nil; mgmtOpen = "" }
        .onChange(of: tab) { _, _ in mgmtOpen = ""; if let f = focus, f.point != nil && tab != f.page { focus = nil } }
        .sheet(isPresented: Binding(get: { choosing != nil }, set: { if !$0 { choosing = nil } })) {
            if choosing == "boards", let on = files?.board(boardPick) {
                DataPickerList(title: Tr.t("Boards"), search: (files?.boards.count ?? 0) > 6, rows: (files?.boards ?? []).map { b in let (n, f) = boardName(b.label); return DataPickerRow(id: b.value, name: n, sub: [f, b.isDefault ? Tr.t("Default board") : ""].filter { !$0.isEmpty }.joined(separator: " · "), on: b.value == on.value, depth: 0) }) { v in
                    defer { choosing = nil }
                    guard scope == loadedScope, scope == preference, let files, files.boards.contains(where: { $0.value == v }) else { return }
                    scope.pick(v, available: files.boards.map(\.value))
                    linkedBoard = ""; boardPick = v; target = nil; sheetPick = ""; instance = ""; standaloneRoot = ""
                }
            } else {
                let cur = target?.tab == "Schematic" ? target!.path : (sheetPick.isEmpty ? (files?.board(boardPick)?.sch ?? "") : sheetPick)
                let current = DSheet.active(sheets, path: cur, instanceId: instance, root: files?.root ?? "") ?? sheets.first
                DataPickerList(title: Tr.t("Sheets"), search: sheets.count > 10, rows: sheets.enumerated().map { i, s in DataPickerRow(id: s.id, name: s.name, sub: (s.file as NSString).lastPathComponent, on: s.id == current?.id, depth: s.depth, path: DSheet.path(sheets, i)) }) { v in openSheet(v); choosing = nil }
            }
        }
    }
}

/// The project's multi-board systems as a list. A press opens a board, or the 3D assembly on the Mech tab.
struct DataSystemTab: View {
    let systems: [DBoardSystem]?
    let openAssembly: (String) -> Void
    let open: (String) -> Void
    var body: some View {
        if let systems {
            if systems.isEmpty {
                Text(Tr.k("hub.view.system.none")).dui(14).foregroundStyle(BackplaneDesign.dim).padding(24).accessibilityIdentifier("data.system.none")
                Spacer(minLength: 0)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(systems.enumerated()), id: \.offset) { i, s in
                            // One stack for a whole system: a board's row is known by its place, which is the same in each system, and the lazy
                            // stack must not see two rows with one id.
                            VStack(alignment: .leading, spacing: 0) {
                                DLine()
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(s.title).dui(15, weight: .semibold).foregroundStyle(BackplaneDesign.text)
                                    Text(s.paths).dmono(11).foregroundStyle(BackplaneDesign.dim)
                                    ForEach(s.troubles, id: \.self) { Text($0).dui(13).foregroundStyle(BackplaneDesign.warn) }
                                    if s.boards.isEmpty && s.unread.isEmpty { Text(Tr.k("gpui.c.system.no.boards")).dui(13).foregroundStyle(BackplaneDesign.dim) }
                                }
                                .padding(.horizontal, 14).padding(.vertical, 10)
                                if !s.asmRel.isEmpty {
                                    Button { openAssembly(s.asmRel) } label: {
                                        Text(Tr.k("gpui.c.system.assembly")).dui(14, weight: .semibold).foregroundStyle(BackplaneDesign.accent)
                                            .padding(.horizontal, 14).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
                                    }
                                    .buttonStyle(.plain).accessibilityIdentifier("data.system.\(i).assembly")
                                }
                                ForEach(Array(s.boards.enumerated()), id: \.offset) { _, b in row(b, system: i) }
                            }
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .accessibilityIdentifier("data.system.list")
            }
        } else { ProgressView().padding(24); Spacer(minLength: 0) }
    }
    private func row(_ b: DSystemBoard, system: Int) -> some View {
        Button { open(b.rel) } label: {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(b.name).dui(14).foregroundStyle(b.opens ? BackplaneDesign.text : BackplaneDesign.dim)
                    if !b.path.isEmpty { Text(b.path).dmono(11).foregroundStyle(BackplaneDesign.dim) }
                }
                .multilineTextAlignment(.leading)
                Spacer(minLength: 8)
                if !b.note.isEmpty { Text(b.note).dui(12).foregroundStyle(b.missing ? BackplaneDesign.warn : BackplaneDesign.dim).multilineTextAlignment(.trailing) }
            }
            .padding(.horizontal, 14).padding(.vertical, 8).frame(minHeight: 44).contentShape(Rectangle())
        }
        .buttonStyle(.plain).disabled(!b.opens)
        .accessibilityIdentifier(b.rowId(system: system))
    }
}

struct DViewerRailBadgeView: View {
    let badge: DViewerRailBadge
    var body: some View {
        let toneColor: Color = {
            switch badge.tone {
            case "bad": return BackplaneDesign.bad
            case "warn": return BackplaneDesign.warn
            case "ok": return BackplaneDesign.ok
            case "dim": return BackplaneDesign.dim
            default: return BackplaneDesign.accent
            }
        }()
        if badge.isDot {
            Circle()
                .fill(toneColor)
                .frame(width: 6, height: 6)
                .accessibilityHidden(true)
        } else if badge.tone == "bad" || badge.tone == "ok" {
            Text(verbatim: streamed(badge.text))
                .dmono(10)
                .foregroundStyle(Color.white)
                .padding(.horizontal, 4)
                .frame(minWidth: 16, minHeight: 15)
                .background(RoundedRectangle(cornerRadius: 4).fill(toneColor))
                .accessibilityHidden(true)
        } else if badge.tone == "warn" {
            // Outlined pill distinguishes warn from solid bad in greyscale
            Text(verbatim: streamed(badge.text))
                .dmono(10)
                .foregroundStyle(toneColor)
                .padding(.horizontal, 4)
                .frame(minWidth: 16, minHeight: 15)
                .background(
                    RoundedRectangle(cornerRadius: 4)
                        .fill(BackplaneDesign.panel)
                        .overlay(RoundedRectangle(cornerRadius: 4).stroke(toneColor, lineWidth: 1.2))
                )
                .accessibilityHidden(true)
        } else {
            Text(verbatim: streamed(badge.text))
                .dmono(10)
                .foregroundStyle(toneColor)
                .padding(.horizontal, 4)
                .frame(minWidth: 16, minHeight: 15)
                .background(
                    RoundedRectangle(cornerRadius: 4)
                        .fill(toneColor.opacity(0.16))
                        .overlay(RoundedRectangle(cornerRadius: 4).stroke(toneColor.opacity(0.55), lineWidth: 1))
                )
                .accessibilityHidden(true)
        }
    }
}

/// The bar a picker shows on the page: what it is, the choice whole, a line under it, and Change.
struct DataPickerHead: View {
    let what: String; let name: String; let sub: String
    /// One line, two pickers to a row: the name and that it opens a list
    var compact = false
    var upAction: (() -> Void)? = nil
    var upLabel: String = ""
    let press: () -> Void
    var body: some View {
        HStack(spacing: 0) {
            if let upAction {
                Button(action: upAction) {
                    Image(systemName: "arrow.up")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(BackplaneDesign.accent)
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(upLabel)
                .accessibilityIdentifier("data.viewer.sheets.up")
            }
            Button(action: press) {
                if compact {
                    HStack(spacing: 6) {
                        Text(name).dmono(12, bold: true).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.middle)
                        Image(systemName: "chevron.up.chevron.down").font(.system(size: 10, weight: .semibold)).foregroundStyle(BackplaneDesign.accent)
                        Spacer(minLength: 0)
                    }.padding(.horizontal, 12).frame(minHeight: 44).contentShape(Rectangle())
                        .accessibilityElement(children: .ignore).accessibilityLabel(streamed(what + ": " + name)).accessibilityValue(streamed(sub))
                } else { HStack(spacing: 10) {
                    Text(what.uppercased()).dmono(10).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: true, vertical: false)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(name).dmono(13, bold: true).foregroundStyle(BackplaneDesign.text).lineLimit(2).multilineTextAlignment(.leading)
                        if !sub.isEmpty { Text(sub).dmono(10).foregroundStyle(BackplaneDesign.dim).lineLimit(1).truncationMode(.head) }
                    }.layoutPriority(1)
                    Spacer(minLength: 4)
                    Text(Tr.t("Change")).dmono(12, bold: true).foregroundStyle(BackplaneDesign.accent).fixedSize(horizontal: true, vertical: false)
                }.padding(.horizontal, 12).padding(.vertical, 8).frame(minHeight: 44).contentShape(Rectangle()) }
            }.buttonStyle(.plain)
        }.background(BackplaneDesign.panel).overlay(alignment: .bottom) { DLine() }.dChromeCap()
    }
}
/// `path`: a sheet's parent path ("Power / Regulators"), shown in place of `sub` while a search lists the rows flat.
struct DataPickerRow: Identifiable { let id: String; let name: String; let sub: String; let on: Bool; let depth: Int; var path: String = "" }
/// A picker's list in a sheet from the bottom: its title and Done, a search field when there are many, the rows (two lines each, indented by depth, the one on show ticked).
/// A search keeps the rows whose name or second line has every word, flat (no indent), a sheet under its parent path.
struct DataPickerList: View {
    let title: String; let search: Bool; let rows: [DataPickerRow]; let pick: (String) -> Void
    @State private var q = ""
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text(title.uppercased()).dmono(11).foregroundStyle(BackplaneDesign.dim)
                Spacer()
                Button { dismiss() } label: {
                    Text(Tr.t("Done")).dmono(13, bold: true).foregroundStyle(BackplaneDesign.accent)
                        .frame(minWidth: 44, minHeight: 44, alignment: .trailing)
                        .contentShape(Rectangle())
                }.buttonStyle(.plain)
            }
            .padding(.horizontal, 14).frame(minHeight: 48)
            if search {
                TextField(Tr.t("Search"), text: $q)
                    .dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled()
                    .padding(.horizontal, 12).frame(minHeight: 44)
                    .dbox(fill: BackplaneDesign.panel)
                    .padding(.horizontal, 14).padding(.bottom, 8)
            }
            DLine()
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    let words = q.split(whereSeparator: { $0.isWhitespace }).map(String.init)
                    ForEach(rows.filter { r in words.allSatisfy { r.name.localizedCaseInsensitiveContains($0) || r.sub.localizedCaseInsensitiveContains($0) } }) { r in
                        let sub = !words.isEmpty && !r.path.isEmpty ? r.path : r.sub
                        Button { pick(r.id) } label: {
                            HStack(alignment: .center, spacing: 8) {
                                Text(r.on ? "✓" : "").dmono(13).foregroundStyle(BackplaneDesign.accent).frame(width: 18)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(r.name).dmono(13, bold: r.on).foregroundStyle(r.on ? BackplaneDesign.accent : BackplaneDesign.text).lineLimit(3).multilineTextAlignment(.leading)
                                    if !sub.isEmpty { Text(sub).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(2).multilineTextAlignment(.leading) }
                                }
                                Spacer(minLength: 0)
                            }.padding(.leading, CGFloat(14 + 14 * (words.isEmpty ? min(r.depth, 6) : 0))).padding(.trailing, 14).padding(.vertical, 6).frame(minHeight: 48).contentShape(Rectangle())
                        }.buttonStyle(.plain).background(r.on ? BackplaneDesign.panel : Color.clear).accessibilityIdentifier("data.pick." + r.id)
                    }
                }
            }
        }.background(BackplaneDesign.background).presentationDetents([.large])
    }
}

/// The hub's info text as inspector rows.
enum DPick {
    static func rows(_ info: String) -> [(String, String)] {
        info.replacingOccurrences(of: "\u{0}", with: ";").split(separator: ";").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }.map { f in
            if let e = f.firstIndex(of: "=") { return (String(f[..<e]), String(f[f.index(after: e)...])) }
            return ("", f)
        }
    }
    /// A part's links (issue #2581), as the desktop's card (screens/viewer.rs `card_links`): its datasheet when the hub gave a web address, and a
    /// search for its LCSC number, else its part number. (true: the datasheet, false: the search) and the address.
    static func links(_ info: String) -> [(Bool, URL)] {
        let r = rows(info.components(separatedBy: "\u{0}").first ?? "")
        let get = { (k: String) in (r.first { $0.0 == k }?.1 ?? "").trimmingCharacters(in: .whitespaces) }
        var out: [(Bool, URL)] = []
        let ds = get("datasheet")
        if (ds.hasPrefix("https://") || ds.hasPrefix("http://")) && !ds.contains(where: { $0.isWhitespace }), let u = URL(string: ds) { out.append((true, u)) }
        let q = { (t: String) in t.addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(CharacterSet(charactersIn: "-_.~"))) ?? "" }
        let (lcsc, mpn) = (get("lcsc"), get("mpn"))
        let s = !lcsc.isEmpty ? "https://www.lcsc.com/search?q=\(q(lcsc))" : !mpn.isEmpty ? "https://www.google.com/search?q=\(q(mpn))" : ""
        if let u = URL(string: s), !s.isEmpty { out.append((false, u)) }
        return out
    }
}

// Board, Schematic and 3D: the hub's plot on the Metal view
struct DataPlotTab: View {
    let client: DataClient
    let thread: DThread
    let kind: String
    let path: String
    let has: Bool
    let none: String
    /// The schematic whose sheets the hub reads (a picked board's top sheet; "" the project's own).
    var tree: String = ""
    var openSheet: (String) -> Void = { _ in }
    var sheets: [DSheet] = []
    var sheetInstance = ""
    var awaitingSheet: String?
    var file = ""
    var root = ""
    /// To an agent's step on another page or file
    var go: (AgentActivity) -> Void = { _ in }
    @Binding var focus: DesignFocus?
    @Binding var drafts: [String: DesignDraft]
    @State private var pins: [ReviewPin] = []
    @State private var note: DesignNote?
    @State private var searching = false
    @State private var hits: [[Int]] = []
    @State private var jump: UUID?
    @State private var point: [Float]?
    @State private var refresh = 0
    private var relative: String { DesignFocus.relative(file, root: root) }
    private var reviewing: Bool { !thread.id.hasPrefix("project-home-") && !root.isEmpty && !relative.isEmpty && comparing.isEmpty }

    @Environment(\.colorScheme) private var scheme
    @State private var layers: DLayers?
    @State private var refs: [DRef]?
    @State private var comparing = ""
    @State private var picked = ""
    @State private var info = ""
    @State private var menu = false
    @State private var error = ""
    @State private var cameraController = PlotCameraController()
    @State private var watch = DesignWatch()
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    @State private var mode = ViewerMode.move
    @Environment(\.barEdge) private var barEdge
    private var three: Bool { kind == "3d" }
    /// There is a thread to send marks to.
    private var markable: Bool { comparing.isEmpty && !thread.id.hasPrefix("project-home-") && client.threads.contains { $0.id == thread.id } }
    private var boxes: Bool { (kind == "board" || kind == "schematic") && comparing.isEmpty && client.boxSelects(thread) }
    /// The file on show, from the project's folder
    private var shownFile: String { relative.isEmpty ? (path.isEmpty ? file : path) : relative }
    private func boxed(_ r: CGRect, _ frame: PlotFrame?) {
        guard boxes, let frame, let canvas = cameraController.canvas else { return }
        clearPick()
        watch.box(r, on: canvas, frame: frame, kind: kind == "schematic" ? .schematic : .board, file: shownFile, layers: layers, client: client, thread: thread.id)
    }
    var body: some View {
        let head = three ? "0|" : kind == "schematic" ? "1|" : "0|"
        let expected = PlotStore.keys(kind: kind, root: root, path: path)
        let frame = client.plots.frame.flatMap { plot -> PlotFrame? in
            guard plot.key.hasPrefix(head) else { return nil }
            if !three && !root.isEmpty && comparing.isEmpty && !expected.isEmpty && !expected.contains(plot.key) { return nil }
            return plot
        }
        let mesh = three ? client.plots.mesh.flatMap { $0.key.hasPrefix("2|") ? $0 : nil } : nil
        let markKey = !markable ? "" : three ? (mesh?.mesh == nil ? "" : mesh!.key) : (frame?.none.isEmpty == true ? frame!.key : "")
        let draft = drafts[markKey]
        let drawing = mode.tool != nil && draft != nil
        let parts = mesh.flatMap { client.plots.parts.parts($0.key) }
        let live: LiveSteps = kind == "gerbers" || !comparing.isEmpty ? ([], []) : client.agentLive.steps(kind: three ? "board" : kind, file: three ? path : shownFile, root: root, thread: thread.id)
        let present = Set(frame?.chunks.map { $0.layer } ?? [])
        let bits = present.filter { $0 >= 0 && $0 < 32 }.reduce(UInt32(0)) { $0 | (1 << UInt32($1)) }
        ZStack(alignment: .topLeading) {
            if let v = plainViewer(open: three ? "3d" : kind, source: kind + "|" + path, picked: picked, off: layers?.off ?? 0, dim: layers?.dim ?? 0, lift: layers?.lift ?? 255, light: scheme == .light) {
                surface(v, frame: frame, mesh: mesh, parts: parts, draft: draft, live: live)
                .ignoresSafeArea(.keyboard)
                .accessibilityIdentifier("data.viewer.surface")
                .accessibilityValue([frame?.key, mesh?.mesh == nil ? nil : mesh?.key].compactMap { $0 }.joined(separator: "\n")) // what is on show, by the hub's keys (the switch tests read it)
            }
            if three && mesh?.mesh != nil {
                CADViewerHUD(
                    controller: cameraController,
                    bodies: [],
                    suppressBottomBar: !info.isEmpty || !(parts?.progress ?? "").isEmpty,
                    resetKey: path
                )
            }
            let say = !has ? none : !error.isEmpty ? error : (frame?.none ?? "").isEmpty ? (mesh.map { $0.decoding || $0.rough ? "" : $0.none } ?? "") : frame!.none
            if let progress = parts?.progress, !progress.isEmpty {
                // the parts still streaming in after the board
                Text(Tr.t(progress)).font(.system(.caption, design: .monospaced)).foregroundStyle(.secondary).padding(8).background(BackplaneDesign.panel.opacity(0.85)).padding(8)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading).allowsHitTesting(false).accessibilityIdentifier("data.viewer.parts")
            }
            if three, let detail = mesh?.detail, !detail.isEmpty {
                // a rough first picture of a STEP: its detail still loads, or why none comes
                Text(Tr.t(detail)).font(.system(.caption, design: .monospaced)).foregroundStyle(.secondary).padding(8).background(BackplaneDesign.panel.opacity(0.85)).padding(8)
                    .padding(.bottom, 60) // over the view buttons, which stay while the detail loads
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading).allowsHitTesting(false).accessibilityIdentifier("data.viewer.detail")
            }
            if let frame, frame.badReference { PlotRetry(plots: client.plots, frame: frame) }
            else if !say.isEmpty && three && mesh?.mesh != nil {
                // a model on show stays; why it may be old is said over it
                Text(Tr.t(say)).font(.system(.caption, design: .monospaced)).foregroundStyle(.secondary).padding(8).background(BackplaneDesign.panel.opacity(0.85)).padding(8)
                    .padding(.top, 54) // under the orientation triad and the view controls
                    .allowsHitTesting(false).accessibilityIdentifier("data.viewer.note")
            }
            else if !say.isEmpty { Text(Tr.t(say)).font(.system(.footnote, design: .monospaced)).foregroundStyle(.secondary).padding(24).frame(maxWidth: .infinity, maxHeight: .infinity) }
            else if three && (mesh?.mesh == nil || mesh?.decoding == true) { DLoading(text: Tr.t("Loading 3D model…")) }
            else if frame == nil && !three { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) }
            if !three, !present.isEmpty {
                if barEdge == nil { if ViewerLook.current == .today { controls() } else { ViewerToolRail(actions: actions).frame(maxWidth: .infinity, alignment: .trailing) } }
                menus(bits: bits, present: present)
            }
            if kind == "schematic", let focus, focus.name == "ref", hits.isEmpty, !info.isEmpty,
               let other = sheets.first(where: { $0.refs.contains(focus.value) }), other.file != file {
                Button { openSheet(other.id) } label: {
                    Label(Tr.k("viewer.sheet.open") + " · " + other.name, systemImage: "arrow.turn.down.right")
                        .padding(.horizontal, 12).frame(minHeight: 44).background(BackplaneDesign.panel)
                }.padding(.top, 54)
            }
            if !info.isEmpty && !drawing && draft?.writing == nil && !menu && refs == nil {
                let openTarget = kind == "schematic" ? DSheet.sheetTarget(info: info, sheets: sheets, currentFile: path.isEmpty ? (sheets.first?.file ?? file) : path, instanceId: sheetInstance, root: root) : nil
                GeometryReader { geo in
                    DesignInspector(
                        info: info,
                        source: frame?.key ?? "",
                        onOpenSheet: openTarget.map { targetId in { clearPick(); openSheet(targetId) } }
                    ) { next in
                        clearPick()
                        focus = next
                    }
                    .frame(maxWidth: 470).frame(height: info.contains(";") ? min(245, geo.size.height * 0.46) : min(112, geo.size.height * 0.45))
                    .padding(8).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
                }
            }
        }
        .overlay(alignment: .topLeading) {
            if !drawing && !menu && refs == nil { DesignCorner(live: live, watch: watch, top: cornerTop, go: go) }
        }
        .overlay(alignment: .bottom) { if boxes && !drawing && draft?.writing == nil { SelectionPrompt(client: client, thread: thread.id) } }
        .modifier(ViewerModes(client: client, thread: thread.id, modes: has && (frame != nil || mesh != nil) ? ViewerMode.main(selects: markable, marks: !markKey.isEmpty) : [],
                              mode: $mode, draft: draft, model: three, boxes: boxes, covered: menu || refs != nil || (!info.isEmpty && !drawing) || (boxes && !drawing && SelectionPrompt.shows(client, thread.id, deck)), actions: !three && !present.isEmpty ? actions : [], camera: cameraController, send: send, sent: {
            drafts[markKey] = nil
            mode = .move
        }))
        .onChange(of: markKey + "|" + mode.id, initial: true) {
            if mode.tool != nil, !markKey.isEmpty, drafts[markKey] == nil { drafts[markKey] = DesignDraft(key: markKey) }
            watch.boxing = mode == .select && boxes
            if mode.tool != nil { menu = false; refs = nil; clearPick() }
        }
        .onAppear { cameraController.onUserCamera = { [watch] in watch.touched() } }
        .task(id: DesignWatch.Key(live.here, at: three ? nil : frame?.at)) { await watch.resolve(live.here, frame: three ? nil : frame, client: client) }
        .sheet(isPresented: $searching) {
            DesignSearch { next in clearPick(); focus = next }
        }
        .sheet(item: $note, onDismiss: { refresh += 1 }) { n in
            NavigationStack {
                DataCommentsPage(client: client, thread: thread, anchor: n, file: relative, kind: kind)
                    .navigationTitle(Tr.k("review.comments")).navigationBarTitleDisplayMode(.inline)
                    .toolbar { ToolbarItem(placement: .confirmationAction) { Button(Tr.k("tour.done")) { note = nil } } }
            }.presentationDetents([.medium, .large])
        }
        .task(id: "\(relative)|\(thread.state == "working" ? 0 : thread.updatedAt)|\(refresh)|\(reviewing)|\(client.conn == .online)") {
            guard reviewing, client.conn == .online else { pins = []; return }
            guard let all = try? await client.comments(thread.id), !Task.isCancelled else { return }
            let replies = Dictionary(grouping: all, by: \.parent)
            pins = all.filter { $0.parent.isEmpty && $0.kind != "code" && $0.line == 0 && DesignFocus.relative($0.file, root: root) == relative }.map {
                ReviewPin(id: $0.id, x: $0.x, y: $0.y, resolved: $0.resolved, count: replies[$0.id]?.count ?? 0)
            }
        }
        .onChange(of: frame?.at) { _, _ in
            if focus == nil { clearPick() }
        }
        .task(id: ProbeRequest(at: frame?.at, focus: focus, drawing: drawing, awaiting: awaitingSheet)) {
            guard let frame, !three, frame.none.isEmpty, !drawing else { return }
            if focus == nil {
                if jump != nil { hits = []; info = ""; jump = nil; point = nil }
                return
            }
            if let awaitingSheet {
                info = Tr.k("gpui.no.matches") + " · " + awaitingSheet
                return
            }
            await probe(frame)
        }
        .background(BackplaneDesign.view)
        .task(id: kind + "|" + path + "|\(has)|\(client.conn == .online)") {
            guard has else { return }
            error = ""; layers = nil; refs = nil; comparing = ""; info = ""; picked = ""
            do { try await client.watch(thread.id, kind: kind, path: path, tree: tree) } catch { self.error = error.localizedDescription }
        }
        .task(id: "\(kind)|\(path)|\(bits)") { if !three && bits != 0 { act("", "", bits) } }
    }
    /// The plot itself, out of `body` for the type checker's sake.
    private func surface(_ v: Viewer, frame: PlotFrame?, mesh: MeshFrame?, parts: PartsFrame?, draft: DesignDraft?, live: LiveSteps) -> some View {
        let drawn = (frame?.none.isEmpty ?? true) ? frame : nil
        let kids: [DSheet] = kind == "schematic" ? DSheet.children(sheets, of: path.isEmpty ? (sheets.first?.file ?? file) : path, instanceId: sheetInstance, root: root) : []
        return PlotCanvasView(frame: drawn, mesh: mesh, parts: parts, scope: thread.id, viewer: v, cameraController: cameraController, pick: { p in
            // The canvas has already resolved overlapping pieces. A miss deselects.
            clearPick()
            guard let (at, idx) = p, let f = frame else { info = ""; picked = ""; return }
            picked = "\(at),\(idx)"
            Task { let t = await client.info(f.key, at: at, idx: idx); if client.plots.frame?.at == f.at && picked == "\(at),\(idx)" { info = t.isEmpty ? "piece \(at),\(idx)" : t } }
        }, sheet: openSheet, onNote: { x, y in
            if reviewing { note = DesignNote(x: x, y: y) }
        }, onPin: { note = DesignNote(parent: $0) }, pins: reviewing ? pins : [], draft: draft, tool: mode.tool,
            highlights: hits, focusID: jump, focusPoint: point, childSheets: kids,
            boxing: mode == .select && boxes, onBox: { boxed($0, frame) }, boxKept: watch.kept(client, thread.id),
            marks: live.here.isEmpty ? [] : watch.marks, follow: live.here.isEmpty ? nil : watch.follow)
    }
    private struct ProbeRequest: Equatable { var at: Date?; var focus: DesignFocus?; var drawing: Bool; var awaiting: String? }

    private func clearPick() {
        focus = nil
        info = ""
        picked = ""
        hits = []
        point = nil
        jump = nil
    }

    private func probe(_ frame: PlotFrame) async {
        guard let focus else { return }
        if let p = focus.point {
            guard focus.page == (kind == "board" ? "Board" : kind == "gerbers" ? "Gerbers" : "Schematic") else { return }
            hits = []
            point = p
            jump = focus.id
            info = focus.title
            return
        }
        do {
            guard let value = focus.probeValue(for: frame.key) else { clearPick(); return }
            let result: DesignMatches = try await client.call("viewer.probe", ["key": frame.key, "name": focus.name, "value": value])
            guard !Task.isCancelled, client.plots.frame?.at == frame.at else { return }
            point = nil
            hits = result.matches
            jump = focus.id
            guard let first = hits.first, first.count == 2 else { info = Tr.k("gpui.no.matches") + " · " + focus.value; return }
            let detail = await client.info(frame.key, at: first[0], idx: first[1])
            if !Task.isCancelled { info = detail.isEmpty ? focus.value : detail }
        } catch { if !Task.isCancelled { info = error.localizedDescription } }
    }

    /// To the thread: the hub draws the marks of a board or a schematic on the design itself; of anything else the view goes as a picture.
    private func send(_ draft: DesignDraft) async throws {
        guard let canvas = cameraController.canvas else { return }
        if reviewing && (kind == "board" || kind == "schematic") {
            try await client.sendMarks(draft, on: canvas, to: thread.id, layers: layers, light: scheme == .light)
        } else {
            try client.sendPicture(draft, on: canvas, to: thread.id, view: three ? "3D view" : kind == "gerbers" ? "Gerber files" : kind, file: three ? path : shownFile)
        }
    }
    private func search() { menu = false; refs = nil; searching = true }
    private func comment() {
        guard let c = cameraController.canvas else { return }
        let m = c.viewport.mm(CGPoint(x: c.bounds.midX, y: c.bounds.midY))
        note = DesignNote(x: Double(m[0]), y: Double(m[1]))
    }
    private func compare() {
        menu = false
        if !comparing.isEmpty { close() } else if refs != nil { refs = nil } else { Task { refs = await client.refs(thread.id) } }
    }
    /// The same as the row over the plot, for the bar at the side: the ones used most first, the system puts the last ones in its menu.
    private var actions: [ViewerAction] {
        var out = [ViewerAction(id: "design.fit", title: Tr.k("viewer.fit"), icon: "arrow.up.left.and.arrow.down.right") { cameraController.fit() }]
        if let l = layers { out.append(ViewerAction(id: "data.viewer.layers", title: Tr.t(l.layerHead), icon: "square.3.layers.3d", on: l.layerMode > 0 || menu) { refs = nil; menu.toggle() }) }
        guard kind != "gerbers" else { return out }
        out.append(ViewerAction(id: "design.search", title: Tr.k("common.search"), icon: "magnifyingglass", act: search))
        if reviewing { out.append(ViewerAction(id: "design.comment", title: Tr.k("native.review.comment"), icon: "bubble.left", act: comment)) }
        out.append(ViewerAction(id: comparing.isEmpty ? "data.viewer.compare" : "data.viewer.compare.close", title: Tr.t(comparing.isEmpty ? "Compare" : "Close compare"), icon: "rectangle.on.rectangle", on: refs != nil || !comparing.isEmpty, act: compare))
        return out
    }
    /// Under what stands at the upper corner already.
    private var cornerTop: CGFloat {
        if three { return 84 }
        switch ViewerLook.current {
        case .today: return barEdge == nil ? 62 : 8
        case .title: return 8
        case .strip, .dock: return 62
        }
    }
    private func controls() -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 4) {
                if let l = layers {
                    chip(Tr.t(l.layerHead), id: "data.viewer.layers", on: l.layerMode > 0 || menu) { refs = nil; menu.toggle() }
                }
                Button { cameraController.fit() } label: { Image(systemName: "arrow.up.left.and.arrow.down.right").frame(width: 44, height: 44).contentShape(Rectangle()) }
                    .accessibilityLabel(Tr.k("viewer.fit")).accessibilityIdentifier("design.fit")
                if kind != "gerbers" {
                    Button(action: search) { Image(systemName: "magnifyingglass").frame(width: 44, height: 44).contentShape(Rectangle()) }
                        .accessibilityLabel(Tr.k("common.search")).accessibilityIdentifier("design.search")
                    if reviewing {
                        Button(action: comment) { Image(systemName: "bubble.left").frame(width: 44, height: 44).contentShape(Rectangle()) }
                            .accessibilityLabel(Tr.k("native.review.comment")).accessibilityIdentifier("design.comment")
                    }
                    chip(Tr.t(comparing.isEmpty ? "Compare" : "Close compare"), id: comparing.isEmpty ? "data.viewer.compare" : "data.viewer.compare.close", on: refs != nil || !comparing.isEmpty, compare)
                }
            }
            .padding(.horizontal, 4)
            .background(BackplaneDesign.panel.opacity(0.94), in: RoundedRectangle(cornerRadius: DRadius.control))
            .overlay(RoundedRectangle(cornerRadius: DRadius.control).stroke(BackplaneDesign.line, lineWidth: 1))
        }.fixedSize(horizontal: false, vertical: true).padding(8).dChromeCap()
    }
    @ViewBuilder private func menus(bits: UInt32, present: Set<Int>) -> some View {
        let beside = ViewerLook.current != .today && barEdge == nil
        let top: CGFloat = beside || barEdge != nil ? 8 : 58
        if menu, let layers { DataLayerMenu(layers: layers, present: present) { a, v in act(a, v, bits) }.padding(.top, top).padding(.leading, 8).padding(.trailing, beside ? 64 : 8).frame(maxWidth: .infinity, alignment: beside ? .trailing : .leading) }
        if let rows = refs { DataRefMenu(rows: rows) { c in refs = nil; open(c) }.padding(.top, top).padding(.leading, 8).padding(.trailing, beside ? 64 : 8).frame(maxWidth: .infinity, alignment: beside ? .trailing : .leading) }
    }
    private func chip(_ label: String, id: String, on: Bool, _ tap: @escaping () -> Void) -> some View {
        Button(action: tap) { Text(label).dui(13, weight: .medium).foregroundStyle(on ? BackplaneDesign.accent : BackplaneDesign.text).padding(.horizontal, 12).frame(minHeight: 44).background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control)).overlay(RoundedRectangle(cornerRadius: DRadius.control).stroke(on ? BackplaneDesign.accent : BackplaneDesign.line, lineWidth: 1)).contentShape(Rectangle()) }
            .buttonStyle(.plain)
            .accessibilityIdentifier(id)
    }
    /// A press: the hub answers what it does; a comparison on show keeps its marks to the active layer.
    private func act(_ action: String, _ value: String, _ present: UInt32) {
        Task {
            let own = layers?.own ?? 0, focus = layers?.focus ?? ""
            var result = await client.layers(kind, present: present, own: own, focus: focus, action: action, value: value)
            if result == nil && kind == "gerbers" {
                result = await client.layers("board", present: present, own: own, focus: focus, action: action, value: value)
            }
            guard let r = result else { return }
            let moved = (layers?.layerBits ?? 0) != r.layerBits
            layers = r
            if moved && !comparing.isEmpty { try? await client.compare(thread.id, kind: kind, commit: comparing, bits: r.layerBits, path: path) }
        }
    }
    private func open(_ commit: String) {
        Task { do { try await client.compare(thread.id, kind: kind, commit: commit, bits: layers?.layerBits ?? 0, path: path); comparing = commit } catch { self.error = error.localizedDescription } }
    }
    private func close() {
        comparing = ""
        Task { do { try await client.watch(thread.id, kind: kind, path: path, tree: tree) } catch { self.error = error.localizedDescription } }
    }
}

/// KiCad's high contrast, as the hub lists it: how the others show (a board), a box per layer (show or hide it), its name (make it the active one, again: all back), a comparison's marks last, Reset layers.
struct DataLayerMenu: View {
    let layers: DLayers
    let present: Set<Int>
    let act: (String, String) -> Void
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if layers.layerModes {
                    HStack(spacing: 4) {
                        ForEach(Array([Tr.k("viewer.layers.all"), Tr.k("viewer.layers.dim"), Tr.k("viewer.layers.only")].enumerated()), id: \.offset) { i, label in
                            Button { act("mode", String(i)) } label: { Text(label).font(.system(.footnote, design: .monospaced)).foregroundStyle(layers.layerMode == i ? BackplaneDesign.accent : .primary).padding(.horizontal, 8).frame(minHeight: 44).overlay(RoundedRectangle(cornerRadius: DRadius.control).stroke(layers.layerMode == i ? BackplaneDesign.accent : .secondary.opacity(0.4))) }
                                .accessibilityIdentifier("data.layer.mode.\(i)")
                        }
                    }
                }
                ForEach((layers.layerList + layers.layerMarks).filter { present.contains($0.layer) }, id: \.layer) { l in
                    HStack(spacing: 10) {
                        Button { act("toggle", String(l.layer)) } label: { Rectangle().fill(l.on ? BackplaneDesign.accent : Color.clear).frame(width: 18, height: 18).overlay(Rectangle().stroke(.secondary.opacity(0.5))).frame(width: 44, height: 44).contentShape(Rectangle()) }.accessibilityLabel(l.name).accessibilityAddTraits(l.on ? .isSelected : [])
                            .accessibilityIdentifier("data.layer.box.\(l.layer)")
                        Button { act("pick", String(l.layer)) } label: { Text(l.name).font(.system(.footnote, design: .monospaced)).foregroundStyle(l.active ? BackplaneDesign.accent : .primary).frame(minHeight: 44).contentShape(Rectangle()) }
                            .accessibilityIdentifier("data.layer.name.\(l.layer)")
                    }
                }
                if layers.layerReset {
                    Button { act("reset", "") } label: {
                        Text(Tr.t("Reset layers")).font(.system(.footnote, design: .monospaced)).foregroundStyle(BackplaneDesign.accent)
                            .frame(minHeight: 44, alignment: .leading).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("data.layer.reset")
                }
            }.padding(8)
        }
        .frame(maxWidth: 320, maxHeight: 420).background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card)).overlay(RoundedRectangle(cornerRadius: DRadius.card).stroke(BackplaneDesign.line, lineWidth: 1)).accessibilityIdentifier("data.layer.menu")
    }
}

/// The versions a comparison may take, as the hub lists them; a press shows the Diff against that one.
struct DataRefMenu: View {
    let rows: [DRef]
    let pick: (String) -> Void
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 2) {
                if rows.isEmpty { Text(Tr.t("No versions to compare with")).font(.system(.footnote, design: .monospaced)).foregroundStyle(.secondary).padding(8) }
                ForEach(rows, id: \.self) { r in
                    Button { pick(r.commit) } label: {
                        HStack(spacing: 8) {
                            Text(Tr.t(r.kind)).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: true, vertical: false)
                            Text(r.label).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.tail)
                            Spacer(minLength: 0)
                        }
                        .font(.system(.footnote, design: .monospaced))
                        .padding(.horizontal, 8)
                        .frame(minHeight: 44)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("data.compare.\(r.commit)")
                }
            }.padding(8)
        }
        .frame(maxWidth: 320, maxHeight: 420).background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card)).overlay(RoundedRectangle(cornerRadius: DRadius.card).stroke(BackplaneDesign.line, lineWidth: 1)).accessibilityIdentifier("data.compare.menu")
    }
}

// Mech: the project's models, one at a time (fast cached-GLB default + SolidCraft Web button)
private struct DSolidCraftTarget: Identifiable { let id: String }

struct DataMechTab: View {
    let client: DataClient
    let thread: DThread
    let open: String?
    var go: (AgentActivity) -> Void = { _ in }
    @Binding var drafts: [String: DesignDraft]
    @State private var parts: [String]?
    @State private var part: String?
    @State private var solidCraftTarget: DSolidCraftTarget?
    var body: some View {
        VStack(spacing: 0) {
            if let fetched = parts {
                let ps = (open != nil && !open!.isEmpty && !fetched.contains(open!)) ? [open!] + fetched : fetched
                if ps.isEmpty { Text(Tr.t("No models in mech/ yet")).dui(14).foregroundStyle(BackplaneDesign.dim).padding(24) }
                else {
                    let active = part ?? open ?? ps.first
                    HStack(spacing: 8) {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 8) { ForEach(ps, id: \.self) { p in
                                let on = p == active
                                Button { part = p } label: {
                                    Text(p.split(separator: "/").last.map(String.init) ?? p)
                                        .dmono(14)
                                        .foregroundStyle(on ? BackplaneDesign.accent : BackplaneDesign.text)
                                        .padding(.horizontal, 12).frame(minHeight: 44)
                                        .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
                                        .overlay(RoundedRectangle(cornerRadius: DRadius.control).stroke(on ? BackplaneDesign.accent : BackplaneDesign.line, lineWidth: 1))
                                }.buttonStyle(.plain).accessibilityAddTraits(on ? .isSelected : []).accessibilityIdentifier("data.mech.part." + p)
                            } }.padding(.vertical, 8).padding(.leading, 12)
                        }
                        if let active, cadExt.contains(ext(active)) {
                            Button {
                                solidCraftTarget = DSolidCraftTarget(id: active)
                            } label: {
                                Text(Tr.k("solidcraft.web.open"))
                                    .dui(13, weight: .semibold)
                                    .foregroundStyle(BackplaneDesign.accent)
                                    .padding(.horizontal, 12).frame(minHeight: 44)
                                    .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
                                    .overlay(RoundedRectangle(cornerRadius: DRadius.control).stroke(BackplaneDesign.accent, lineWidth: 1))
                            }
                            .buttonStyle(.plain)
                            .padding(.trailing, 12)
                            .accessibilityIdentifier("data.mech.solidcraft")
                        }
                    }.background(BackplaneDesign.panel).dChromeCap()
                    DLine()
                    if let p = active {
                        DataMechSolid(client: client, thread: thread, path: p, go: go, drafts: $drafts)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                }
            } else { ProgressView().padding(24); Spacer(minLength: 0) }
        }
        .background(BackplaneDesign.view)
        .task { parts = await client.mech(thread.id); if let o = open { part = o } }
        .onChange(of: open) { _, o in if let o { part = o } }
        .fullScreenCover(item: $solidCraftTarget) { t in
            DataSolidCraftWebSheet(client: client, thread: thread, path: t.id)
        }
    }
}
struct DataMechSolid: View {
    let client: DataClient
    let thread: DThread
    let path: String
    var go: (AgentActivity) -> Void = { _ in }
    @State private var error = ""
    @State private var cameraController = PlotCameraController()
    @State private var watch = DesignWatch()
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    @State private var mode = ViewerMode.move
    @Binding var drafts: [String: DesignDraft]
    var body: some View {
        let mesh = client.plots.mesh.flatMap { $0.key.hasSuffix("/" + path) ? $0 : nil } // the part asked for, never the board's model of the 3D tab
        let bodies = mesh?.mesh?.bodies ?? []
        let live = client.agentLive.steps(kind: "mech", file: path, root: "", thread: thread.id)
        let exact = mesh?.mesh?.rough == false // marks and boxes wait for the model itself
        let boxes = client.boxSelects(thread) && exact
        let markKey = exact && !thread.id.hasPrefix("project-home-") && client.threads.contains { $0.id == thread.id } ? mesh!.key : ""
        let draft = drafts[markKey]
        ZStack {
            if let v = plainViewer(open: "mech", source: "mech|" + path, picked: "", off: 0, dim: 0, lift: 255) {
                PlotCanvasView(frame: nil, mesh: mesh, scope: thread.id, viewer: v, cameraController: cameraController,
                               onFiner: { [client] key, at, r in Task { _ = try? await client.call("viewer.refine", ["key": key, "at": at, "r": r], as: RefineReply.self) } }, pick: { _ in },
                               draft: draft, tool: mode.tool, boxing: mode == .select && boxes, onBox: { r in
                                   guard boxes, let mesh, let canvas = cameraController.canvas else { return }
                                   watch.box(r, on: canvas, mesh: mesh, file: path, client: client, thread: thread.id)
                               }, boxKept: watch.kept(client, thread.id),
                               working: !live.here.isEmpty, follow: live.here.isEmpty ? nil : watch.follow)
                    .ignoresSafeArea(.container, edges: .bottom).ignoresSafeArea(.keyboard)
                    .accessibilityIdentifier("data.mech.surface")
                    .accessibilityValue(mesh?.mesh == nil ? "" : mesh!.key) // what is drawn, by its key (the tests read it)
            }
            if mesh?.mesh != nil {
                CADViewerHUD(
                    controller: cameraController,
                    bodies: bodies,
                    suppressBottomBar: SelectionPrompt.shows(client, thread.id, deck),
                    resetKey: path
                )
            }
            if let detail = mesh?.detail, !detail.isEmpty {
                // a rough first picture of a STEP: its detail still loads, or why none comes
                Text(Tr.t(detail)).font(.system(.caption, design: .monospaced)).foregroundStyle(.secondary).padding(8).background(BackplaneDesign.panel.opacity(0.85)).padding(8)
                    .padding(.bottom, 60) // over the view buttons, which stay while the detail loads
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading).allowsHitTesting(false).accessibilityIdentifier("data.viewer.detail")
            }
            let say = !error.isEmpty ? error : (mesh.map { $0.decoding || $0.rough ? "" : $0.none } ?? "")
            if !say.isEmpty { Text(Tr.t(say)).font(.system(.footnote, design: .monospaced)).foregroundStyle(.secondary).padding(24) }
            else if mesh?.mesh == nil || mesh?.decoding == true { DLoading(text: Tr.t("Loading 3D model…")) }
        }
        .overlay(alignment: .topLeading) { DesignCorner(live: live, watch: watch, top: 84, go: go) }
        .overlay(alignment: .bottom) { if boxes && mode.tool == nil && draft?.writing == nil { SelectionPrompt(client: client, thread: thread.id) } }
        .modifier(ViewerModes(client: client, thread: thread.id, modes: ViewerMode.main(selects: boxes, marks: !markKey.isEmpty), mode: $mode, draft: draft, model: true, boxes: boxes, covered: boxes && mode.tool == nil && SelectionPrompt.shows(client, thread.id, deck), camera: cameraController, send: { d in
            guard let canvas = cameraController.canvas else { return }
            try client.sendPicture(d, on: canvas, to: thread.id, view: "model", file: path)
        }, sent: { drafts[markKey] = nil; mode = .move }))
        .onChange(of: markKey + "|" + mode.id, initial: true) {
            if mode.tool != nil, !markKey.isEmpty, drafts[markKey] == nil { drafts[markKey] = DesignDraft(key: markKey) }
            watch.boxing = mode == .select && boxes
        }
        .onAppear { cameraController.onUserCamera = { [watch] in watch.touched() } }
        .task(id: DesignWatch.Key(live.here, at: nil)) { await watch.resolve(live.here, frame: nil, client: client) }
        .task(id: path + "|\(client.conn == .online)") { error = ""; do { try await client.watch(thread.id, kind: "3d", path: path) } catch { self.error = error.localizedDescription } }
    }
}

private enum CADHudPopover: Equatable { case shading, bodies }

/// Pure label/accessibility helpers for the CAD HUD (matched 1:1 with Android).
/// The desktop's words for the same controls.
private enum CADHudCopy {
    static var fit: String { Tr.k("viewer.fit") }
    static var bodiesShort: String { Tr.k("viewer.c.bodies") }
    static var showAll: String { Tr.k("ring.show.all") }
    static var hideHudLabel: String { Tr.k("viewer.c.hud.hide.desc") }
    static var showHudLabel: String { Tr.k("viewer.c.hud.show.desc") }
    static func projection(_ ortho: Bool) -> String { Tr.k(ortho ? "viewer.c.proj.ortho" : "viewer.c.proj.persp") }
    static func projectionLabel(_ ortho: Bool) -> String { Tr.viewer_c_proj_hint(mode: projection(ortho)) }
    static func shading(_ mode: CADShadingMode) -> String {
        switch mode {
        case .shaded: Tr.k("viewer.c.shade.shaded")
        case .edges: Tr.k("viewer.c.shade.edges")
        case .xray: Tr.k("viewer.c.shade.xray")
        case .wire: Tr.k("viewer.c.shade.wire")
        }
    }
    static func view(_ preset: CameraPreset) -> String {
        switch preset {
        case .iso: Tr.k("viewer.c.view.iso")
        case .top: Tr.k("viewer.c.view.top")
        case .bottom: Tr.k("viewer.c.view.bottom")
        case .front: Tr.k("viewer.c.view.front")
        case .back: Tr.k("viewer.c.view.back")
        case .right: Tr.k("viewer.c.view.right")
        case .left: Tr.k("viewer.c.view.left")
        }
    }
    static func viewShort(_ preset: CameraPreset) -> String { preset == .bottom ? Tr.k("viewer.c.view.btm") : view(preset) }
    static func presetHint(_ preset: CameraPreset, active: Bool) -> String {
        if active, let opp = preset.opposite { return Tr.viewer_c_view_flip_hint(current: view(preset), next: view(opp)) }
        return Tr.viewer_c_view_select_hint(view: view(preset))
    }
    static func bodiesButtonLabel(visible: Int, total: Int) -> String {
        Tr.viewer_c_bodies_count(n: visible == total ? "\(total)" : "\(visible)/\(total)")
    }
}

/// Live mini XYZ orientation triad drawn from the camera's orthonormal basis.
private struct CADTriadView: View {
    let triad: OrbitTriad
    let activePreset: CameraPreset?
    @Environment(\.colorScheme) private var scheme

    private struct AxisDraw {
        let name: String
        let dx: CGFloat
        let dy: CGFloat
        let depth: Float
        let color: Color
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ZStack {
                Circle()
                    .fill(BackplaneDesign.panel.opacity(0.88))
                    .overlay(Circle().stroke(BackplaneDesign.line, lineWidth: 1))
                Canvas { ctx, size in
                    let c = CGPoint(x: size.width / 2, y: size.height / 2)
                    let r: CGFloat = 14
                    let px = triad.project(SIMD3(1, 0, 0))
                    let py = triad.project(SIMD3(0, 1, 0))
                    let pz = triad.project(SIMD3(0, 0, 1))
                    let axes: [AxisDraw] = [
                        AxisDraw(name: "X", dx: CGFloat(px.x), dy: CGFloat(px.y), depth: px.depth, color: Color(red: 0.90, green: 0.28, blue: 0.26)),
                        AxisDraw(name: "Y", dx: CGFloat(py.x), dy: CGFloat(py.y), depth: py.depth, color: Color(red: 0.20, green: 0.72, blue: 0.36)),
                        AxisDraw(name: "Z", dx: CGFloat(pz.x), dy: CGFloat(pz.y), depth: pz.depth, color: Color(red: 0.22, green: 0.54, blue: 0.96)),
                    ].sorted { $0.depth < $1.depth }
                    for a in axes {
                        let end = CGPoint(x: c.x + a.dx * r, y: c.y + a.dy * r)
                        var path = Path()
                        path.move(to: c)
                        path.addLine(to: end)
                        ctx.stroke(path, with: .color(a.color.opacity(a.depth < -0.2 ? 0.55 : 1.0)), style: StrokeStyle(lineWidth: 2, lineCap: .round))
                        let tip = CGPoint(x: c.x + a.dx * (r + 5), y: c.y + a.dy * (r + 5))
                        ctx.draw(
                            Text(a.name).font(.system(size: 8, weight: .bold, design: .monospaced)).foregroundColor(a.color),
                            at: tip,
                            anchor: .center
                        )
                    }
                    let dot = CGRect(x: c.x - 1.5, y: c.y - 1.5, width: 3, height: 3)
                    ctx.fill(Path(ellipseIn: dot), with: .color(scheme == .dark ? .white.opacity(0.8) : .black.opacity(0.6)))
                }
            }
            .frame(width: 44, height: 44)
            .accessibilityHidden(true)

            if let preset = activePreset {
                Text(CADHudCopy.view(preset))
                    .dmono(10, bold: true)
                    .lineLimit(1)
                    .fixedSize(horizontal: true, vertical: true)
                    .foregroundStyle(BackplaneDesign.text)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(BackplaneDesign.panel.opacity(0.88), in: RoundedRectangle(cornerRadius: DRadius.pill))
                    .overlay(RoundedRectangle(cornerRadius: DRadius.pill).stroke(BackplaneDesign.line, lineWidth: 1))
                    .accessibilityIdentifier("cad.hud.activeView")
            }
        }
        .allowsHitTesting(false)
    }
}

/// Thumb-reachable, safe-area-compliant, collapsible CAD HUD overlay for SolidCraft & 3D views.
private struct CADViewerHUD: View {
    let controller: PlotCameraController
    let bodies: [MeshBody]
    let suppressBottomBar: Bool
    let resetKey: String

    @Environment(\.verticalSizeClass) private var vSizeClass
    @State private var activePreset: CameraPreset? = .iso
    @State private var topChoice: CameraPreset = .top
    @State private var frontChoice: CameraPreset = .front
    @State private var rightChoice: CameraPreset = .right
    @State private var ortho = false
    @State private var shading: CADShadingMode = .shaded
    @State private var hiddenBodies: Set<Int> = []
    @State private var triad = OrbitTriad()
    @State private var hudCollapsed = false
    @State private var openPopover: CADHudPopover? = nil

    private var isLandscape: Bool { vSizeClass == .compact }

    var body: some View {
        ZStack {
            if hudCollapsed {
                VStack {
                    HStack {
                        Spacer()
                        Button {
                            hudCollapsed = false
                        } label: {
                            Image(systemName: "slider.horizontal.3")
                                .font(.system(size: 16, weight: .semibold))
                                .foregroundStyle(BackplaneDesign.text)
                                .frame(width: 44, height: 44)
                                .background(BackplaneDesign.panel.opacity(0.92), in: RoundedRectangle(cornerRadius: DRadius.control))
                                .overlay(RoundedRectangle(cornerRadius: DRadius.control).stroke(BackplaneDesign.line, lineWidth: 1))
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("cad.hud.collapse")
                        .accessibilityLabel(streamed(CADHudCopy.showHudLabel))
                    }
                    Spacer()
                }
                .padding(.top, 10)
                .padding(.horizontal, 12)
            } else {
                VStack(spacing: 8) {
                    // Top row: live orientation triad (leading) + utility controls (trailing)
                    HStack(alignment: .top, spacing: 8) {
                        CADTriadView(triad: triad, activePreset: activePreset)
                        Spacer(minLength: 4)
                        VStack(alignment: .trailing, spacing: 6) {
                            ScrollView(.horizontal, showsIndicators: false) {
                                utilityBar
                            }
                            .fixedSize(horizontal: false, vertical: true)
                            if openPopover == .shading { shadingPopover }
                            if openPopover == .bodies && bodies.count > 1 { bodiesPopover }
                        }
                    }
                    Spacer(minLength: 0)
                    // Bottom row: thumb-reachable view presets + Fit
                    if !suppressBottomBar {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack {
                                if isLandscape { Spacer(minLength: 0) }
                                presetBar
                            }
                            .frame(maxWidth: .infinity, alignment: isLandscape ? .trailing : .center)
                        }
                        .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.top, 10)
                .padding(.bottom, isLandscape ? 8 : 12)
                .padding(.horizontal, 12)
            }
        }
        .dChromeCap()
        .onAppear {
            wireController()
        }
        .onChange(of: resetKey) { _, _ in
            hiddenBodies = []
            openPopover = nil
            activePreset = .iso
            topChoice = .top
            frontChoice = .front
            rightChoice = .right
            controller.setHiddenBodies([])
            wireController()
        }
    }

    private func wireController() {
        controller.onTriadChanged = { next in
            triad = next
        }
        controller.onUserOrbit = {
            if activePreset != nil { activePreset = nil }
        }
        controller.onFitReset = {
            activePreset = .iso
            topChoice = .top
            frontChoice = .front
            rightChoice = .right
        }
        triad = controller.currentTriad()
    }

    private var utilityBar: some View {
        HStack(spacing: 2) {
            Button {
                openPopover = nil
                ortho.toggle()
                controller.setOrtho(ortho)
                Haptics.impact()
            } label: {
                Text(CADHudCopy.projection(ortho))
                    .dmono(12, bold: ortho)
                    .lineLimit(1)
                    .fixedSize(horizontal: true, vertical: true)
                    .foregroundStyle(ortho ? BackplaneDesign.accent : BackplaneDesign.text)
                    .padding(.horizontal, 9)
                    .frame(minWidth: 44, minHeight: 44)
                    .background(ortho ? BackplaneDesign.accent.opacity(0.14) : Color.clear, in: RoundedRectangle(cornerRadius: DRadius.pill))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("cad.hud.projection")
            .accessibilityLabel(streamed(CADHudCopy.projectionLabel(ortho)))

            Divider().frame(height: 20).overlay(BackplaneDesign.line)

            Button {
                openPopover = openPopover == .shading ? nil : .shading
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: shadingIcon(shading))
                        .font(.system(size: 13, weight: .medium))
                    Text(CADHudCopy.shading(shading))
                        .dmono(12, bold: shading != .shaded)
                        .lineLimit(1)
                        .fixedSize(horizontal: true, vertical: true)
                }
                .foregroundStyle((openPopover == .shading || shading != .shaded) ? BackplaneDesign.accent : BackplaneDesign.text)
                .padding(.horizontal, 9)
                .frame(minWidth: 44, minHeight: 44)
                .background(openPopover == .shading ? BackplaneDesign.accent.opacity(0.14) : Color.clear, in: RoundedRectangle(cornerRadius: DRadius.pill))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("cad.hud.shading")
            .accessibilityLabel(streamed(CADHudCopy.shading(shading)))

            if bodies.count > 1 {
                Divider().frame(height: 20).overlay(BackplaneDesign.line)
                let visibleCount = bodies.count - hiddenBodies.count
                let badge = hiddenBodies.isEmpty ? "\(bodies.count)" : "\(visibleCount)/\(bodies.count)"
                Button {
                    openPopover = openPopover == .bodies ? nil : .bodies
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "square.stack.3d.up")
                            .font(.system(size: 13, weight: .medium))
                        Text(badge)
                            .dmono(12, bold: !hiddenBodies.isEmpty)
                            .lineLimit(1)
                            .fixedSize(horizontal: true, vertical: true)
                    }
                    .foregroundStyle((openPopover == .bodies || !hiddenBodies.isEmpty) ? BackplaneDesign.accent : BackplaneDesign.text)
                    .padding(.horizontal, 9)
                    .frame(minWidth: 44, minHeight: 44)
                    .background(openPopover == .bodies ? BackplaneDesign.accent.opacity(0.14) : Color.clear, in: RoundedRectangle(cornerRadius: DRadius.pill))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("cad.hud.bodies")
                .accessibilityLabel(streamed(CADHudCopy.bodiesButtonLabel(visible: visibleCount, total: bodies.count)))
            }

            Divider().frame(height: 20).overlay(BackplaneDesign.line)

            Button {
                openPopover = nil
                hudCollapsed = true
            } label: {
                Image(systemName: "eye.slash")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(BackplaneDesign.dim)
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("cad.hud.collapse")
            .accessibilityLabel(streamed(CADHudCopy.hideHudLabel))
        }
        .padding(.horizontal, 4)
        .fixedSize(horizontal: true, vertical: true)
        .modifier(ViewerFloat())
    }

    private var shadingPopover: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(CADShadingMode.allCases, id: \.rawValue) { mode in
                let selected = shading == mode
                Button {
                    shading = mode
                    controller.setShading(mode)
                    openPopover = nil
                    Haptics.impact()
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: shadingIcon(mode))
                            .font(.system(size: 13, weight: .medium))
                            .frame(width: 18)
                        Text(CADHudCopy.shading(mode))
                            .dui(14, weight: selected ? .semibold : .regular)
                        Spacer(minLength: 12)
                        if selected {
                            Image(systemName: "checkmark")
                                .font(.system(size: 12, weight: .bold))
                        }
                    }
                    .foregroundStyle(selected ? BackplaneDesign.accent : BackplaneDesign.text)
                    .padding(.horizontal, 12)
                    .frame(minWidth: 136, minHeight: 44)
                    .background(selected ? BackplaneDesign.accent.opacity(0.12) : Color.clear, in: RoundedRectangle(cornerRadius: DRadius.pill))
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("cad.hud.shading.\(mode.label.lowercased())")
            }
        }
        .padding(4)
        .modifier(ViewerFloat(list: true))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("cad.hud.shading.menu")
    }

    private var bodiesPopover: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(CADHudCopy.bodiesShort)
                    .dmono(12, bold: true)
                    .foregroundStyle(BackplaneDesign.dim)
                Spacer(minLength: 8)
                if !hiddenBodies.isEmpty {
                    Button {
                        hiddenBodies = []
                        controller.setHiddenBodies([])
                        Haptics.impact()
                    } label: {
                        Text(CADHudCopy.showAll)
                            .dui(12, weight: .semibold)
                            .lineLimit(1)
                            .fixedSize(horizontal: true, vertical: true)
                            .foregroundStyle(BackplaneDesign.accent)
                            .padding(.horizontal, 10)
                            .frame(minWidth: 44, minHeight: 44)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("cad.hud.bodies.showall")
                }
            }
            .padding(.horizontal, 10)
            .padding(.top, 6)

            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(bodies) { body in
                        let visible = !hiddenBodies.contains(body.id)
                        Button {
                            if visible { hiddenBodies.insert(body.id) } else { hiddenBodies.remove(body.id) }
                            controller.setHiddenBodies(hiddenBodies)
                            Haptics.impact()
                        } label: {
                            HStack(spacing: 10) {
                                RoundedRectangle(cornerRadius: 3)
                                    .fill(Color(rgb: body.color))
                                    .frame(width: 14, height: 14)
                                    .overlay(RoundedRectangle(cornerRadius: 3).stroke(BackplaneDesign.line, lineWidth: 1))
                                    .opacity(visible ? 1.0 : 0.35)
                                Text(body.name)
                                    .dui(14, weight: visible ? .medium : .regular)
                                    .foregroundStyle(visible ? BackplaneDesign.text : BackplaneDesign.dim)
                                    .strikethrough(!visible)
                                Spacer(minLength: 12)
                                Image(systemName: visible ? "eye" : "eye.slash")
                                    .font(.system(size: 13, weight: .medium))
                                    .foregroundStyle(visible ? BackplaneDesign.accent : BackplaneDesign.faint)
                            }
                            .padding(.horizontal, 10)
                            .frame(minWidth: 170, minHeight: 44)
                            .background(visible ? Color.clear : BackplaneDesign.view.opacity(0.4), in: RoundedRectangle(cornerRadius: DRadius.pill))
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("cad.hud.body.\(body.id)")
                        .accessibilityLabel(streamed(body.name))
                        .accessibilityAddTraits(visible ? .isSelected : [])
                    }
                }
                .padding(.horizontal, 4)
                .padding(.bottom, 4)
            }
            .frame(maxHeight: isLandscape ? 160 : 240)
        }
        .fixedSize(horizontal: true, vertical: false)
        .modifier(ViewerFloat(list: true))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("cad.hud.bodies.menu")
    }

    private var presetBar: some View {
        HStack(spacing: 2) {
            presetButton(preset: .iso, id: "cad.hud.preset.iso", flippable: false) {
                selectPreset(.iso)
            }
            presetButton(preset: topChoice, id: "cad.hud.preset.top", flippable: true) {
                if activePreset == topChoice, let opp = topChoice.opposite { topChoice = opp }
                selectPreset(topChoice)
            }
            presetButton(preset: frontChoice, id: "cad.hud.preset.front", flippable: true) {
                if activePreset == frontChoice, let opp = frontChoice.opposite { frontChoice = opp }
                selectPreset(frontChoice)
            }
            presetButton(preset: rightChoice, id: "cad.hud.preset.right", flippable: true) {
                if activePreset == rightChoice, let opp = rightChoice.opposite { rightChoice = opp }
                selectPreset(rightChoice)
            }
            Divider().frame(height: 20).overlay(BackplaneDesign.line).padding(.horizontal, 2)
            Button {
                openPopover = nil
                activePreset = .iso
                topChoice = .top; frontChoice = .front; rightChoice = .right
                controller.fit(animated: true)
                Haptics.impact()
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.system(size: 12, weight: .semibold))
                    Text(CADHudCopy.fit)
                        .dmono(12, bold: true)
                }
                .foregroundStyle(BackplaneDesign.text)
                .padding(.horizontal, 10)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("cad.hud.fit")
            .accessibilityLabel(streamed(CADHudCopy.fit))
        }
        .padding(.horizontal, 4)
        .fixedSize(horizontal: true, vertical: true)
        .modifier(ViewerFloat())
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("cad.hud.presets")
    }

    private func presetButton(preset: CameraPreset, id: String, flippable: Bool, action: @escaping () -> Void) -> some View {
        let active = activePreset == preset
        return Button(action: action) {
            HStack(spacing: 3) {
                Text(CADHudCopy.viewShort(preset))
                    .dmono(12, bold: active)
                    .lineLimit(1)
                    .fixedSize(horizontal: true, vertical: true)
                if active && flippable {
                    Image(systemName: "arrow.triangle.2.circlepath")
                        .font(.system(size: 9, weight: .bold))
                }
            }
            .foregroundStyle(active ? BackplaneDesign.accent : BackplaneDesign.text)
            .padding(.horizontal, 9)
            .frame(minWidth: 44, minHeight: 44)
            .background(active ? BackplaneDesign.accent.opacity(0.14) : Color.clear, in: RoundedRectangle(cornerRadius: DRadius.pill))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(id)
        .accessibilityLabel(streamed(CADHudCopy.view(preset)))
        .accessibilityHint(CADHudCopy.presetHint(preset, active: active))
        .accessibilityAddTraits(active ? [.isSelected] : [])
    }

    private func selectPreset(_ preset: CameraPreset) {
        openPopover = nil
        activePreset = preset
        controller.applyPreset(preset, animated: true)
        Haptics.impact()
    }

    private func shadingIcon(_ mode: CADShadingMode) -> String {
        switch mode {
        case .shaded: return "cube.fill"
        case .edges: return "cube"
        case .xray: return "cube.transparent"
        case .wire: return "square.grid.3x3"
        }
    }
}

private struct DataSolidCraftWebSheet: View {
    let client: DataClient
    let thread: DThread
    let path: String
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var scheme
    @State private var status: DSolidCraftWebStatus?
    @State private var statusError = ""
    @State private var ready = false
    @State private var loadFailed = false
    @State private var saving = false
    @State private var saveNonce = 0
    @State private var reloadNonce = 0
    @State private var installPoll = 0
    @State private var note = ""
    @State private var isError = false
    @State private var stageLabel = ""
    @State private var diagLog: [String] = []
    @State private var copied = false
    @State private var boxing = false
    @State private var reportNonce = 0
    /// What a box or Attach selection could not do
    @State private var boxNote = ""

    // The hub bridge stages the sibling STEP parts an XML assembly needs.
    private var bundledDir: URL? { ext(path) == "stpx" ? nil : SolidCraftLocalServer.bundleDirectory() }

    private func stageText(stage: String, detail: String, done: Int64, total: Int64, fname: String) -> String {
        let name = detail.isEmpty ? fname : detail
        switch stage {
        case "fetch": return Tr.solidcraft_web_stage_fetch(name: name)
        case "engine": return Tr.k("solidcraft.web.stage.engine")
        case "wasm":
            if let pct = SolidCraftBundleSupport.progressPercent(done: done, total: total) {
                return Tr.solidcraft_web_stage_wasm(pct: String(pct))
            }
            return Tr.k("solidcraft.web.stage.engine")
        case "init": return Tr.k("solidcraft.web.stage.init")
        case "open": return Tr.solidcraft_web_stage_open(name: name)
        default: return Tr.k("solidcraft.web.loading")
        }
    }

    private func appendDiag(_ line: String) {
        guard !line.isEmpty else { return }
        if diagLog.count >= 20 { diagLog.removeFirst(diagLog.count - 19) }
        diagLog.append(line)
    }

    var body: some View {
        let fname = path.split(separator: "/").last.map(String.init) ?? path
        let hasBundled = bundledDir != nil
        let showSave = (hasBundled || status?.installed == true) && !importOnlyStepExt.contains(ext(fname))
        let loadingText = stageLabel.isEmpty ? Tr.k("solidcraft.web.loading") : stageLabel
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Button(Tr.k("common.close")) { dismiss() }
                    .font(.system(.subheadline, design: .monospaced).bold())
                    .accessibilityIdentifier("data.solidcraft.close")
                Text(fname)
                    .font(.system(.subheadline, design: .monospaced))
                    .lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
                if ready, client.boxSelects(thread) {
                    Button { boxNote = ""; reportNonce += 1 } label: {
                        Image(systemName: "text.badge.plus").font(.system(size: 16, weight: .medium)).foregroundStyle(BackplaneDesign.text).frame(width: 44, height: 44).contentShape(Rectangle())
                    }.buttonStyle(.plain).accessibilityLabel(Tr.k("viewer.box.attach")).accessibilityIdentifier("data.solidcraft.attach")
                    Button { boxNote = ""; boxing.toggle(); Haptics.impact(.light) } label: {
                        Image(systemName: "rectangle.dashed").font(.system(size: 16, weight: .medium)).foregroundStyle(boxing ? BackplaneDesign.onAccent : BackplaneDesign.text)
                            .frame(width: 36, height: 36).background(boxing ? BackplaneDesign.accent : Color.clear, in: RoundedRectangle(cornerRadius: DRadius.control))
                            .frame(width: 44, height: 44).contentShape(Rectangle())
                    }.buttonStyle(.plain).accessibilityLabel(Tr.k("viewer.box")).accessibilityAddTraits(boxing ? .isSelected : []).accessibilityIdentifier("data.solidcraft.box")
                }
                if showSave {
                    Button {
                        guard ready, !saving, status?.copy != true else { return }
                        saving = true; note = ""; isError = false; saveNonce += 1
                    } label: {
                        Text(saving ? Tr.k("solidcraft.web.saving") : Tr.k("solidcraft.web.save"))
                            .font(.system(.footnote, design: .monospaced).bold())
                            .padding(.horizontal, 12).padding(.vertical, 6)
                            .foregroundStyle(BackplaneDesign.onAccent)
                            .background((!ready || saving || status?.copy == true) ? BackplaneDesign.dim : BackplaneDesign.accent)
                    }
                    .disabled(!ready || saving || status?.copy == true)
                    .accessibilityIdentifier("data.solidcraft.save")
                }
            }
            .padding(.horizontal, 12).padding(.vertical, 8)
            .background(BackplaneDesign.panel)
            DLine()
            if !note.isEmpty {
                HStack(spacing: 8) {
                    Text(note)
                        .font(.system(.caption, design: .monospaced))
                        .foregroundStyle(isError ? BackplaneDesign.bad : BackplaneDesign.accent)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if isError && (loadFailed || !statusError.isEmpty) {
                        Button(streamed(copied ? Tr.k("solidcraft.web.copied") : Tr.k("common.copy"))) {
                            let payload = [note, stageLabel.isEmpty ? "" : "stage: \(stageLabel)", diagLog.joined(separator: "\n")]
                                .filter { !$0.isEmpty }
                                .joined(separator: "\n")
                            UIPasteboard.general.string = payload
                            copied = true
                            Task {
                                try? await Task.sleep(for: .seconds(2))
                                copied = false
                            }
                        }
                        .font(.system(.caption, design: .monospaced).bold())
                        .foregroundStyle(BackplaneDesign.dim)
                        .accessibilityIdentifier("data.solidcraft.copy")
                        Button(Tr.k("tools.retry")) {
                            note = ""; isError = false; loadFailed = false; ready = false; stageLabel = ""
                            reloadNonce += 1
                        }
                        .font(.system(.caption, design: .monospaced).bold())
                        .foregroundStyle(BackplaneDesign.accent)
                        .accessibilityIdentifier("data.solidcraft.retry")
                    }
                }
                .padding(.horizontal, 12).padding(.vertical, 6)
                .background(BackplaneDesign.panel)
                DLine()
            }
            if let dir = bundledDir {
                if let hub = client.solidCraftHubBase() {
                    webStageView(
                        source: .bundled(
                            bundleDir: dir,
                            hubBase: hub.baseURL,
                            token: hub.token,
                            thread: thread.id,
                            path: path,
                            light: scheme == .light,
                            readOnly: status?.copy == true || importOnlyStepExt.contains(ext(fname))
                        ),
                        fname: fname,
                        loadingText: loadingText
                    )
                } else {
                    Text(Tr.t("This file could not be read.")).foregroundStyle(BackplaneDesign.bad).padding(24)
                    Spacer()
                }
            } else if let st = status {
                if st.installed, let launch = client.solidCraftWebLaunch(thread: thread.id, path: path, light: scheme == .light) {
                    webStageView(
                        source: .remote(url: launch.url, token: launch.token),
                        fname: fname,
                        loadingText: loadingText
                    )
                } else if st.installed {
                    Text(Tr.t("This file could not be read.")).foregroundStyle(BackplaneDesign.bad).padding(24)
                    Spacer()
                } else {
                    VStack(alignment: .leading, spacing: 12) {
                        Text(Tr.k("solidcraft.web.not.installed")).font(.system(.subheadline, design: .monospaced))
                        let mb = String(max(1, Int((st.size > 0 ? st.size : 110_833_494) >> 20)))
                        Text(Tr.solidcraft_web_install_prompt(n: mb)).font(.system(.footnote, design: .monospaced)).foregroundStyle(.secondary)
                        if st.installing {
                            let doneMb = st.install.map { String(Int($0.done >> 20)) } ?? "0"
                            let step = st.install.map { $0.done > 0 ? "\(doneMb)/\(mb) MB" : $0.note } ?? ""
                            Text(Tr.solidcraft_web_installing(step: step)).font(.system(.footnote, design: .monospaced)).foregroundStyle(BackplaneDesign.accent)
                            ProgressView()
                        } else if st.copy {
                            Text(Tr.k("solidcraft.web.readonly")).font(.system(.footnote, design: .monospaced)).foregroundStyle(.secondary)
                        } else {
                            Button {
                                Task {
                                    isError = false; note = ""
                                    do {
                                        status = try await client.solidCraftWebInstall()
                                        installPoll += 1
                                    }
                                    catch { isError = true; note = error.localizedDescription }
                                }
                            } label: {
                                Text(Tr.k("solidcraft.web.install.btn"))
                                    .font(.system(.footnote, design: .monospaced).bold())
                                    .padding(.horizontal, 14).padding(.vertical, 10)
                                    .foregroundStyle(BackplaneDesign.onAccent)
                                    .background(BackplaneDesign.accent)
                            }
                            .accessibilityIdentifier("data.solidcraft.install")
                        }
                        Spacer()
                    }
                    .padding(20)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            } else if !statusError.isEmpty {
                VStack(alignment: .leading, spacing: 12) {
                    Text(statusError).font(.system(.footnote, design: .monospaced)).foregroundStyle(BackplaneDesign.bad)
                    Button(Tr.k("tools.retry")) {
                        statusError = ""
                        reloadNonce += 1
                    }
                    .font(.system(.footnote, design: .monospaced).bold())
                    .padding(.horizontal, 14).padding(.vertical, 10)
                    .foregroundStyle(BackplaneDesign.onAccent)
                    .background(BackplaneDesign.accent)
                    .accessibilityIdentifier("data.solidcraft.retry")
                    Spacer()
                }
                .padding(20)
                .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                DLoading(text: loadingText)
            }
        }
        .background(BackplaneDesign.background)
        .task(id: reloadNonce) {
            statusError = ""
            do {
                status = try await client.solidCraftWebStatus()
            } catch {
                if bundledDir == nil {
                    statusError = error.localizedDescription
                }
            }
        }
        .task(id: "\(status?.installing == true)|\(installPoll)") {
            guard bundledDir == nil, status?.installing == true else { return }
            while !Task.isCancelled, status?.installing == true {
                try? await Task.sleep(for: .seconds(1))
                guard !Task.isCancelled else { break }
                if let next = try? await client.solidCraftWebStatus() {
                    status = next
                    if !next.installing, next.install?.state == "failed", let err = next.install?.note, !err.isEmpty {
                        isError = true
                        note = err
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func webStageView(source: SolidCraftWebSource, fname: String, loadingText: String) -> some View {
        ZStack {
            SolidCraftWKWebView(
                source: source,
                saveNonce: saveNonce,
                reloadNonce: reloadNonce,
                boxing: boxing && ready,
                reportNonce: reportNonce,
                onSelection: { message, picture in selected(message, picture) },
                onStage: { stage, detail, done, total in
                    stageLabel = stageText(stage: stage, detail: detail, done: done, total: total, fname: fname)
                },
                onDiag: { line in
                    appendDiag(line)
                },
                onReady: { ready = true; loadFailed = false; isError = false },
                onSaved: {
                    saving = false
                    isError = false
                    note = Tr.solidcraft_web_saved(name: fname)
                },
                onError: { msg in
                    saving = false
                    isError = true
                    loadFailed = true
                    note = msg
                }
            )
            if !ready && !loadFailed {
                DLoading(text: loadingText)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .overlay(alignment: .topLeading) {
            if !boxNote.isEmpty {
                Text(verbatim: boxNote).dui(12).foregroundStyle(BackplaneDesign.warn).padding(.horizontal, 10).padding(.vertical, 7)
                    .background(BackplaneDesign.panel.opacity(0.94), in: RoundedRectangle(cornerRadius: DRadius.control)).padding(8).allowsHitTesting(false).accessibilityIdentifier("viewer.box.note")
            }
        }
        .overlay(alignment: .bottom) { SelectionPrompt(client: client, thread: thread.id, always: true) }
    }
    /// What SolidCraft says is selected goes to the thread's composer, by SolidCraft's own names.
    private func selected(_ message: [String: Any], _ picture: Data?) {
        if let error = message["error"] as? String, !error.isEmpty { boxNote = error; return }
        guard let s = DesignSelection.solidcraft(file: path, message: message) else { boxNote = Tr.k("viewer.box.none"); return }
        boxNote = client.attachSelection(s, picture: picture, to: thread.id) ? "" : Tr.k("viewer.box.nopicture")
        Haptics.success()
    }
}

private enum SolidCraftWebSource {
    case bundled(bundleDir: URL, hubBase: URL, token: String, thread: String, path: String, light: Bool, readOnly: Bool)
    case remote(url: URL, token: String)
}

/// The web view in a view of ours: WebKit holds back every recognizer on or inside a web view until the page has had the touch, and SolidCraft's canvas
/// takes them all. The marquee's is on this one, outside of it.
private final class SolidCraftWebHolder: UIView {
    let web: WKWebView
    init(_ web: WKWebView) {
        self.web = web
        super.init(frame: .zero)
        web.frame = bounds
        web.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        addSubview(web)
    }
    required init?(coder: NSCoder) { fatalError() }
}

private struct SolidCraftWKWebView: UIViewRepresentable {
    let source: SolidCraftWebSource
    let saveNonce: Int
    let reloadNonce: Int
    var boxing = false
    var reportNonce = 0
    var onSelection: ([String: Any], Data?) -> Void = { _, _ in }
    let onStage: (String, String, Int64, Int64) -> Void
    let onDiag: (String) -> Void
    let onReady: () -> Void
    let onSaved: () -> Void
    let onError: (String) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    func makeUIView(context: Context) -> SolidCraftWebHolder {
        let cfg = WKWebViewConfiguration()
        cfg.websiteDataStore = WKWebsiteDataStore(forIdentifier: SolidCraftWebPolicy.dataStoreID)
        cfg.allowsInlineMediaPlayback = true
        let ucc = WKUserContentController()
        let diagScript = """
        (() => {
          const post = (level, msg) => {
            try { window.webkit?.messageHandlers?.backplane?.postMessage({ type: "bp:solidcraft:diag", level, message: String(msg || "") }); } catch {}
          };
          const postErr = (msg) => {
            try { window.webkit?.messageHandlers?.backplane?.postMessage({ type: "bp:solidcraft:error", op: "boot", error: String(msg || "Boot error") }); } catch {}
          };
          window.addEventListener("error", (ev) => {
            if (ev.target && ev.target !== window) {
              const src = ev.target.src || ev.target.href || ev.target.tagName || "resource";
              post("resource", "Failed to load " + src);
              return;
            }
            post("error", ev.message || (ev.error && ev.error.stack) || "window error");
          }, true);
          window.addEventListener("unhandledrejection", (ev) => {
            const r = ev.reason;
            post("rejection", (r && (r.stack || r.message)) || String(r || "unhandled rejection"));
          });
          const origErr = console.error;
          console.error = function(...args) {
            post("console.error", args.map((a) => (a && (a.stack || a.message)) || String(a)).join(" "));
            return origErr.apply(console, args);
          };
          const origWarn = console.warn;
          console.warn = function(...args) {
            post("console.warn", args.map((a) => (a && (a.stack || a.message)) || String(a)).join(" "));
            return origWarn.apply(console, args);
          };
          const armWatchdog = () => {
            setTimeout(() => {
              if (!window.__bpSolidCraftBootStarted) {
                fetch("./bp-boot.js", { method: "HEAD", credentials: "same-origin" })
                  .then((r) => postErr("SolidCraft boot script did not start (HTTP " + r.status + ")"))
                  .catch((e) => postErr("SolidCraft boot script failed: " + (e && e.message ? e.message : String(e))));
              }
            }, 10000);
          };
          if (document.readyState === "loading") {
            window.addEventListener("DOMContentLoaded", armWatchdog, { once: true });
          } else {
            armWatchdog();
          }
        })();
        """
        ucc.addUserScript(WKUserScript(source: diagScript, injectionTime: .atDocumentStart, forMainFrameOnly: false))
        ucc.addUserScript(WKUserScript(source: SolidCraftWebPolicy.selectionScript, injectionTime: .atDocumentEnd, forMainFrameOnly: true))
        ucc.add(context.coordinator, name: "backplane")
        cfg.userContentController = ucc
        let view = WKWebView(frame: .zero, configuration: cfg)
        view.isOpaque = false
        view.backgroundColor = .clear
        view.navigationDelegate = context.coordinator
        view.scrollView.isScrollEnabled = false
        view.scrollView.bounces = false
        let holder = SolidCraftWebHolder(view)
        context.coordinator.marquee(on: holder)
        context.coordinator.load(view: view, source: source)
        return holder
    }

    func updateUIView(_ holder: SolidCraftWebHolder, context: Context) {
        let view = holder.web
        context.coordinator.parent = self
        context.coordinator.drag?.pan.isEnabled = boxing
        if context.coordinator.lastReportNonce != reportNonce {
            context.coordinator.lastReportNonce = reportNonce
            context.coordinator.boxed = nil
            view.evaluateJavaScript("void (window.__bpSelect && window.__bpSelect.report('tap'))", completionHandler: nil)
        }
        if context.coordinator.lastSaveNonce != saveNonce {
            context.coordinator.lastSaveNonce = saveNonce
            if saveNonce > 0 {
                view.evaluateJavaScript("window.__bpSolidCraft && window.__bpSolidCraft.save()", completionHandler: nil)
            }
        }
        if context.coordinator.lastReloadNonce != reloadNonce {
            context.coordinator.lastReloadNonce = reloadNonce
            if reloadNonce > 0 {
                context.coordinator.load(view: view, source: source)
            }
        }
    }

    static func dismantleUIView(_ holder: SolidCraftWebHolder, coordinator: Coordinator) {
        let view = holder.web
        coordinator.localServer?.stop()
        coordinator.localServer = nil
        let store = view.configuration.websiteDataStore.httpCookieStore
        if let cookie = coordinator.authCookie {
            store.delete(cookie)
        }
        view.configuration.userContentController.removeScriptMessageHandler(forName: "backplane")
        view.navigationDelegate = nil
        view.stopLoading()
    }

    final class Coordinator: NSObject, WKScriptMessageHandler, WKNavigationDelegate {
        var parent: SolidCraftWKWebView
        var lastSaveNonce = 0
        var lastReloadNonce = 0
        var authCookie: HTTPCookie?
        var allowedBaseURL: URL?
        var localServer: SolidCraftLocalServer?
        private var loadSeq = 0
        var lastReportNonce = 0
        private(set) var drag: MarqueeDrag?
        private let over = PlotOverlay()
        /// The box the page was asked about last
        var boxed: CGRect?

        /// One finger draws a box over the page; the page's own script asks SolidCraft what is in it.
        func marquee(on holder: SolidCraftWebHolder) {
            let view = holder.web
            over.frame = holder.bounds
            over.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            holder.addSubview(over)
            let d = MarqueeDrag(on: holder)
            d.moved = { [weak self] r in self?.over.show(marquee: r, picked: nil, parts: nil, whole: nil) }
            d.done = { [weak self, weak view] r in
                self?.boxed = r
                Haptics.impact(.light)
                view?.evaluateJavaScript("void (window.__bpSelect && window.__bpSelect.box(\(Int(r.minX)), \(Int(r.minY)), \(Int(r.maxX)), \(Int(r.maxY))))", completionHandler: nil)
            }
            drag = d
        }
        private func selection(_ body: [String: Any], _ view: WKWebView?) {
            let box = body["cause"] as? String == "box" ? boxed : nil
            boxed = nil
            guard let view, body["error"] == nil, !((body["items"] as? [Any]) ?? []).isEmpty else {
                over.show(marquee: nil, picked: nil, parts: nil, whole: nil)
                parent.onSelection(body, nil); return
            }
            let size = view.bounds.size, part = box.map { ModelView.crop($0, in: size) } ?? CGRect(origin: .zero, size: size)
            view.takeSnapshot(with: nil) { [weak self] page, _ in
                guard let self else { return }
                var png: Data?
                if let page, part.width > 0, part.height > 0 {
                    let f = UIGraphicsImageRendererFormat(); f.scale = min(view.contentScaleFactor, 2); f.opaque = true
                    png = UIGraphicsImageRenderer(size: part.size, format: f).image { c in
                        c.cgContext.translateBy(x: -part.minX, y: -part.minY)
                        page.draw(in: CGRect(origin: .zero, size: size))
                        self.over.layer.render(in: c.cgContext)
                    }.pngData()
                }
                self.over.show(marquee: nil, picked: nil, parts: nil, whole: nil)
                self.parent.onSelection(body, png)
            }
        }

        init(parent: SolidCraftWKWebView) {
            self.parent = parent
        }

        func load(view: WKWebView, source: SolidCraftWebSource) {
            loadSeq += 1
            let seq = loadSeq
            localServer?.stop()
            localServer = nil
            switch source {
            case .bundled(let bundleDir, let hubBase, let token, let thread, let path, let light, let readOnly):
                guard let srv = SolidCraftLocalServer(bundleDir: bundleDir, hubBase: hubBase, token: token) else {
                    DispatchQueue.main.async {
                        self.parent.onError(Tr.t("This file could not be read."))
                    }
                    return
                }
                localServer = srv
                Task {
                    do {
                        let url = try await srv.start(thread: thread, path: path, light: light, readOnly: readOnly)
                        await MainActor.run {
                            guard seq == self.loadSeq else { srv.stop(); return }
                            self.allowedBaseURL = url
                            view.load(URLRequest(url: url))
                        }
                    } catch {
                        await MainActor.run {
                            guard seq == self.loadSeq else { return }
                            self.parent.onError(error.localizedDescription)
                        }
                    }
                }
            case .remote(let url, let token):
                allowedBaseURL = url
                let store = view.configuration.websiteDataStore.httpCookieStore
                let req = SolidCraftWebPolicy.initialRequest(url: url, token: token)
                if let cookie = HTTPCookie(properties: SolidCraftWebPolicy.cookieProperties(url: url, token: token)) {
                    self.authCookie = cookie
                    store.setCookie(cookie) {
                        DispatchQueue.main.async {
                            guard seq == self.loadSeq else { return }
                            view.load(req)
                        }
                    }
                } else {
                    view.load(req)
                }
            }
        }

        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
            guard let body = message.body as? [String: Any], let type = body["type"] as? String else { return }
            if type == "bp:solidcraft:diag" {
                let level = body["level"] as? String ?? "log"
                let msg = body["message"] as? String ?? ""
                NSLog("[SolidCraftWeb %@] %@", level, msg)
                DispatchQueue.main.async {
                    self.parent.onDiag("[\(level)] \(msg)")
                }
                return
            }
            if type == "bp:solidcraft:stage" {
                let stage = body["stage"] as? String ?? ""
                let detail = body["detail"] as? String ?? ""
                let done = (body["done"] as? NSNumber)?.int64Value ?? 0
                let total = (body["total"] as? NSNumber)?.int64Value ?? 0
                DispatchQueue.main.async {
                    self.parent.onStage(stage, detail, done, total)
                }
                return
            }
            DispatchQueue.main.async {
                switch type {
                case "bp:solidcraft:ready": self.parent.onReady()
                case "bp:solidcraft:saved": self.parent.onSaved()
                case "bp:solidcraft:selection": self.selection(body, message.webView)
                case "bp:solidcraft:error":
                    let msg = body["error"] as? String ?? Tr.t("This file could not be read.")
                    self.parent.onError(msg)
                default: break
                }
            }
        }

        func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
            guard let u = navigationAction.request.url else { decisionHandler(.cancel); return }
            let scheme = u.scheme?.lowercased()
            if scheme == "about" {
                decisionHandler(.allow); return
            }
            let isMainFrame = navigationAction.targetFrame?.isMainFrame ?? true
            if !isMainFrame && (scheme == "blob" || scheme == "data") {
                decisionHandler(.allow); return
            }
            if let base = allowedBaseURL, SolidCraftWebPolicy.isSameOrigin(u, base) {
                decisionHandler(.allow); return
            }
            decisionHandler(.cancel)
        }

        func webView(_ webView: WKWebView, decidePolicyFor navigationResponse: WKNavigationResponse, decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
            if navigationResponse.isForMainFrame,
               let http = navigationResponse.response as? HTTPURLResponse,
               http.statusCode >= 400 {
                let code = http.statusCode
                NSLog("[SolidCraftWeb http] main frame status %d", code)
                DispatchQueue.main.async {
                    self.parent.onError("\(Tr.t("SolidCraft Web")) HTTP \(code)")
                }
                decisionHandler(.cancel)
                return
            }
            decisionHandler(.allow)
        }

        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            let e = error as NSError
            if e.domain == NSURLErrorDomain && e.code == NSURLErrorCancelled { return }
            NSLog("[SolidCraftWeb nav] provisional error (%d): %@", e.code, error.localizedDescription)
            DispatchQueue.main.async {
                self.parent.onError(error.localizedDescription)
            }
        }

        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
            let e = error as NSError
            if e.domain == NSURLErrorDomain && e.code == NSURLErrorCancelled { return }
            NSLog("[SolidCraftWeb nav] error (%d): %@", e.code, error.localizedDescription)
            DispatchQueue.main.async {
                self.parent.onError(error.localizedDescription)
            }
        }

        func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
            NSLog("[SolidCraftWeb process] WebContent process terminated")
            DispatchQueue.main.async {
                self.parent.onError(Tr.k("gpui.c.solidcraft.not.responding"))
            }
        }
    }
}

/// A model on its way: a spinner and what it waits for, over the board's plain slab while the parts come (never a blank view)
struct DLoading: View {
    let text: String
    var body: some View {
        VStack(spacing: 10) {
            ProgressView()
            Text(text).dui(14).foregroundStyle(BackplaneDesign.dim)
        }
        .padding(.horizontal, 20).padding(.vertical, 16)
        .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: DRadius.card))
        .overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(BackplaneDesign.line.opacity(0.6), lineWidth: 1))
        .frame(maxWidth: .infinity, maxHeight: .infinity).allowsHitTesting(false).accessibilityIdentifier("data.viewer.loading")
    }
}

// Files: browse the project, preview what a phone can show, open a board, schematic or model in its tab
private let imageExt: Set<String> = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic"]
private let importOnlyStepExt: Set<String> = ["stpx", "stpz", "stepz", "step.gz", "stp.gz"]
private let cadExt: Set<String> = importOnlyStepExt.union(["osd", "step", "stp", "glb", "sc", "solidcraft", "iges", "igs", "stl", "3mf", "obj"])
private func ext(_ n: String) -> String {
    let lower = n.lowercased()
    return importOnlyStepExt.first { lower.hasSuffix("." + $0) } ?? lower.split(separator: ".").last.map(String.init) ?? ""
}
private func sizeText(_ n: Int) -> String { n < 1024 ? "\(n) B" : n < 1 << 20 ? "\(n / 1024) KB" : "\(n >> 20) MB" }

private struct EditorReply: Decodable { let opened: Bool?; let relative: String?; let location: String?; let editor: String? }
struct EditorMenu: View {
    let client: DataClient
    let thread: String
    let path: String
    var line = 1
    var col = 1
    var link = false
    var caption: String? = nil
    @State private var failure = ""
    @State private var share: Data?
    @State private var sharePath = ""
    @State private var preparing = false
    private func openDesktop() {
        Task {
            do {
                let reply = try await client.call("files.reveal", ["thread": thread, "path": path, "how": link ? "editor-link" : "editor", "line": max(1,line), "col": max(1,col)], as: EditorReply.self)
                let target = reply.location ?? String(path.split(separator: "/").last ?? "")
                client.say("✓ " + target + " · " + (reply.editor ?? Tr.k("editor.desktop")))
            } catch { failure = error.localizedDescription }
        }
    }
    var body: some View {
        Menu {
            Button(Tr.k("editor.desktop")) { openDesktop() }
            if !path.isEmpty {
                Button(Tr.k("android.download.share")) {
                    preparing = true
                    Task {
                        defer { preparing = false }
                        if link {
                            let reply = try? await client.call("files.reveal", ["thread": thread, "path": path, "how": "editor-uri-link"], as: EditorReply.self)
                            guard let relative = reply?.relative else { failure = Tr.k("ios.file.unread"); return }
                            sharePath = relative
                        } else { sharePath = path }
                        share = await client.fileBytes(thread, sharePath)
                        if share == nil { failure = Tr.k("ios.file.unread") }
                    }
                }
            }
        } label: {
            if link || path.isEmpty {
                Label(caption ?? Tr.k("editor.open"), systemImage: "arrow.up.right.square")
                    .font(.footnote).lineLimit(1).padding(.horizontal, 8).frame(minHeight: 36)
                    .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
            } else {
                Image(systemName: "arrow.up.right.square").frame(width: 44, height: 44)
            }
        }.accessibilityLabel(Tr.k("editor.open")).disabled(preparing)
        .alert(Tr.k("editor.open"), isPresented: Binding(get: { !failure.isEmpty }, set: { if !$0 { failure = "" } })) {
            Button(Tr.k("native.common.ok")) { failure = "" }
        } message: { Text(verbatim: failure) }
        .sheet(isPresented: Binding(get: { share != nil }, set: { if !$0 { share = nil } })) {
            if let share {
                let name = String(sharePath.split(separator: "/").last ?? "file")
                DFileCopy { await DDownloads.clipboardFile(share, name: name) }
                ShareLink(item: DSharedFile(name: name, data: share), preview: SharePreview(name)) {
                    Label(Tr.k("ios.share") + " " + name, systemImage: "square.and.arrow.up")
                }.presentationDetents([.medium])
            }
        }
    }
}

struct DataFilesTab: View {
    let client: DataClient
    let thread: DThread
    var start = ""
    var line = 0
    var refreshKey = ""
    var onListingChanged: (String) -> Void = { _ in }
    let open: ((tab: String, path: String)) -> Void
    @State private var dir = ""
    @State private var list: [DEntryRow]?
    @State private var err = ""
    @State private var preview: String?
    @State private var started = false
    @State private var previewLine = 0
    @Environment(\.duoDense) private var duoDense
    @Environment(\.duoClose) private var paneClose
    /// Beside a thread and on a short screen: no row that only names the project, and list rows of 44
    private var compact: Bool { duoDense || paneClose != nil }
    private var rootLabel: String {
        if let p = client.projects.first(where: { $0.id == thread.project }), !p.title.isEmpty { return p.title }
        return thread.title.isEmpty ? Tr.t("Files") : thread.title
    }
    var body: some View {
        VStack(spacing: 0) {
            if let p = preview { DataFilePreview(client: client, thread: thread, path: p, line: previewLine) { preview = nil; previewLine = 0 }.id(p) }
            else {
                if !compact || !dir.isEmpty { HStack(spacing: 4) {
                    if !dir.isEmpty {
                        Button { dir = dir.split(separator: "/").dropLast().joined(separator: "/") } label: {
                            Image(systemName: "chevron.left").font(.system(size: 14, weight: .semibold)).foregroundStyle(BackplaneDesign.accent).frame(width: 44, height: 44).contentShape(Rectangle())
                        }.buttonStyle(.plain).accessibilityLabel(Tr.t("Back")).accessibilityIdentifier("data.files.up")
                    }
                    ScrollView(.horizontal, showsIndicators: false) {
                        Text(dir.isEmpty ? rootLabel : rootLabel + " / " + dir).font(.subheadline.weight(.medium))
                    }.defaultScrollAnchor(.trailing).fixedSize(horizontal: false, vertical: true)
                        .padding(.leading, dir.isEmpty ? 14 : 0)
                    Spacer()
                }.padding(.trailing, 14).frame(minHeight: 44).background(Kit.card).dChromeCap()
                DLine() }
                if !err.isEmpty { Text(Tr.t(err)).foregroundStyle(BackplaneDesign.bad).dui(13).padding(12) }
                if let l = list {
                    List(l.sorted { ($0.dir ? 0 : 1, $0.name.lowercased()) < ($1.dir ? 0 : 1, $1.name.lowercased()) }) { e in
                        let full = dir.isEmpty ? e.name : dir + "/" + e.name
                        HStack {
                        Button {
                            if e.dir { dir = full } else {
                                switch ext(e.name) {
                                case "kicad_pcb", "pcbdoc": open(("Board", full))
                                case "kicad_sch", "schdoc": open(("Schematic", full))
                                case let x where cadExt.contains(x): open(("Mech", full))
                                default: preview = full
                                }
                            }
                        } label: {
                            HStack(spacing: 10) {
                                Image(systemName: e.dir ? "folder.fill" : "doc").font(.body).foregroundStyle(e.dir ? Kit.accent : Kit.secondary).frame(minWidth: 24)
                                Text(e.name).font(.body).foregroundStyle(Kit.ink).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                                Spacer(minLength: 8)
                                if e.dir { Image(systemName: "chevron.right").font(.caption.bold()).foregroundStyle(Kit.secondary) }
                                else { Text(sizeText(e.size)).font(.caption.monospacedDigit()).foregroundStyle(Kit.secondary) }
                            }
                            .padding(.vertical, 4).frame(minHeight: compact ? 44 : 48).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        if !e.dir { EditorMenu(client: client, thread: thread.id, path: full) }
                        }
                        .kitListRow()
                        .accessibilityIdentifier("data.file." + e.name)
                    }
                    .kitList()
                } else if err.isEmpty { ProgressView().padding(24) }
                Spacer(minLength: 0)
            }
        }
        .background(Kit.ground)
        .task(id: "\(dir)|\(refreshKey)") {
            if list == nil { err = "" }
            do {
                let got = try await client.entries(thread.id, path: dir)
                list = got
                err = ""
                onListingChanged(dir + "|" + got.map { "\($0.name):\($0.dir):\($0.size)" }.joined(separator: ","))
            } catch {
                self.err = error.localizedDescription
            }
        }
        .onAppear {
            // a linked file: its folder behind it, the file open at the line
            guard !started, !start.isEmpty else { return }
            started = true; dir = start.split(separator: "/").dropLast().joined(separator: "/"); preview = start; previewLine = line
        }
    }
}

struct DFileSaved: Decodable { let sha: String?; let conflict: Bool? }

/// A text file read, or edited and saved: Edit turns it into a text editor, "Unsaved" shows while it differs from what was loaded, Save
/// writes through the hub's guarded save (the SHA it was loaded at); a file changed on disk since is never overwritten without asking.
struct DataQuickEdit: View {
    let client: DataClient
    let thread: DThread
    let path: String
    let initial: String
    let previewHTML: Bool
    @State private var loaded: DFileLoaded?
    @State private var text = ""
    @State private var editing = false
    @State private var note = ""
    @State private var saved = false
    @State private var conflict: String?
    @State private var busy = false
    private var dirty: Bool { loaded?.hasEdits(text) == true }
    private var source: some View {
        VStack(spacing: 0) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    HStack(spacing: 0) {
                        ForEach([false, true], id: \.self) { mode in
                            Button { editing = mode } label: {
                                Text(Tr.t(mode ? "Edit" : "Read"))
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(mode == editing ? Kit.accent : Kit.secondary)
                                    .padding(.horizontal, 10).frame(minWidth: 44, minHeight: 44)
                                    .background(mode == editing ? Kit.well : Color.clear, in: Capsule())
                                    .contentShape(Rectangle())
                            }.buttonStyle(.plain).accessibilityAddTraits(mode == editing ? .isSelected : [])
                        }
                    }.disabled(loaded?.editable != true).accessibilityElement(children: .contain).accessibilityIdentifier("data.edit.mode")
                    Button(Tr.t("Save")) { Task { await save(over: false) } }.buttonStyle(.kitFilled)
                        .disabled(!dirty || loaded?.editable != true || busy).accessibilityIdentifier("data.edit.save")
                    if dirty { Label(Tr.t("Unsaved"), systemImage: "pencil").font(.caption).foregroundStyle(Kit.warn).accessibilityIdentifier("data.edit.dirty") }
                }.padding(.horizontal, 12)
            }
            if readFailed {
                HStack {
                    Text(Tr.t("This file could not be read.")).foregroundStyle(BackplaneDesign.bad)
                    if conflict == nil { Button(Tr.t("Reload")) { Task { await reload() } }.buttonStyle(.kitPlain).disabled(busy) }
                }
            }
            if conflict != nil {
                VStack(alignment: .leading, spacing: 8) {
                    Text(Tr.t("The file changed on disk since it was opened")).dui(12, weight: .medium).foregroundStyle(BackplaneDesign.bad).fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: 8) {
                        Button(Tr.t("Reload")) { Task { await reload() } }.buttonStyle(.kitPlain)
                        Button(Tr.t("Overwrite")) { Task { await save(over: true) } }.buttonStyle(KitButton(kind: .plain, destructive: true))
                        Spacer(minLength: 0)
                    }
                }.disabled(busy).padding(.horizontal, 12).padding(.vertical, 8).background(BackplaneDesign.bad.opacity(0.12))
            } else if !note.isEmpty { Text(note).dui(11).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.bottom, 6) }
            else if saved && !dirty { Text(Tr.t("Saved")).dui(11).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12) }
            Divider()
            if editing {
                TextEditor(text: $text).font(.system(.footnote, design: .monospaced)).autocorrectionDisabled().textInputAutocapitalization(.never).padding(8).disabled(reloading).accessibilityIdentifier("data.edit.field")
            } else {
                ScrollView {
                    if ["md", "markdown"].contains((path as NSString).pathExtension.lowercased()) { DataMarkdown(text: text, thread: thread.id, basePath: path).padding(12) }
                    else { Text(text).font(.system(.footnote, design: .monospaced)).frame(maxWidth: .infinity, alignment: .leading).padding(12) }
                }.accessibilityIdentifier("data.preview.text")
            }
        }
    }
    var body: some View {
        VStack(spacing: 0) {
            if previewHTML {
                DataHTMLReportView(html: DHTMLReportPreview.isolatedHTML(from: Data(text.utf8))).accessibilityIdentifier("data.preview.html")
            } else { source }
        }
        .task(id: path) {
            guard !dirty else { return }
            if loaded == nil { text = initial }
            await reload()
        }
    }
    @State private var reloading = false
    @State private var readFailed = false
    private func reload() async {
        guard !busy else { return }
        busy = true; reloading = true; readFailed = false
        defer { busy = false; reloading = false }
        let reply = await client.fileLoad(thread.id, path)
        guard !Task.isCancelled else { return }
        readFailed = !DFileLoaded.apply(reply, preview: initial, loaded: &loaded, text: &text)
        if !readFailed, reply?.editable == true { conflict = nil; note = ""; saved = false }
    }
    private func save(over: Bool) async {
        guard !busy, let l = loaded else { return }
        let sent = FileSubmission(text: text)
        note = ""; saved = false
        busy = true; defer { busy = false }
        do {
            let r = try await client.fileSave(thread.id, path, text: sent.text, base: over ? (conflict ?? "") : l.sha)
            if r.conflict == true { conflict = r.sha ?? ""; return }
            loaded = DFileLoaded(text: sent.text, sha: r.sha ?? "", binary: false, truncated: false)
            conflict = nil
            saved = sent.isCurrent(text)
        } catch { note = error.localizedDescription }
    }
}

struct DataFilePreview: View {
    let client: DataClient
    let thread: DThread
    let path: String
    var line = 0
    let close: () -> Void
    @State private var data: Data?
    @State private var failed = false
    @State private var previewHTML = false
    // A replacement can be binary or too large for editing. Keep the current editor's route.
    @State private var editorPreview: Data?
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                KitIconButton(symbol: "chevron.left", label: Tr.t("Back"), action: close)
                    .accessibilityIdentifier("data.preview.back")
                ScrollView(.horizontal, showsIndicators: false) {
                    Button(action: close) {
                        Text(path.split(separator: "/").last.map(String.init) ?? path)
                            .font(.subheadline.weight(.semibold)).foregroundStyle(Kit.ink)
                            .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                    }.buttonStyle(.plain).accessibilityHint(Tr.t("Back"))
                }.fixedSize(horizontal: false, vertical: true)
                EditorMenu(client: client, thread: thread.id, path: path, line: line)
                if let d = editorPreview ?? data, line == 0, DHTMLReportPreview.isPreviewable(path: path, data: d) {
                    Button(streamed(previewHTML ? Tr.t("Source") : Tr.t("Preview"))) { previewHTML.toggle() }
                        .buttonStyle(.kitPlain)
                        .accessibilityIdentifier("data.preview.html.toggle")
                }
            }
            .padding(.horizontal, 12)
            .background(Kit.card)
            FlowRow {
                // the file itself, to keep or open in another app (docs/file-links.md: the Files tab's Download, `/files/get`)
                Button(Tr.t("Download")) { DDownloads.shared.project(thread: thread.id, path: path) }.buttonStyle(.kitPlain).accessibilityIdentifier("data.preview.download")
                if let d = data {
                    DFileCopy { await DDownloads.clipboardFile(d, name: (path as NSString).lastPathComponent) }
                }
                // the OS share sheet with the file itself (Open in / Share)
                if let d = data { ShareLink(item: DSharedFile(name: path.split(separator: "/").last.map(String.init) ?? path, data: d), preview: SharePreview(path.split(separator: "/").last.map(String.init) ?? path)) { Text(Tr.t("Share")) }.buttonStyle(.kitPlain).accessibilityIdentifier("data.preview.share") }
            }
            .padding(.horizontal, 12).background(Kit.card)
            Divider()
            if failed { Text(Tr.t("This file could not be read.")).foregroundStyle(BackplaneDesign.bad).padding(16) }
            else if let d = editorPreview ?? data {
                if imageExt.contains(ext(path)), let dec = DDecodedImage.decode(d) {
                    DPictureView(image: dec.image, animated: dec.animated, contentMode: .fit).padding(8).accessibilityIdentifier("data.preview.image")
                }
                else if ext(path) == "pdf" { DataPDFView(data: d).id(d).accessibilityIdentifier("data.preview.pdf") }
                else if DHTMLReportPreview.separatePreview(path: path, data: d, line: line, requested: previewHTML) {
                    DataHTMLReportView(html: DHTMLReportPreview.isolatedHTML(from: d)).accessibilityIdentifier("data.preview.html")
                }
                else if d.count < 200_000, !d.contains(0) {
                    let t = String(decoding: d, as: UTF8.self)
                    if line > 0 { DataLinedText(text: t, line: line).accessibilityIdentifier("data.preview.text") }
                    else { DataQuickEdit(client: client, thread: thread, path: path, initial: t, previewHTML: previewHTML).id(path).onAppear { editorPreview = d } }
                } else if line == 0, DHTMLReportPreview.isPreviewable(path: path, data: d) {
                    VStack(spacing: 12) {
                        Text(Tr.ios_preview_none(size: sizeText(d.count))).foregroundStyle(.secondary)
                        Button(Tr.t("Preview")) { previewHTML = true }
                            .buttonStyle(DButton(primary: true))
                            .accessibilityIdentifier("data.preview.html.open")
                    }.padding(24)
                } else { Text(Tr.ios_preview_none(size: sizeText(d.count))).foregroundStyle(.secondary).padding(16) }
            } else { ProgressView().padding(24) }
            Spacer(minLength: 0)
        }
        .task(id: path) {
            // Keep the current preview mounted until the read succeeds.
            failed = false
            let bytes = await client.fileBytes(thread.id, path)
            guard !Task.isCancelled else { return }
            data = FileFetch.refreshed(data, with: bytes); failed = data == nil
        }
    }
}
/// A file with its line numbers, scrolled to the line a link named and that line marked.
struct DataLinedText: View {
    let text: String, line: Int
    var body: some View {
        let lines = text.components(separatedBy: "\n")
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(lines.enumerated()), id: \.offset) { i, l in
                        HStack(alignment: .top, spacing: 8) {
                            Text("\(i + 1)").font(.system(.footnote, design: .monospaced)).foregroundStyle(.secondary).frame(width: 44, alignment: .trailing)
                            Text(l.isEmpty ? " " : l).font(.system(.footnote, design: .monospaced)).frame(maxWidth: .infinity, alignment: .leading)
                        }.padding(.vertical, 1).background(i + 1 == line ? BackplaneDesign.accent.opacity(0.22) : Color.clear).id(i + 1)
                            .accessibilityIdentifier(i + 1 == line ? "data.preview.line" : "data.preview.l\(i + 1)")
                    }
                }.padding(.vertical, 8).textSelection(.enabled)
            }.onAppear { DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { proxy.scrollTo(max(1, line - 3), anchor: .top) } }
        }
    }
}
struct DataPDFView: UIViewRepresentable {
    let data: Data
    func makeUIView(context: Context) -> PDFView { let v = PDFView(); v.autoScales = true; v.document = PDFDocument(data: data); return v }
    func updateUIView(_ v: PDFView, context: Context) {}
}

/// Isolated WKWebView for self-contained HTML reports (non-persistent data store, opaque origin, CSP-restricted, no outbound navigation) (#2433).
struct DataHTMLReportView: UIViewRepresentable {
    let html: String
    func makeCoordinator() -> Coordinator { Coordinator() }
    func makeUIView(context: Context) -> WKWebView {
        let cfg = WKWebViewConfiguration()
        cfg.websiteDataStore = .nonPersistent()
        cfg.allowsInlineMediaPlayback = true
        cfg.preferences.javaScriptCanOpenWindowsAutomatically = false
        let v = WKWebView(frame: .zero, configuration: cfg)
        v.navigationDelegate = context.coordinator
        v.isOpaque = false
        v.backgroundColor = .clear
        context.coordinator.loadedHTML = html
        v.loadHTMLString(html, baseURL: nil)
        return v
    }
    func updateUIView(_ v: WKWebView, context: Context) {
        if context.coordinator.loadedHTML != html {
            context.coordinator.loadedHTML = html
            v.loadHTMLString(html, baseURL: nil)
        }
    }
    final class Coordinator: NSObject, WKNavigationDelegate {
        var loadedHTML = ""
        func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
            decisionHandler(DHTMLReportPreview.allowsNavigation(url: navigationAction.request.url) ? .allow : .cancel)
        }
    }
}

private struct PlotRetry: View {
    let plots: PlotStore
    let frame: PlotFrame
    var body: some View {
        VStack(spacing: 12) {
            Text(Tr.k("ios.plot.badref")).font(.footnote).foregroundStyle(.secondary)
            Button(Tr.k("tools.retry")) { plots.retry(frame.key) }
                .buttonStyle(.bordered).accessibilityIdentifier("data.viewer.retry")
        }.padding().frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

// MARK: Split: the schematic, the board and its 3D model at once (stacked in portrait, side by side in landscape)
struct DataSplitTab: View {
    let client: DataClient
    let thread: DThread
    let files: DProjectFiles?
    var board: DBoardRow? = nil
    var sheetPick: String = ""
    var sheetInstance: String = ""
    var standaloneRoot: String = ""
    var sheets: [DSheet] = []
    var openSheet: (String) -> Void = { _ in }
    @Environment(\.colorScheme) private var scheme
    @State private var onSch = DesignWatch()
    @State private var onBoard = DesignWatch()
    @State private var schCamera = PlotCameraController()
    @State private var boardCamera = PlotCameraController()
    var body: some View {
        let root = files?.root ?? ""
        // a board picked in the viewer: its file and the schematic beside it are the panes' sources, keyed by their paths ("" the project's own)
        let bp = board?.pcb ?? "", sp = board?.sch ?? ""
        let schPath = sheetPick.isEmpty ? sp : sheetPick
        let schKeyPath = sheetPick.isEmpty ? sp : sheetPick
        let watchTree = standaloneRoot.isEmpty ? sp : standaloneRoot
        let plots = client.plots
        let _ = (plots.frame?.at, plots.mesh?.at)   // the store changes on each frame: read it so the panes follow
        let sch = plots.cachedFrame("1|\(root)|\(schKeyPath)"), brd = plots.cachedFrame("0|\(root)|\(bp)"), mdl = plots.cachedMesh("2|\(root)|\(bp)")
        let curSchFile = schPath.isEmpty ? (sheets.first?.file ?? files?.sch ?? "") : schPath
        let kids = DSheet.children(sheets, of: curSchFile, instanceId: sheetInstance, root: root)
        GeometryReader { geo in
            let panes = Group {
                pane("Schematic", "sch", sch, nil, "schematic", (files?.sch ?? "").isEmpty && board == nil ? "No schematic in this project yet" : "", source: "split|sch|\(schPath)", childSheets: kids, onSheet: openSheet, watch: onSch, camera: schCamera, file: DesignFocus.relative(curSchFile, root: root))
                pane("Board", "brd", brd, nil, "board", (files?.pcb ?? "").isEmpty && board == nil ? "No board in this project yet" : "", source: "split|brd|\(bp)", watch: onBoard, camera: boardCamera, file: DesignFocus.relative(bp.isEmpty ? files?.pcb ?? "" : bp, root: root))
                pane("3D", "3d", brd, mdl, "3d", (files?.pcb ?? "").isEmpty && board == nil ? "No board in this project yet" : "", source: "split|3d|\(bp)")
            }
            if geo.size.width > geo.size.height { HStack(spacing: 0) { panes } } else { VStack(spacing: 0) { panes } }
        }
        // asked again once the line is back: the hub forgets what a connection watched when it closes
        .task(id: root + "|" + bp + "|" + schPath + "|" + watchTree + "|\(client.conn == .online)") { if !root.isEmpty { try? await client.watch(thread.id, kind: "split", path: sheetPick, board: bp, tree: watchTree) } }
        .accessibilityIdentifier("data.split")
    }
    @ViewBuilder private func pane(_ label: String, _ id: String, _ frame: PlotFrame?, _ mesh: MeshFrame?, _ open: String, _ none: String, source: String, childSheets: [DSheet] = [], onSheet: @escaping (String) -> Void = { _ in }, watch: DesignWatch? = nil, camera: PlotCameraController? = nil, file: String = "") -> some View {
        let live: LiveSteps = watch == nil ? ([], []) : client.agentLive.steps(kind: open, file: file, root: files?.root ?? "", thread: thread.id)
        ZStack(alignment: .topLeading) {
            if let v = plainViewer(open: open, source: source, picked: "", off: 0, dim: 0, lift: 255, light: scheme == .light) {
                PlotCanvasView(frame: (frame?.none.isEmpty ?? true) ? frame : nil, mesh: mesh, parts: mesh.flatMap { client.plots.parts.parts($0.key) }, scope: thread.id + "|split", viewer: v, cameraController: camera, pick: { _ in }, sheet: onSheet, childSheets: childSheets,
                               marks: live.here.isEmpty ? [] : watch?.marks ?? [], follow: live.here.isEmpty ? nil : watch?.follow).accessibilityIdentifier("data.split." + id)
            }
            Text(Tr.t(label).uppercased()).font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary).padding(6)
            let say = !none.isEmpty ? none : (frame?.none ?? "")
            if let frame, frame.badReference { PlotRetry(plots: client.plots, frame: frame) }
            else if !say.isEmpty { Text(Tr.t(say)).font(.system(.footnote, design: .monospaced)).foregroundStyle(.secondary).padding(12).frame(maxWidth: .infinity, maxHeight: .infinity) }
            else if frame == nil && (open != "3d" || mesh == nil) { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) }
            if let watch { DesignCorner(live: (live.here, []), watch: watch, top: 28) }
        }
        .onAppear { if let watch { camera?.onUserCamera = { watch.touched() } } }
        .task(id: DesignWatch.Key(live.here, at: frame?.at)) { await watch?.resolve(live.here, frame: frame, client: client) }
        .overlay(Rectangle().stroke(.secondary.opacity(0.3)))
    }
}

// MARK: Diff and Review (the hub's git.diff and review.* requests)
struct DDiff: Decodable { var diff: String; var nogit: String
    enum CodingKeys: String, CodingKey { case diff, nogit }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); diff = c.str(.diff); nogit = c.str(.nogit) } }
struct DTask: Decodable, Identifiable { var text: String; var done: Bool; var group: String; var id: String { group + "|" + text }
    enum CodingKeys: String, CodingKey { case text, done, group }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); text = c.str(.text); done = c.bool(.done); group = c.str(.group) } }
struct DReport: Decodable { var md: String; var err: String; var gate: String; var line: String; var tasks: [DTask]
    enum CodingKeys: String, CodingKey { case md, err, gate, line, tasks }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); md = c.str(.md); err = c.str(.err); gate = c.str(.gate); line = c.str(.line); tasks = (try? c.decode([DTask].self, forKey: .tasks)) ?? [] } }
struct DReportReply: Decodable { var report: DReport
    enum CodingKeys: String, CodingKey { case report }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); if let r = try? c.decode(DReport.self, forKey: .report) { report = r } else { report = try DReport(from: d) } } }
struct DTicked: Decodable { var ticked: DReport
    enum CodingKeys: String, CodingKey { case ticked }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); ticked = try c.decode(DReport.self, forKey: .ticked) } }
struct DComment: Decodable, Identifiable {
    let kind: String
    let line: Int
    var file: String; var x: Double; var y: Double
    var id: String; var text: String; var by: String; var parent: String; var resolved: Bool
    enum CodingKeys: String, CodingKey { case id, text, by, parent, resolved, file, x, y, kind, l0 }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); id = c.str(.id); text = c.str(.text); by = c.str(.by); parent = c.str(.parent); resolved = c.bool(.resolved)
        kind = c.str(.kind); line = Int(c.int(.l0))
        file = c.str(.file); x = (try? c.decode(Double.self, forKey: .x)) ?? 0; y = (try? c.decode(Double.self, forKey: .y)) ?? 0
    }
}
struct DGitText: Decodable { var text: String
    enum CodingKeys: String, CodingKey { case text }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); text = (try? c.decode(String.self, forKey: .text)) ?? "" } }
struct DComments: Decodable { var comments: [DComment]
    enum CodingKeys: String, CodingKey { case comments }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); comments = (try? c.decode([DComment].self, forKey: .comments)) ?? [] } }

extension DataClient {
    func diff(_ thread: String) async throws -> DDiff { try await call("viewer.diff", ["thread": thread]) }
    /// The Diff header's Commit & push (`commit_push`) and PR (`commit_push_pr`): the hub's git in the thread's folder; git's answer lines.
    func gitAct(_ thread: String, _ action: String) async throws -> String { (try await call("viewer.git", ["thread": thread, "action": action]) as DGitText).text }
    func reviewPage(_ thread: String, _ page: String) async throws -> DReport { (try await call("review.page", ["thread": thread, "page": page]) as DReportReply).report }
    func tick(_ thread: String, _ index: Int) async -> [DTask]? { (try? await call("review.tick", ["thread": thread, "index": index]) as DTicked)?.ticked.tasks }
    func comments(_ thread: String) async throws -> [DComment] { (try await call("review.list", ["thread": thread]) as DComments).comments }
    func comment(_ thread: String, _ op: String, _ extra: [String: Any] = [:]) async throws {
        var p = extra; p["thread"] = thread; p["op"] = op
        _ = try await call("review.comment", p, as: DEmpty.self)
    }
}

struct DataDiffTab: View {
    let client: DataClient
    let thread: DThread
    @State private var diff: DDiff?
    @State private var parsed: DiffModel.Parsed?
    @ScaledMetric(relativeTo: .footnote) private var digitWidth: CGFloat = 6.2
    @State private var open: [String: Bool] = [:]
    @State private var err = ""
    @State private var n = 0
    // the desktop Diff header's Commit & push and PR (no Revert from a phone): each asks first; git's answer stays under the header
    @State private var asking = ""
    @State private var acting = false
    @State private var said = ""
    @State private var saidBad = false
    // the Diff page the hub models (feature codereview; DataReviewDiff.swift): drawn in place of the body below while `viewer.review` answers
    @State private var noReview = false
    private var modelled: Bool { client.has("codereview") && !noReview }
    private var canAct: Bool { !(diff?.diff.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true) && (diff?.nogit.isEmpty ?? false) && !acting && !thread.id.contains("~") }
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                KitIconButton(symbol: "arrow.clockwise", label: Tr.t("Refresh")) { n += 1 }
                    .accessibilityIdentifier("data.diff.refresh")
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        Button(Tr.t("Commit & push")) { asking = "commit_push" }.buttonStyle(.kitPlain).disabled(!canAct).accessibilityIdentifier("data.diff.commit")
                        Button(Tr.k("android.diff.pr")) { asking = "commit_push_pr" }.buttonStyle(.kitPlain).disabled(!canAct).accessibilityIdentifier("data.diff.pr")
                    }
                }
            }
            .padding(.horizontal, 8).background(Kit.card)
            if !said.isEmpty {
                ViewThatFits(in: .vertical) {
                    gitResult.fixedSize(horizontal: false, vertical: true)
                    ScrollView { gitResult }
                }
                .frame(maxHeight: 100).background(Kit.card)
            }
            Divider()
            if modelled {
                DataReviewDiff(client: client, thread: thread, refresh: n) {
                    // an older hub: today's view, from the diff already read
                    noReview = true
                    if parsed == nil, let d = diff { parsed = DiffModel.parse(d.diff) }
                }
            }
            else if !err.isEmpty { Text(Tr.t(err)).foregroundStyle(BackplaneDesign.bad).font(.footnote).padding(16) }
            else if let d = diff {
                if !d.nogit.isEmpty { Text(Tr.t("This project is not a git repository, so there is nothing to compare.")).foregroundStyle(.secondary).padding(16).accessibilityIdentifier("data.diff.nogit") }
                else if d.diff.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { Text(Tr.t("No changes.")).foregroundStyle(.secondary).padding(16) }
                else if let p = parsed {
                    // the totals, then per file a header that folds and its numbered, wrapped lines (DiffModel)
                    Text(summary(p)).dmono(12).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 8).accessibilityIdentifier("data.diff.summary")
                    Divider()
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 0) {
                            ForEach(Array(p.files.enumerated()), id: \.offset) { i, f in
                                fileRows(i, f, isOpen(f, p))
                            }
                        }
                    }.accessibilityIdentifier("data.diff.list")
                }
            } else { ProgressView().padding(24) }
            Spacer(minLength: 0)
        }
        .confirmationDialog(asking == "commit_push" ? Tr.t("Commit & push") : Tr.k("android.diff.pr"), isPresented: Binding(get: { !asking.isEmpty }, set: { if !$0 { asking = "" } }), titleVisibility: .visible) {
            Button(streamed(asking == "commit_push" ? Tr.t("Commit & push") : Tr.k("android.diff.pr"))) {
                let a = asking; asking = ""; acting = true; said = ""; saidBad = false
                Task { do { said = try await client.gitAct(thread.id, a) } catch { said = error.localizedDescription; saidBad = true }; acting = false; n += 1 }
            }.accessibilityIdentifier("data.diff.act.confirm")
            Button(Tr.t("Cancel"), role: .cancel) {}
        } message: { Text(Tr.k(asking == "commit_push" ? "android.diff.commit.ask" : "android.diff.pr.ask")) }
        .task(id: n) {
            diff = nil; parsed = nil; err = ""
            // the modelled page draws itself; the diff's text still says whether there is anything to commit (and is the older hub's view)
            do { let d = try await client.diff(thread.id); parsed = modelled ? nil : DiffModel.parse(d.diff); diff = d } catch { self.err = error.localizedDescription }
        }
    }

    private var gitResult: some View {
        let failed = saidBad || said.split(separator: "\n").contains { $0.hasPrefix("error") }
        return Text(verbatim: streamed(said)).dmono(11).foregroundStyle(failed ? Kit.bad : Kit.secondary)
            .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 12).padding(.vertical, 4).accessibilityIdentifier("data.diff.said")
    }

    /// Open by default when few files or a short one; a file past the line cap (nothing of it kept) starts folded.
    private func isOpen(_ f: DiffModel.File, _ p: DiffModel.Parsed) -> Bool {
        open[f.path] ?? ((p.files.count <= 3 || f.lines.count <= 80) && !(f.cut && f.lines.isEmpty))
    }

    /// "60 files, +0 −1227238": the added part green, the removed part red (counts as plain digits, as the desktop writes them).
    private func summary(_ p: DiffModel.Parsed) -> AttributedString {
        let s = p.files.count == 1 ? Tr.mobile_diff_summary_one(added: String(p.added), removed: String(p.removed))
            : Tr.mobile_diff_summary(files: String(p.files.count), added: String(p.added), removed: String(p.removed))
        var a = AttributedString(s)
        if let r = a.range(of: "+" + String(p.added), options: .backwards) { a[r].foregroundColor = BackplaneDesign.ok }
        if let r = a.range(of: "−" + String(p.removed), options: .backwards) { a[r].foregroundColor = BackplaneDesign.bad }
        return a
    }

    @ViewBuilder private func fileRows(_ i: Int, _ f: DiffModel.File, _ shown: Bool) -> some View {
        HStack {
        Button { open[f.path] = !shown } label: { fileHead(f, shown) }.buttonStyle(.plain).accessibilityIdentifier("data.diff.file.\(i)")
        EditorMenu(client: client, thread: thread.id, path: f.path, line: f.lines.first(where: { $0.new > 0 })?.new ?? 1)
        }
        Divider()
        if shown {
            let w = gutter(f)
            ForEach(Array(f.lines.enumerated()), id: \.offset) { _, l in lineRow(l, w) }
            if f.cut {
                Text(Tr.k("gpui.c.diff.cut")).dmono(12).foregroundStyle(BackplaneDesign.dim)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 8)
            }
        }
    }

    /// Keep the path and totals readable when they need separate lines.
    private func fileHead(_ f: DiffModel.File, _ shown: Bool) -> some View {
        HStack(spacing: 6) {
            Image(systemName: shown ? "chevron.down" : "chevron.right")
                .font(.caption.bold()).foregroundStyle(Kit.secondary)
            FlowRow {
                Text(verbatim: streamed(f.path)).dmono(12, bold: true)
                    .foregroundStyle(Kit.ink).multilineTextAlignment(.leading)
                if stateWord(f.state).isEmpty {
                    Text(verbatim: streamed("+" + String(f.added))).dmono(11).foregroundStyle(Kit.good)
                    Text(verbatim: streamed("−" + String(f.removed))).dmono(11).foregroundStyle(Kit.bad)
                } else {
                    Text(stateWord(f.state)).dmono(11).foregroundStyle(Kit.secondary)
                }
            }
        }
        .padding(.horizontal, 8).padding(.vertical, 6)
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        .background(BackplaneDesign.panel).contentShape(Rectangle())
    }

    /// One line: the old and new numbers, then its text, wrapping; + green, - red, a hunk head on the panel in the accent.
    private func lineRow(_ l: DiffModel.Line, _ w: CGFloat) -> some View {
        let text = (l.kind == "+" || l.kind == "-" || l.kind == " ") ? String(l.kind) + l.text : l.text
        return HStack(alignment: .firstTextBaseline, spacing: 0) {
            Text(verbatim: streamed(l.old > 0 ? String(l.old) : " ")).dmono(10).foregroundStyle(Kit.secondary).lineLimit(1).frame(width: w, alignment: .trailing)
            Text(verbatim: streamed(l.new > 0 ? String(l.new) : " ")).dmono(10).foregroundStyle(Kit.secondary).lineLimit(1).frame(width: w, alignment: .trailing)
            Text(verbatim: streamed(text.isEmpty ? " " : text)).dmono(12).foregroundStyle(lineColor(l.kind))
                .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 8)
        }
        .padding(.vertical, 1).padding(.trailing, 8).background(lineTint(l.kind))
    }

    /// The gutter's width: four digits, more when the file's numbers are longer.
    private func gutter(_ f: DiffModel.File) -> CGFloat {
        let top = f.lines.reduce(0) { max($0, max($1.old, $1.new)) }
        return CGFloat(max(4, String(top).count)) * digitWidth + 4
    }
    private func stateWord(_ s: String) -> String {
        switch s {
        case "new": return Tr.k("mobile.diff.new")
        case "deleted": return Tr.k("mobile.diff.deleted")
        case "renamed": return Tr.k("mobile.diff.renamed")
        case "binary": return Tr.k("mobile.diff.binary")
        default: return ""
        }
    }
    private func lineColor(_ k: Character) -> Color {
        switch k {
        case "@": return BackplaneDesign.accent
        case "\\": return BackplaneDesign.dim
        default: return BackplaneDesign.text
        }
    }
    private func lineTint(_ k: Character) -> Color {
        switch k {
        case "+": return BackplaneDesign.ok.opacity(0.12)
        case "-": return BackplaneDesign.bad.opacity(0.12)
        case "@": return BackplaneDesign.panel
        default: return .clear
        }
    }
}

struct DataReviewTab: View {
    let client: DataClient
    let thread: DThread
    @State private var page = "Checks"
    var body: some View {
        VStack(spacing: 0) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(["Checks", "BOM", "Comments", "Release"], id: \.self) { p in
                        Button(streamed(Tr.t(p))) { page = p }
                            .buttonStyle(KitButton(kind: p == page ? .tinted : .plain))
                            .accessibilityAddTraits(p == page ? .isSelected : [])
                            .accessibilityIdentifier("data.review.page." + p)
                    }
                }
                .padding(.horizontal, 12).padding(.vertical, 4)
            }
            .background(Kit.card)
            Divider()
            switch page {
            case "BOM": DataReportPage(client: client, thread: thread, kind: "bom", ticks: false)
            case "Comments": DataCommentsPage(client: client, thread: thread)
            case "Release": DataReportPage(client: client, thread: thread, kind: "release", ticks: false)
            default: DataReportPage(client: client, thread: thread, kind: "checks", ticks: true)
            }
        }
    }
}
struct DataReportPage: View {
    let client: DataClient
    let thread: DThread
    let kind: String
    let ticks: Bool
    @State private var rep: DReport?
    @State private var tasks: [DTask] = []
    @State private var err = ""
    @State private var run = 0
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                Button(streamed(Tr.t(ticks ? "Run checks" : "Refresh"))) { run += 1 }.buttonStyle(.kitFilled).accessibilityIdentifier("data.review.run")
                if !err.isEmpty { Text(Tr.t(err)).foregroundStyle(BackplaneDesign.bad).font(.footnote) }
                if let r = rep {
                    if !r.line.isEmpty { Text(Tr.t(r.line)).font(.headline).foregroundStyle(Kit.ink) }
                    if !r.gate.isEmpty { Text(Tr.t(r.gate)).font(.caption).foregroundStyle(.secondary) }
                    if !r.err.isEmpty { Text(Tr.t(r.err)).font(.footnote).foregroundStyle(BackplaneDesign.bad) }
                    if !r.md.isEmpty { ScrollView(.horizontal) { Text(.init(r.md)).font(.system(.caption, design: .monospaced)) } }
                    if ticks { ForEach(Array(tasks.enumerated()), id: \.offset) { i, t in
                        Button { Task { if let n = await client.tick(thread.id, i) { tasks = n } } } label: {
                            HStack(alignment: .top, spacing: 10) {
                                Image(systemName: t.done ? "checkmark.square.fill" : "square").foregroundStyle(t.done ? BackplaneDesign.accent : BackplaneDesign.dim)
                                Text(t.text).font(.body).foregroundStyle(Kit.ink).multilineTextAlignment(.leading)
                                Spacer(minLength: 0)
                            }.frame(minHeight: 44).contentShape(Rectangle())
                        }.buttonStyle(.plain)
                        .accessibilityAddTraits(t.done ? .isSelected : [])
                        .accessibilityIdentifier("data.review.task.\(i)") } }
                } else if err.isEmpty { ProgressView() }
            }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
        }
        .task(id: kind + "\(run)") { rep = nil; err = ""; do { let r = try await client.reviewPage(thread.id, kind); rep = r; tasks = r.tasks } catch { self.err = error.localizedDescription } }
    }
}
struct DataCommentsPage: View {
    let client: DataClient
    let thread: DThread
    var anchor: DesignNote?
    var file = ""
    var kind = ""
    @Environment(\.dismiss) private var dismiss
    @State private var list: [DComment]?
    @State private var draft = ""
    @State private var reply = ""
    @State private var busy = false
    @State private var err = ""
    private var parent: String { anchor?.parent ?? reply }

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 10) {
                    if !err.isEmpty { Text(Tr.t(err)).foregroundStyle(BackplaneDesign.bad).font(.footnote) }
                    if let anchor, anchor.parent.isEmpty {
                        Text(file).dmono(13)
                        Text(Tr.native_review_place(x: String(format: "%.2f", anchor.x), y: String(format: "%.2f", anchor.y))).dmono(13)
                    } else if let l = list {
                        if l.isEmpty { Text(Tr.k("ios.review.comments.none")).font(.footnote).foregroundStyle(.secondary) }
                        ForEach(l.filter { $0.parent.isEmpty && (anchor == nil || $0.id == parent) }) { c in
                            comment(c, all: l)
                        }
                    } else if err.isEmpty { ProgressView() }
                }.padding(12)
            }.refreshable { await load() }.accessibilityIdentifier("data.review.comments")
            Divider()
            if !reply.isEmpty {
                HStack {
                    ScrollView(.horizontal, showsIndicators: false) {
                        Text(list?.first { $0.id == reply }?.text ?? "").font(.caption).fixedSize()
                    }.fixedSize(horizontal: false, vertical: true)
                    Button(Tr.k("common.cancel")) { reply = "" }.buttonStyle(.kitPlain)
                }.padding(.horizontal, 12)
            }
            HStack {
                TextField(Tr.k("ios.review.comment.field"), text: $draft, axis: .vertical).lineLimit(1...5)
                    .dmono(14).padding(8).frame(minHeight: 44).dbox().accessibilityIdentifier("data.review.composer")
                Button(Tr.k(parent.isEmpty ? "common.add" : "review.reply")) { add() }
                    .buttonStyle(.kitFilled).disabled(draft.trimmingCharacters(in: .whitespaces).isEmpty)
                    .accessibilityIdentifier("data.review.add")
            }.padding(8).background(BackplaneDesign.panel)
        }
        .disabled(busy)
        .task(id: thread.state == "working" ? 0 : thread.updatedAt) { if anchor?.parent.isEmpty != true { await load() } }
    }

    private func comment(_ c: DComment, all: [DComment]) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text((c.by.isEmpty ? Tr.t("you") : c.by) + (c.resolved ? " · " + Tr.k("ios.review.resolved") : "")).dmono(12).foregroundStyle(.secondary)
            if !c.file.isEmpty { Text(c.file + " · " + Tr.native_review_place(x: String(format: "%.2f", c.x), y: String(format: "%.2f", c.y))).dmono(11).foregroundStyle(.secondary) }
            Text(c.text).font(.body).textSelection(.enabled)
            ForEach(all.filter { $0.parent == c.id }) { r in Text("↳ " + r.text).font(.footnote).foregroundStyle(.secondary) }
            FlowRow(spacing: 12) {
                if anchor == nil { Button(Tr.k("review.reply")) { reply = c.id }.buttonStyle(.kitPlain) }
                Button(Tr.k(c.resolved ? "ios.review.reopen" : "ios.review.resolve")) {
                    perform(c.resolved ? "reopen" : "resolve", ["id": c.id])
                }.buttonStyle(.kitPlain).accessibilityIdentifier("data.review.resolve." + c.id)
            }
        }.padding(12).frame(maxWidth: .infinity, alignment: .leading).dbox()
    }

    private func add() {
        var p: [String: Any] = ["text": draft, "parent": parent]
        if let anchor, parent.isEmpty {
            p["file"] = file; p["x"] = anchor.x; p["y"] = anchor.y; p["kind"] = kind
        }
        perform("add", p)
    }
    private func perform(_ op: String, _ extra: [String: Any]) {
        busy = true
        Task {
            defer { busy = false }
            do {
                try await client.comment(thread.id, op, extra)
                if op == "add" {
                    draft = ""; reply = ""
                    if anchor?.parent.isEmpty == true { dismiss(); return }
                }
                await load()
            } catch { err = error.localizedDescription }
        }
    }
    private func load() async {
        do { list = try await client.comments(thread.id); err = "" } catch { err = error.localizedDescription }
    }
}

/// An address as typed: with a scheme it is as it is; a local or numeric host (localhost, 127.x, 10.x, 192.168.x, host:port) is http, anything else https.
func pageUrl(_ t: String) -> String {
    let u = t.trimmingCharacters(in: .whitespaces)
    if u.contains("://") { return u }
    let host = String(u.split(separator: "/", omittingEmptySubsequences: false).first ?? "")
    let local = host.hasPrefix("localhost") || host.range(of: "^(127|10)\\.[0-9.]+(:[0-9]+)?$|^192\\.168\\.[0-9.]+(:[0-9]+)?$", options: .regularExpression) != nil || host.range(of: ":[0-9]+$", options: .regularExpression) != nil
    return (local ? "http://" : "https://") + u
}

/// A project file handed to the share sheet as itself (its name and bytes; a temporary file for the receiving app).
struct DSharedFile: Transferable {
    let name: String
    let data: Data
    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(exportedContentType: .data) { f in
            let u = FileManager.default.temporaryDirectory.appendingPathComponent(f.name)
            try f.data.write(to: u, options: .atomic)
            return SentTransferredFile(u)
        }
    }
}
