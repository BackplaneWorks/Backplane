import SwiftUI

// The app when it speaks data/1 (build with SWIFT_ACTIVE_COMPILATION_CONDITIONS "GPUI_NATIVE DATA_APP"): no engine, no bridge, no server-drawn views.
#if DATA_APP
@main
struct DataApp: App {
    private let webCache: Void = WebCache.memoryOnly() // the first: nothing has asked a hub yet
    @UIApplicationDelegateAdaptor private var push: PushDelegate
    @State private var client = DataClient.shared
    private let monoFonts: Void = Mono.register()
    var body: some Scene {
        WindowGroup {
            #if DEBUG
            if let f = ProcessInfo.processInfo.environment["BACKPLANE_MDPREVIEW"], let t = try? String(contentsOfFile: f, encoding: .utf8) {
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
                    }.frame(width: box.width, height: box.height).clipped().offset(x: 40, y: 40)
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
