import SwiftUI

// The app when it speaks data/1 (build with SWIFT_ACTIVE_COMPILATION_CONDITIONS "GPUI_NATIVE DATA_APP"): no engine, no bridge, no server-drawn views.
#if DATA_APP
@main
struct DataApp: App {
    private let webCache: Void = WebCache.memoryOnly() // the first: nothing has asked a hub yet
    @UIApplicationDelegateAdaptor private var push: PushDelegate
    @State private var client = DataClient.shared
    #if DEBUG && targetEnvironment(simulator)
    @State private var canvasHeight: CGFloat = 0
    #endif
    private let monoFonts: Void = Mono.register()
    var body: some Scene {
        WindowGroup {
            #if DEBUG
            if let scene = ProcessInfo.processInfo.environment["BP_GATE_SCENE"] {
                #if targetEnvironment(simulator)
                if scene == "links" || scene == "work-links" {
                    LinkGateView(client: client, tray: scene == "work-links")
                } else if let box = duoDebugFrame() {
                    // Pin the top of the viewport while the keyboard reduces the available height.
                    GeometryReader { canvas in
                        let top = max(canvasHeight, canvas.size.height) - box.height
                        GatePreview(client: client, scene: scene)
                            .environment(\.duoDense, DuoDensity.dense(screenHeight: box.height))
                            .frame(width: box.width, height: max(0, canvas.size.height - top))
                            .clipped().offset(x: 40, y: top)
                            .onAppear { canvasHeight = canvas.size.height }
                    }.ignoresSafeArea(.container)
                } else {
                    GatePreview(client: client, scene: scene)
                }
                #else
                DataRoot(client: client)
                #endif
            } else if let f = ProcessInfo.processInfo.environment["BACKPLANE_MDPREVIEW"], let t = try? String(contentsOfFile: f, encoding: .utf8) {
                DMdPreview(full: t, stream: ProcessInfo.processInfo.environment["BACKPLANE_MDSTREAM"] == "1").preferredColorScheme(AppSettings.shared.colorScheme)
            } else if let pf = ProcessInfo.processInfo.environment["BACKPLANE_PLAN_PREVIEW"], let raw = try? Data(contentsOf: URL(fileURLWithPath: pf)) {
                DataPlanFloorplannerView(client: DataClient.previewPlan(raw), fallbackProject: "/proj/ecc83-pp.kicad_pro")
                    .preferredColorScheme(ProcessInfo.processInfo.environment["BACKPLANE_THEME"] == "light" ? .light : .dark)
            } else if let box = duoDebugFrame() {
                Color.black.ignoresSafeArea().overlay(alignment: .topLeading) {
                    Group {
                        if ProcessInfo.processInfo.environment["BACKPLANE_WIDE_THREAD"] == "1" {
                            NavigationStack { DataThreadView(client: client, id: "preview") }
                                .environment(\.duoDense, DuoDensity.dense(screenHeight: box.height))
                                .onAppear { client.previewWideThread() }
                        } else { DataRoot(client: client) }
                    }.modifier(DDebugFrame(box: box)).clipped().offset(x: 40, y: 40)
                }.ignoresSafeArea()
            } else { DataRoot(client: client) }
            #else
            DataRoot(client: client)
            #endif
        }
    }

    #if DEBUG
    private func duoDebugFrame() -> CGSize? {
        guard let raw = ProcessInfo.processInfo.environment["BACKPLANE_DUO_FRAME"] else { return nil }
        let parts = raw.split(separator: "x").compactMap { Double($0) }
        guard parts.count == 2, parts[0] >= 200, parts[1] >= 200 else { return nil }
        return CGSize(width: parts[0], height: parts[1])
    }
    #endif
}
#endif

#if DATA_APP && DEBUG && targetEnvironment(simulator)
private struct GatePreview: View {
    let client: DataClient
    let scene: String
    @State private var prepared = false
    /// Scene "open": which opening this is, and whether the bottom of the page is taken, as by a keyboard (every third opening changes it on its way).
    @State private var turn = 0
    @State private var short = false
    var body: some View {
        NavigationStack {
            if prepared, scene == "open" {
                DataThreadView(client: client, id: "open\(turn % 3)").id(turn)
                    .padding(.bottom, short ? 220 : 0)
                    .overlay(alignment: .top) {
                        Button { turn += 1 } label: { Text(verbatim: "→ \(turn)").padding(12).background(.black) }.accessibilityIdentifier("gate.next")
                    }
                    // BP_GATE_TURNS: opens that many by itself, each watched for a second. The watch starts a little after the page, most of all on the
                    // first one, right after the launch: turned too early, its last look finds no page any more.
                    .task(id: -turn) {
                        guard turn < Int(ProcessInfo.processInfo.environment["BP_GATE_TURNS"] ?? "") ?? 0, (try? await Task.sleep(for: .milliseconds(turn == 0 ? 3000 : 1600))) != nil else { return }
                        turn += 1
                    }
                    .task(id: turn) {
                        guard turn % 3 == 2, (try? await Task.sleep(for: .milliseconds(250))) != nil else { return }
                        short.toggle()
                    }
            } else if prepared {
                if scene == "room" {
                    let room = try! JSONDecoder().decode(DRoom.self, from: Data(#"{"id":"preview-room","name":"Garden"}"#.utf8))
                    DataRoomView(client: client, room: room)
                        .overlay(alignment: .top) {
                            Text(verbatim: String(client.gateReads)).accessibilityIdentifier("gate.reads")
                            if !client.lastLink.isEmpty { Text(verbatim: client.lastLink).accessibilityIdentifier("gate.link") }
                        }
                } else {
                    DataThreadView(client: client, id: "preview")
                        .overlay(alignment: .top) {
                            if client.gateInterrupted { Text(Tr.t("OK")).accessibilityIdentifier("gate.interrupted") }
                        }
                }
            }
        }.onAppear {
            guard !prepared else { return }
            client.previewGate(scene)
            prepared = true
        }
    }
}
#endif
