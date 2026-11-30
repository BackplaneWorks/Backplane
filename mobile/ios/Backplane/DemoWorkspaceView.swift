import SwiftUI

// Offline read-only demo workspace for App Review and first-launch exploration.
// Self-contained: zero network calls, zero hub required, zero billing/upgrade links.

private enum DemoTab: Int, CaseIterable, Identifiable {
    case thread = 0
    case board = 1
    case model = 2

    var id: Int { rawValue }

    var label: String {
        switch self {
        case .thread: return Tr.k("native.demo.tab.thread")
        case .board: return Tr.k("native.demo.tab.board")
        case .model: return Tr.k("native.demo.tab.model")
        }
    }

    var icon: String {
        switch self {
        case .thread: return "text.bubble"
        case .board: return "cpu"
        case .model: return "cube"
        }
    }
}

private struct DemoToolItem: Identifiable {
    let id: String
    let tool: String
    let target: String
    let summary: String
    let detail: String
}

struct DemoWorkspaceView: View {
    let onExit: () -> Void
    @State private var tab: DemoTab = .thread
    @State private var toolsExpanded = true
    private let demoPaths = "boards/sensor-node · mech/enclosure.step"
    private let demoToolTags = "kicad_edit · drc · solidcraft"
    private let demoStepFile = "mech/enclosure.step"

    private var demoTools: [DemoToolItem] {
        [
            DemoToolItem(
                id: "kicad",
                tool: "kicad_edit",
                target: "boards/sensor-node/sensor-node.kicad_pcb",
                summary: Tr.k("native.demo.tools.kicad.summary"),
                detail: "move(U2, x: 39.5, y: 22.0, rot: 0)\nplace(R3, 36.2, 20.5) · place(R4, 36.2, 23.5)\nroute(I2C_SDA, F.Cu, 0.18mm) · route(I2C_SCL, F.Cu, 0.18mm)"
            ),
            DemoToolItem(
                id: "drc",
                tool: "kicad-cli pcb drc",
                target: "boards/sensor-node/sensor-node.kicad_pcb",
                summary: Tr.k("native.demo.tools.drc.summary"),
                detail: "violations: 0 · unconnected: 0 · schematic_parity: ok"
            ),
            DemoToolItem(
                id: "cad",
                tool: "solidcraft_execute",
                target: "mech/enclosure.step",
                summary: Tr.k("native.demo.tools.cad.summary"),
                detail: "shell(52.0 x 34.0 x 14.0 mm, wall: 1.8 mm)\ncutout(usb_c, x: 0, y: 17.0, z: 5.2) · vents(bme280, 4 slots)"
            ),
        ]
    }

    var body: some View {
        VStack(spacing: 0) {
            headerBar
            DLine()
            offlineBanner
            DLine()
            tabBar
            DLine()
            Group {
                switch tab {
                case .thread:
                    threadContent
                case .board:
                    DemoBoardPreview()
                case .model:
                    DemoModelPreview()
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(BackplaneDesign.background)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("demo.workspace")
    }

    private var headerBar: some View {
        HStack(spacing: 10) {
            BrandMark(size: 24)
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 6) {
                    Text(Tr.k("native.demo.project.title"))
                        .dui(15, weight: .semibold)
                        .foregroundStyle(BackplaneDesign.text)
                        .lineLimit(1)
                    Text(Tr.k("native.demo.badge"))
                        .dmono(10, bold: true)
                        .foregroundStyle(BackplaneDesign.accent)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(BackplaneDesign.accent.opacity(0.14), in: RoundedRectangle(cornerRadius: 6))
                }
                Text(Tr.k("native.demo.project.subtitle"))
                    .dui(12)
                    .foregroundStyle(BackplaneDesign.dim)
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            Button(action: onExit) {
                Text(Tr.k("native.demo.exit"))
                    .dui(13, weight: .semibold)
                    .foregroundStyle(BackplaneDesign.onAccent)
                    .padding(.horizontal, 12)
                    .frame(minHeight: 32)
                    .background(BackplaneDesign.accent, in: RoundedRectangle(cornerRadius: DRadius.control))
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("demo.exit")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(BackplaneDesign.panel)
        .dChromeCap()
    }

    private var offlineBanner: some View {
        HStack(spacing: 8) {
            Circle()
                .fill(BackplaneDesign.ok)
                .frame(width: 7, height: 7)
            Text(Tr.k("native.demo.banner"))
                .dmono(11)
                .foregroundStyle(BackplaneDesign.dim)
                .lineLimit(1)
            Spacer()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .background(BackplaneDesign.raised)
        .dChromeCap()
    }

    private var tabBar: some View {
        HStack(spacing: 6) {
            ForEach(DemoTab.allCases) { item in
                let selected = tab == item
                Button {
                    withAnimation(.easeInOut(duration: 0.16)) { tab = item }
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: item.icon)
                            .font(.system(size: 12, weight: .semibold))
                        Text(item.label)
                            .dui(13, weight: selected ? .semibold : .medium)
                    }
                    .frame(maxWidth: .infinity, minHeight: 34)
                    .foregroundStyle(selected ? BackplaneDesign.onAccent : BackplaneDesign.dim)
                    .background(selected ? BackplaneDesign.accent : BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
                    .overlay(
                        RoundedRectangle(cornerRadius: DRadius.control)
                            .strokeBorder(selected ? BackplaneDesign.accent : BackplaneDesign.line, lineWidth: 1)
                    )
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("demo.tab.\(item.rawValue)")
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(BackplaneDesign.panel)
        .dChromeCap()
    }

    private var threadContent: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    // Thread header
                    VStack(alignment: .leading, spacing: 4) {
                        Text(Tr.k("native.demo.thread.title"))
                            .dui(17, weight: .semibold)
                            .foregroundStyle(BackplaneDesign.text)
                        Text(verbatim: demoPaths)
                            .dmono(11)
                            .foregroundStyle(BackplaneDesign.dim)
                    }
                    .padding(.top, 4)

                    // User prompt bubble
                    HStack {
                        Spacer(minLength: 28)
                        Text(Tr.k("native.demo.thread.prompt"))
                            .dui(14)
                            .foregroundStyle(BackplaneDesign.text)
                            .padding(12)
                            .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.card))
                            .overlay(
                                RoundedRectangle(cornerRadius: DRadius.card)
                                    .strokeBorder(BackplaneDesign.line, lineWidth: 1)
                            )
                    }

                    // Expandable tool drawer
                    VStack(alignment: .leading, spacing: 0) {
                        Button {
                            withAnimation(.easeInOut(duration: 0.18)) { toolsExpanded.toggle() }
                        } label: {
                            HStack(spacing: 8) {
                                Image(systemName: toolsExpanded ? "chevron.down" : "chevron.right")
                                    .font(.system(size: 11, weight: .semibold))
                                    .foregroundStyle(BackplaneDesign.dim)
                                Circle()
                                    .fill(BackplaneDesign.ok)
                                    .frame(width: 7, height: 7)
                                Text(Tr.k("native.demo.tools.header"))
                                    .dmono(12, bold: true)
                                    .foregroundStyle(BackplaneDesign.text)
                                Spacer()
                                Text(verbatim: demoToolTags)
                                    .dmono(11)
                                    .foregroundStyle(BackplaneDesign.dim)
                                    .lineLimit(1)
                            }
                            .padding(.horizontal, 12)
                            .padding(.vertical, 10)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("demo.tools.toggle")

                        if toolsExpanded {
                            DLine()
                            VStack(alignment: .leading, spacing: 10) {
                                ForEach(demoTools) { item in
                                    VStack(alignment: .leading, spacing: 4) {
                                        HStack(spacing: 6) {
                                            Image(systemName: "checkmark.circle.fill")
                                                .font(.system(size: 12))
                                                .foregroundStyle(BackplaneDesign.ok)
                                            Text(verbatim: item.tool)
                                                .dmono(12, bold: true)
                                                .foregroundStyle(BackplaneDesign.accent)
                                            Spacer()
                                            Text(verbatim: item.target)
                                                .dmono(10)
                                                .foregroundStyle(BackplaneDesign.dim)
                                                .lineLimit(1)
                                        }
                                        Text(item.summary)
                                            .dui(13)
                                            .foregroundStyle(BackplaneDesign.text)
                                        Text(verbatim: item.detail)
                                            .dmono(11)
                                            .foregroundStyle(BackplaneDesign.dim)
                                            .padding(8)
                                            .frame(maxWidth: .infinity, alignment: .leading)
                                            .background(BackplaneDesign.view, in: RoundedRectangle(cornerRadius: 8))
                                    }
                                    if item.id != demoTools.last?.id {
                                        DLine()
                                    }
                                }
                            }
                            .padding(12)
                        }
                    }
                    .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.card)

                    // Agent markdown response
                    DataMarkdown(text: Tr.k("native.demo.thread.reply"))
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.card)

                    // Quick links to Board & 3D previews
                    HStack(spacing: 10) {
                        Button {
                            withAnimation(.easeInOut(duration: 0.16)) { tab = .board }
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "cpu")
                                Text(Tr.k("native.demo.tab.board"))
                            }
                            .dui(13, weight: .semibold)
                            .foregroundStyle(BackplaneDesign.accent)
                            .frame(maxWidth: .infinity, minHeight: 38)
                            .dbox(BackplaneDesign.line, fill: BackplaneDesign.raised, radius: DRadius.control)
                        }
                        .buttonStyle(.plain)

                        Button {
                            withAnimation(.easeInOut(duration: 0.16)) { tab = .model }
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "cube")
                                Text(Tr.k("native.demo.tab.model"))
                            }
                            .dui(13, weight: .semibold)
                            .foregroundStyle(BackplaneDesign.accent)
                            .frame(maxWidth: .infinity, minHeight: 38)
                            .dbox(BackplaneDesign.line, fill: BackplaneDesign.raised, radius: DRadius.control)
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(16)
            }

            DLine()
            HStack(spacing: 10) {
                Image(systemName: "lock.fill")
                    .font(.system(size: 12))
                    .foregroundStyle(BackplaneDesign.dim)
                Text(Tr.k("native.demo.readonly"))
                    .dui(12)
                    .foregroundStyle(BackplaneDesign.dim)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 4)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(BackplaneDesign.panel)
        }
    }
}

// MARK: - Interactive KiCad PCB Board Preview

private struct DemoBoardPreview: View {
    @State private var showFCu = true
    @State private var showBCu = true
    @State private var showSilk = true
    @State private var showOutline = true
    @State private var scale: CGFloat = 1.0
    @State private var offset: CGSize = .zero
    @State private var dragBase: CGSize = .zero

    var body: some View {
        VStack(spacing: 0) {
            // Layer toggle strip
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    layerChip("F.Cu", color: Color(red: 0.85, green: 0.25, blue: 0.25), active: $showFCu)
                    layerChip("B.Cu", color: Color(red: 0.24, green: 0.56, blue: 0.92), active: $showBCu)
                    layerChip("F.SilkS", color: Color(red: 0.90, green: 0.92, blue: 0.86), active: $showSilk)
                    layerChip("Edge.Cuts", color: Color(red: 0.92, green: 0.76, blue: 0.25), active: $showOutline)
                    Spacer(minLength: 8)
                    Button { scale = min(2.4, scale + 0.25) } label: {
                        Image(systemName: "plus.magnifyingglass")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(BackplaneDesign.text)
                            .frame(width: 30, height: 28)
                            .dbox(BackplaneDesign.line, fill: BackplaneDesign.raised, radius: 8)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Tr.k("native.demo.zoom.in"))

                    Button { scale = max(0.75, scale - 0.25) } label: {
                        Image(systemName: "minus.magnifyingglass")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(BackplaneDesign.text)
                            .frame(width: 30, height: 28)
                            .dbox(BackplaneDesign.line, fill: BackplaneDesign.raised, radius: 8)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Tr.k("native.demo.zoom.out"))

                    Button {
                        withAnimation(.easeOut(duration: 0.2)) {
                            scale = 1.0
                            offset = .zero
                            dragBase = .zero
                        }
                    } label: {
                        Text(Tr.k("native.demo.model.reset"))
                            .dmono(11)
                            .foregroundStyle(BackplaneDesign.dim)
                            .padding(.horizontal, 8)
                            .frame(height: 28)
                            .dbox(BackplaneDesign.line, fill: BackplaneDesign.raised, radius: 8)
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
            }
            .background(BackplaneDesign.panel)
            .dChromeCap()

            DLine()

            // PCB Canvas
            GeometryReader { _ in
                Canvas { ctx, size in
                    // Board coordinates: 52 x 34 mm
                    let pad: CGFloat = 24
                    let fit = min((size.width - pad * 2) / 52.0, (size.height - pad * 2) / 34.0) * scale
                    let bw = 52.0 * fit
                    let bh = 34.0 * fit
                    let ox = (size.width - bw) / 2.0 + offset.width
                    let oy = (size.height - bh) / 2.0 + offset.height

                    func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
                        CGPoint(x: ox + x * fit, y: oy + y * fit)
                    }
                    func rect(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat) -> CGRect {
                        CGRect(x: ox + x * fit, y: oy + y * fit, width: w * fit, height: h * fit)
                    }

                    // Background grid
                    let gridStep = 4.0 * fit
                    if gridStep > 8 {
                        var grid = Path()
                        var gx = ox.truncatingRemainder(dividingBy: gridStep)
                        while gx < size.width {
                            grid.move(to: CGPoint(x: gx, y: 0))
                            grid.addLine(to: CGPoint(x: gx, y: size.height))
                            gx += gridStep
                        }
                        var gy = oy.truncatingRemainder(dividingBy: gridStep)
                        while gy < size.height {
                            grid.move(to: CGPoint(x: 0, y: gy))
                            grid.addLine(to: CGPoint(x: size.width, y: gy))
                            gy += gridStep
                        }
                        ctx.stroke(grid, with: .color(Color.white.opacity(0.05)), lineWidth: 0.7)
                    }

                    // PCB solder mask body
                    let boardPath = Path(roundedRect: rect(0, 0, 52, 34), cornerRadius: 2.2 * fit)
                    ctx.fill(boardPath, with: .color(Color(red: 0.07, green: 0.21, blue: 0.14)))

                    // Mounting holes (M2.5)
                    let holes: [(CGFloat, CGFloat)] = [(3.5, 3.5), (48.5, 3.5), (3.5, 30.5), (48.5, 30.5)]
                    for (hx, hy) in holes {
                        let ring = Path(ellipseIn: rect(hx - 2.1, hy - 2.1, 4.2, 4.2))
                        ctx.fill(ring, with: .color(Color(red: 0.84, green: 0.71, blue: 0.34)))
                        let drill = Path(ellipseIn: rect(hx - 1.25, hy - 1.25, 2.5, 2.5))
                        ctx.fill(drill, with: .color(Color(red: 0.05, green: 0.06, blue: 0.08)))
                    }

                    // B.Cu traces (blue)
                    if showBCu {
                        let bColor = Color(red: 0.24, green: 0.56, blue: 0.92)
                        var bTraces = Path()
                        // 3V3 power bus from U3 to U1 and U2
                        bTraces.move(to: pt(14.5, 25.5))
                        bTraces.addLine(to: pt(24.0, 25.5))
                        bTraces.addLine(to: pt(24.0, 19.0))
                        bTraces.move(to: pt(24.0, 25.5))
                        bTraces.addLine(to: pt(39.5, 25.5))
                        bTraces.addLine(to: pt(39.5, 22.0))
                        ctx.stroke(bTraces, with: .color(bColor.opacity(0.85)), style: StrokeStyle(lineWidth: max(1.5, 0.55 * fit), lineCap: .round, lineJoin: .round))
                    }

                    // F.Cu traces (red) & pads
                    if showFCu {
                        let fColor = Color(red: 0.86, green: 0.26, blue: 0.24)
                        var fTraces = Path()
                        // USB-C D+/D- to ESP32-S3
                        fTraces.move(to: pt(7.5, 16.0))
                        fTraces.addLine(to: pt(15.0, 16.0))
                        fTraces.move(to: pt(7.5, 18.0))
                        fTraces.addLine(to: pt(15.0, 18.0))
                        // VBUS to LDO U3
                        fTraces.move(to: pt(7.5, 20.0))
                        fTraces.addLine(to: pt(11.0, 20.0))
                        fTraces.addLine(to: pt(11.0, 25.5))
                        // I2C_SDA / I2C_SCL from U1 to R3/R4 and U2
                        fTraces.move(to: pt(31.0, 19.5))
                        fTraces.addLine(to: pt(36.2, 19.5))
                        fTraces.addLine(to: pt(39.5, 20.8))
                        fTraces.move(to: pt(31.0, 21.5))
                        fTraces.addLine(to: pt(36.2, 21.5))
                        fTraces.addLine(to: pt(39.5, 22.8))
                        ctx.stroke(fTraces, with: .color(fColor.opacity(0.9)), style: StrokeStyle(lineWidth: max(1.4, 0.42 * fit), lineCap: .round, lineJoin: .round))

                        // Vias
                        let vias: [(CGFloat, CGFloat)] = [(14.5, 25.5), (24.0, 19.0), (39.5, 25.5), (34.0, 16.0)]
                        for (vx, vy) in vias {
                            ctx.fill(Path(ellipseIn: rect(vx - 0.65, vy - 0.65, 1.3, 1.3)), with: .color(Color(red: 0.88, green: 0.74, blue: 0.36)))
                            ctx.fill(Path(ellipseIn: rect(vx - 0.3, vy - 0.3, 0.6, 0.6)), with: .color(Color(red: 0.05, green: 0.06, blue: 0.08)))
                        }
                    }

                    // Components (packages + gold ENIG pads)
                    let gold = Color(red: 0.88, green: 0.74, blue: 0.36)
                    let pkgFill = Color(red: 0.14, green: 0.16, blue: 0.20)

                    // J1 USB-C connector
                    ctx.fill(Path(roundedRect: rect(0.5, 12.5, 7.5, 9.0), cornerRadius: 0.7 * fit), with: .color(Color(red: 0.56, green: 0.60, blue: 0.66)))
                    // U1 ESP32-S3-WROOM module
                    ctx.fill(Path(roundedRect: rect(15.0, 7.5, 16.0, 15.0), cornerRadius: 0.6 * fit), with: .color(Color(red: 0.46, green: 0.50, blue: 0.56)))
                    ctx.fill(Path(rect(15.0, 7.5, 16.0, 4.2)), with: .color(Color(red: 0.12, green: 0.14, blue: 0.17)))
                    for i in 0..<7 {
                        let py = 12.6 + CGFloat(i) * 1.4
                        ctx.fill(Path(rect(14.3, py, 1.0, 0.75)), with: .color(gold))
                        ctx.fill(Path(rect(30.7, py, 1.0, 0.75)), with: .color(gold))
                    }
                    // U2 BME280 sensor
                    ctx.fill(Path(roundedRect: rect(38.0, 19.5, 4.2, 4.2), cornerRadius: 0.4 * fit), with: .color(Color(red: 0.62, green: 0.65, blue: 0.70)))
                    ctx.fill(Path(ellipseIn: rect(39.6, 21.1, 1.0, 1.0)), with: .color(Color(red: 0.12, green: 0.14, blue: 0.17)))
                    // U3 LDO AP2112K
                    ctx.fill(Path(roundedRect: rect(9.5, 23.8, 3.6, 3.2), cornerRadius: 0.3 * fit), with: .color(pkgFill))
                    ctx.fill(Path(rect(9.0, 24.4, 0.7, 2.0)), with: .color(gold))
                    ctx.fill(Path(rect(12.9, 24.4, 0.7, 2.0)), with: .color(gold))
                    // R3, R4 I2C pull-ups & C1, C2 decoupling
                    let passives: [(CGFloat, CGFloat)] = [(35.3, 18.8), (35.3, 21.0), (13.8, 27.5), (38.8, 16.6)]
                    for (px, py) in passives {
                        ctx.fill(Path(rect(px, py, 1.8, 1.0)), with: .color(pkgFill))
                        ctx.fill(Path(rect(px - 0.35, py, 0.45, 1.0)), with: .color(gold))
                        ctx.fill(Path(rect(px + 1.7, py, 0.45, 1.0)), with: .color(gold))
                    }

                    // Silkscreen labels
                    if showSilk {
                        let silk = Color(red: 0.92, green: 0.94, blue: 0.88)
                        let labels: [(String, CGFloat, CGFloat)] = [
                            ("J1 USB-C", 4.2, 10.8),
                            ("U1 ESP32-S3", 23.0, 5.8),
                            ("U2 BME280", 40.1, 15.0),
                            ("U3 LDO", 11.3, 29.8),
                            ("R3/R4", 36.2, 23.8),
                        ]
                        for (text, lx, ly) in labels {
                            let resolved = ctx.resolve(
                                Text(verbatim: text)
                                    .font(.system(size: max(8, 2.1 * fit), weight: .semibold, design: .monospaced))
                                    .foregroundStyle(silk)
                            )
                            ctx.draw(resolved, at: pt(lx, ly))
                        }
                    }

                    // Edge.Cuts outline
                    if showOutline {
                        ctx.stroke(boardPath, with: .color(Color(red: 0.92, green: 0.76, blue: 0.25)), lineWidth: max(1.4, 0.35 * fit))
                    }
                }
                .background(Color(red: 0.05, green: 0.06, blue: 0.08))
                .gesture(
                    DragGesture()
                        .onChanged { v in
                            offset = CGSize(width: dragBase.width + v.translation.width, height: dragBase.height + v.translation.height)
                        }
                        .onEnded { _ in dragBase = offset }
                )
            }

            DLine()
            VStack(alignment: .leading, spacing: 2) {
                Text(Tr.k("native.demo.board.meta"))
                    .dmono(12, bold: true)
                    .foregroundStyle(BackplaneDesign.text)
                Text(Tr.k("native.demo.board.hint"))
                    .dui(12)
                    .foregroundStyle(BackplaneDesign.dim)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(BackplaneDesign.panel)
        }
    }

    private func layerChip(_ name: String, color: Color, active: Binding<Bool>) -> some View {
        Button { active.wrappedValue.toggle() } label: {
            HStack(spacing: 5) {
                Circle()
                    .fill(active.wrappedValue ? color : BackplaneDesign.faint)
                    .frame(width: 7, height: 7)
                Text(verbatim: name)
                    .dmono(11, bold: active.wrappedValue)
                    .foregroundStyle(active.wrappedValue ? BackplaneDesign.text : BackplaneDesign.dim)
            }
            .padding(.horizontal, 9)
            .frame(height: 28)
            .dbox(active.wrappedValue ? color.opacity(0.6) : BackplaneDesign.line, fill: active.wrappedValue ? BackplaneDesign.raised : BackplaneDesign.view, radius: 8)
        }
        .buttonStyle(.plain)
    }
}

// MARK: - Interactive 3D STEP / SolidCraft Enclosure Preview

private struct DemoVec3 {
    var x: Double
    var y: Double
    var z: Double
}

private struct DemoBoxSpec {
    let min: DemoVec3
    let max: DemoVec3
    let baseColor: (Double, Double, Double)
    let alpha: Double
}

private struct DemoModelPreview: View {
    private static let stepFile = "mech/enclosure.step"
    @State private var yaw: Double = -0.62
    @State private var pitch: Double = 0.48
    @State private var dragStartYaw: Double = -0.62
    @State private var dragStartPitch: Double = 0.48
    @State private var wireframe = false

    private static let boxes: [DemoBoxSpec] = [
        // Anodized aluminum enclosure base shell (52 x 34 x 14 mm scaled around origin)
        DemoBoxSpec(min: DemoVec3(x: -26, y: -17, z: -7), max: DemoVec3(x: 26, y: 17, z: 1.5), baseColor: (0.48, 0.54, 0.62), alpha: 0.92),
        // Upper chamfered lid rim (translucent so internal PCB is visible)
        DemoBoxSpec(min: DemoVec3(x: -25.2, y: -16.2, z: 1.5), max: DemoVec3(x: 25.2, y: 16.2, z: 7.0), baseColor: (0.58, 0.64, 0.72), alpha: 0.34),
        // Internal 4-layer green PCB
        DemoBoxSpec(min: DemoVec3(x: -23.5, y: -14.5, z: -2.5), max: DemoVec3(x: 23.5, y: 14.5, z: -0.9), baseColor: (0.12, 0.45, 0.28), alpha: 0.96),
        // ESP32-S3 RF shield can
        DemoBoxSpec(min: DemoVec3(x: -9.5, y: -7.5, z: -0.9), max: DemoVec3(x: 6.5, y: 7.5, z: 2.3), baseColor: (0.76, 0.80, 0.85), alpha: 0.98),
        // USB-C receptacle protruding to cutout
        DemoBoxSpec(min: DemoVec3(x: -26.2, y: -4.5, z: -0.9), max: DemoVec3(x: -18.5, y: 4.5, z: 2.3), baseColor: (0.68, 0.72, 0.77), alpha: 0.98),
        // BME280 sensor package
        DemoBoxSpec(min: DemoVec3(x: 13.5, y: 2.0, z: -0.9), max: DemoVec3(x: 18.0, y: 6.5, z: 0.9), baseColor: (0.85, 0.72, 0.35), alpha: 0.98),
    ]

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button { wireframe = false } label: {
                    Text(Tr.k("native.demo.model.shaded"))
                        .dmono(11, bold: !wireframe)
                        .foregroundStyle(!wireframe ? BackplaneDesign.onAccent : BackplaneDesign.dim)
                        .padding(.horizontal, 10)
                        .frame(height: 28)
                        .background(!wireframe ? BackplaneDesign.accent : BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: 8))
                }
                .buttonStyle(.plain)

                Button { wireframe = true } label: {
                    Text(Tr.k("native.demo.model.wireframe"))
                        .dmono(11, bold: wireframe)
                        .foregroundStyle(wireframe ? BackplaneDesign.onAccent : BackplaneDesign.dim)
                        .padding(.horizontal, 10)
                        .frame(height: 28)
                        .background(wireframe ? BackplaneDesign.accent : BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: 8))
                }
                .buttonStyle(.plain)

                Spacer()

                Text(verbatim: Self.stepFile)
                    .dmono(11)
                    .foregroundStyle(BackplaneDesign.dim)
                    .lineLimit(1)

                Button {
                    withAnimation(.easeOut(duration: 0.25)) {
                        yaw = -0.62
                        pitch = 0.48
                        dragStartYaw = yaw
                        dragStartPitch = pitch
                    }
                } label: {
                    Text(Tr.k("native.demo.model.reset"))
                        .dmono(11)
                        .foregroundStyle(BackplaneDesign.dim)
                        .padding(.horizontal, 8)
                        .frame(height: 28)
                        .dbox(BackplaneDesign.line, fill: BackplaneDesign.raised, radius: 8)
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(BackplaneDesign.panel)
            .dChromeCap()

            DLine()

            Canvas { ctx, size in
                let scale = min(size.width, size.height) / 76.0
                let cx = size.width / 2.0
                let cy = size.height / 2.0
                let cyaw = cos(yaw), syaw = sin(yaw)
                let cpitch = cos(pitch), spitch = sin(pitch)

                func rotate(_ v: DemoVec3) -> DemoVec3 {
                    let x1 = v.x * cyaw - v.y * syaw
                    let y1 = v.x * syaw + v.y * cyaw
                    let z1 = v.z
                    let y2 = y1 * cpitch - z1 * spitch
                    let z2 = y1 * spitch + z1 * cpitch
                    return DemoVec3(x: x1, y: y2, z: z2)
                }

                func project(_ v: DemoVec3) -> CGPoint {
                    let persp = 1.0 / (1.0 - v.y / 240.0)
                    return CGPoint(x: cx + v.x * scale * persp, y: cy - v.z * scale * persp)
                }

                struct FaceDraw {
                    let depth: Double
                    let points: [CGPoint]
                    let fill: Color
                    let stroke: Color
                }

                var faces: [FaceDraw] = []
                let faceIndices: [[Int]] = [
                    [0, 1, 2, 3], // bottom
                    [4, 5, 6, 7], // top
                    [0, 1, 5, 4], // front
                    [2, 3, 7, 6], // back
                    [1, 2, 6, 5], // right
                    [3, 0, 4, 7], // left
                ]
                let light = DemoVec3(x: 0.45, y: -0.55, z: 0.70)

                for box in Self.boxes {
                    let corners: [DemoVec3] = [
                        DemoVec3(x: box.min.x, y: box.min.y, z: box.min.z),
                        DemoVec3(x: box.max.x, y: box.min.y, z: box.min.z),
                        DemoVec3(x: box.max.x, y: box.max.y, z: box.min.z),
                        DemoVec3(x: box.min.x, y: box.max.y, z: box.min.z),
                        DemoVec3(x: box.min.x, y: box.min.y, z: box.max.z),
                        DemoVec3(x: box.max.x, y: box.min.y, z: box.max.z),
                        DemoVec3(x: box.max.x, y: box.max.y, z: box.max.z),
                        DemoVec3(x: box.min.x, y: box.max.y, z: box.max.z),
                    ].map(rotate)

                    for idx in faceIndices {
                        let p0 = corners[idx[0]], p1 = corners[idx[1]], p2 = corners[idx[2]], p3 = corners[idx[3]]
                        let depth = (p0.y + p1.y + p2.y + p3.y) / 4.0
                        let ux = p1.x - p0.x, uy = p1.y - p0.y, uz = p1.z - p0.z
                        let vx = p2.x - p0.x, vy = p2.y - p0.y, vz = p2.z - p0.z
                        let nx = uy * vz - uz * vy
                        let ny = uz * vx - ux * vz
                        let nz = ux * vy - uy * vx
                        let nlen = max(1e-6, sqrt(nx * nx + ny * ny + nz * nz))
                        let ndotl = abs((nx * light.x + ny * light.y + nz * light.z) / nlen)
                        let shade = 0.48 + 0.52 * ndotl
                        let fill = Color(
                            red: min(1.0, box.baseColor.0 * shade),
                            green: min(1.0, box.baseColor.1 * shade),
                            blue: min(1.0, box.baseColor.2 * shade),
                            opacity: wireframe ? 0.06 : box.alpha
                        )
                        let stroke = Color(
                            red: min(1.0, box.baseColor.0 + 0.22),
                            green: min(1.0, box.baseColor.1 + 0.22),
                            blue: min(1.0, box.baseColor.2 + 0.22),
                            opacity: wireframe ? 0.92 : 0.45
                        )
                        faces.append(FaceDraw(depth: depth, points: [p0, p1, p2, p3].map(project), fill: fill, stroke: stroke))
                    }
                }

                for face in faces.sorted(by: { $0.depth > $1.depth }) {
                    var path = Path()
                    path.addLines(face.points)
                    path.closeSubpath()
                    ctx.fill(path, with: .color(face.fill))
                    ctx.stroke(path, with: .color(face.stroke), lineWidth: wireframe ? 1.2 : 0.8)
                }

                // Orientation axis triad in bottom-left
                let triadOrigin = CGPoint(x: 34, y: size.height - 34)
                let axes: [(DemoVec3, Color, String)] = [
                    (DemoVec3(x: 18, y: 0, z: 0), Color(red: 0.92, green: 0.34, blue: 0.34), "X"),
                    (DemoVec3(x: 0, y: 18, z: 0), Color(red: 0.34, green: 0.82, blue: 0.48), "Y"),
                    (DemoVec3(x: 0, y: 0, z: 18), Color(red: 0.36, green: 0.64, blue: 0.98), "Z"),
                ]
                for (vec, color, name) in axes {
                    let r = rotate(vec)
                    let end = CGPoint(x: triadOrigin.x + r.x, y: triadOrigin.y - r.z)
                    var line = Path()
                    line.move(to: triadOrigin)
                    line.addLine(to: end)
                    ctx.stroke(line, with: .color(color), lineWidth: 1.6)
                    let lbl = ctx.resolve(Text(verbatim: name).font(.system(size: 9, weight: .bold, design: .monospaced)).foregroundStyle(color))
                    ctx.draw(lbl, at: CGPoint(x: end.x + (r.x >= 0 ? 6 : -6), y: end.y - (r.z >= 0 ? 4 : -4)))
                }
            }
            .background(Color(red: 0.06, green: 0.07, blue: 0.09))
            .gesture(
                DragGesture()
                    .onChanged { v in
                        yaw = dragStartYaw + Double(v.translation.width) * 0.012
                        pitch = max(-1.2, min(1.2, dragStartPitch + Double(v.translation.height) * 0.012))
                    }
                    .onEnded { _ in
                        dragStartYaw = yaw
                        dragStartPitch = pitch
                    }
            )

            DLine()
            VStack(alignment: .leading, spacing: 2) {
                Text(Tr.k("native.demo.model.meta"))
                    .dmono(12, bold: true)
                    .foregroundStyle(BackplaneDesign.text)
                Text(Tr.k("native.demo.model.hint"))
                    .dui(12)
                    .foregroundStyle(BackplaneDesign.dim)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(BackplaneDesign.panel)
        }
    }
}
