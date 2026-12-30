import SwiftUI

// The BOM and Checks panels beside the phone's board and schematic (docs/MANAGEMENT.md, feature `mgmt`), opened from the strip under the drawing
// (DataMgmtHost). Everything comes from the hub's `mgmt.*` info (DataClient.mgmt); the rules are the hub's, the app only lays rows out, as
// Android's DataMgmt.kt does. The words are the desktop's and Android's catalog keys. Row logic: MgmtLogic.swift.

private func mgmtTone(_ name: String) -> Color {
    switch name { case "ok": BackplaneDesign.ok; case "warn": BackplaneDesign.warn; case "bad": BackplaneDesign.bad; case "faint": BackplaneDesign.faint; case "accent": BackplaneDesign.accent; default: BackplaneDesign.dim }
}
private func mStr(_ o: [String: Any]?, _ k: String) -> String { o?[k] as? String ?? "" }
private func mInt(_ o: [String: Any]?, _ k: String, _ d: Int = 0) -> Int { (o?[k] as? NSNumber)?.intValue ?? d }
private func mNum(_ o: [String: Any]?, _ k: String) -> Double? { (o?[k] as? NSNumber)?.doubleValue }
private func mFlag(_ o: [String: Any]?, _ k: String) -> Bool { o?[k] as? Bool ?? false }
private func mObjs(_ v: Any?) -> [[String: Any]] { v as? [[String: Any]] ?? [] }
private func mStrs(_ v: Any?) -> [String] { (v as? [Any])?.compactMap { $0 as? String } ?? [] }

/// A small word in a ring ("Live", "DNP").
private struct MgmtPill: View {
    let text: String; let color: Color; var line: Color? = nil
    var body: some View { Text(text).dmono(10).foregroundStyle(color).padding(.horizontal, 7).padding(.vertical, 1).overlay(Capsule().strokeBorder(line ?? color, lineWidth: 1)) }
}

/// The strip under the board or schematic (the desktop's strip under the pane): a tab for each panel the hub has and this app draws (BOM, Checks,
/// Plan), with the hub's badge; the open panel fills the available height, leaving the strip accessible.
/// `project`: what the panels are of; `home`: the viewer's project, a change of which closes the panel; `thread`: where a finding's fix is sent.
typealias DesignLocate = (String, DesignFocus, String) -> Void

struct DataMgmtStrip: View {
    @Bindable var client: DataClient
    let project: String
    var home: String = ""
    let thread: String
    @Binding var open: String
    let locate: DesignLocate

    private struct Tab: Identifiable, Equatable { var id: String; var label: String }

    private func badge(_ id: String) -> (n: Int, tone: String) { client.mgmtRaw(id).map { PlanFloorplannerLogic.decodeBadge(from: $0) } ?? (0, "warn") }
    /// Plan shows once there is a plan (or it is open), as before; BOM and Checks whenever the hub lists them.
    private func hasPlan() -> Bool {
        guard let o = client.mgmtObject("plan") else { return false }
        if let l = o["items"] as? [Any], !l.isEmpty { return true }
        if let l = o["groups"] as? [Any], !l.isEmpty { return true }
        if let l = o["plan"] as? [String: Any], !l.isEmpty { return true }
        return badge("plan").n > 0
    }
    private func tabs() -> [Tab] {
        let d = client.mgmtDigest
        guard !d.isEmpty, let raw = client.mgmt["mgmt.state.\(d)"], let o = (try? JSONSerialization.jsonObject(with: raw)) as? [String: Any] else { return [] }
        return mObjs(o["panels"]).compactMap { p in
            let id = mStr(p, "id")
            guard Mgmt.drawn.contains(id), id != "plan" || open == "plan" || hasPlan() else { return nil }
            return Tab(id: id, label: mStr(p, "label"))
        }
    }

    var body: some View {
        let _ = client.mgmtRev
        let tabs = tabs()
        VStack(spacing: 0) {
            if !tabs.isEmpty {
                if open == "plan" {
                    DLine()
                    DataPlanFloorplannerView(client: client, fallbackProject: project).id(project)
                        .frame(maxWidth: .infinity, maxHeight: .infinity).background(BackplaneDesign.background)
                } else if !open.isEmpty {
                    DLine()
                    DataMgmtPanel(client: client, id: open, thread: thread, locate: locate)
                }
                DLine()
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 0) {
                        ForEach(tabs) { t in
                            let on = open == t.id; let b = badge(t.id)
                            Button { open = on ? "" : t.id } label: {
                                HStack(spacing: 6) {
                                    Text(t.label.isEmpty ? t.id.uppercased() : Tr.t(t.label)).dui(14, weight: on ? .semibold : .regular).foregroundStyle(on ? BackplaneDesign.text : BackplaneDesign.dim)
                                    if b.n > 0 {
                                        let c = b.tone == "bad" ? BackplaneDesign.bad : BackplaneDesign.warn
                                        Text(Mgmt.badge(b.n)).dmono(10, bold: true).foregroundStyle(c).padding(.horizontal, 5).padding(.vertical, 2).background(c.opacity(0.12), in: Capsule())
                                    }
                                }
                                .padding(.horizontal, 14).frame(minHeight: 44).background(on ? BackplaneDesign.background : BackplaneDesign.panel).contentShape(Rectangle())
                            }
                            .buttonStyle(.plain).accessibilityIdentifier("mgmt.tab.\(t.id)")
                        }
                        if !open.isEmpty {
                            Button { open = "" } label: { Image(systemName: "xmark").font(.system(size: 13, weight: .semibold)).foregroundStyle(BackplaneDesign.dim).frame(width: 44, height: 44).contentShape(Rectangle()) }
                                .buttonStyle(.plain).accessibilityLabel(Tr.k("common.close")).accessibilityIdentifier("mgmt.close")
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading).background(BackplaneDesign.panel)
            }
        }
        .task(id: "\(project)|\(client.conn == .online)") {
            if !project.isEmpty && client.conn == .online && client.has("mgmt") { await client.mgmtWatch(project) }
        }
        .onChange(of: home) { _, _ in open = "" }
    }
}

/// The open panel: BOM or Checks. `thread`: where "Fix with agent" sends the finding.
struct DataMgmtPanel: View {
    @Bindable var client: DataClient
    let id: String
    let thread: String
    let locate: DesignLocate
    var body: some View {
        let _ = client.mgmtRev
        Group {
            if id == "bom" { DataBomPanel(client: client, locate: locate) } else { DataChecksPanel(client: client, thread: thread, locate: locate) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(BackplaneDesign.background)
        .accessibilityElement(children: .contain).accessibilityIdentifier("mgmt.panel.\(id)")
    }
}

private struct BomLine: Identifiable, Equatable {
    var id: String; var refs: [String]; var value: String; var footprint: String; var mpn: String; var fab: String; var dnp: Bool; var qty: Int
    var stock: Mgmt.Stock?; var price: Double?; var cls: String
    init(_ o: [String: Any]) {
        id = mStr(o, "id"); refs = mStrs(o["refs"]); value = mStr(o, "value"); footprint = mStr(o, "footprint"); mpn = mStr(o, "mpn"); fab = mStr(o, "fab")
        dnp = mFlag(o, "dnp"); qty = mInt(o, "qty")
        let st = o["stock"] as? [String: Any]
        stock = Mgmt.stock(status: mStr(st, "status"), count: mInt(st, "stock", -1)); price = mNum(st, "price"); cls = mStr(st, "class")
    }
}

// MARK: BOM: two-line rows (references and stock; quantity, value, package, MPN, price, class); a tap picks a line, Edit writes its MPN or DNP
private struct DataBomPanel: View {
    @Bindable var client: DataClient
    let locate: DesignLocate
    @Environment(\.verticalSizeClass) private var verticalSize
    @State private var shortages = false
    @State private var q = ""
    @State private var editing: BomLine?
    @State private var sel = ""

    private func stockText(_ s: Mgmt.Stock) -> String { s.kind == "out" ? Tr.gpui_mgmt_bom_stock_out(n: s.n) : s.kind == "low" ? Tr.gpui_mgmt_bom_stock_low(n: s.n) : s.n }

    var body: some View {
        if let d = client.mgmtObject("bom") {
            let lines = mObjs(d["lines"]).map(BomLine.init)
            let shown = lines.filter { (!shortages || (!$0.dnp && ["low", "out"].contains($0.stock?.kind ?? ""))) && Mgmt.matches(q, refs: $0.refs, value: $0.value, footprint: $0.footprint, mpn: $0.mpn, fab: $0.fab, dnp: $0.dnp) }
            let started = lines.contains { !$0.mpn.isEmpty || !$0.fab.isEmpty }
            VStack(alignment: .leading, spacing: 0) {
                if let ed = editing { ScrollView { DataBomEdit(client: client, line: ed) { editing = nil }.id(ed.id) } }
                else {
                    HStack {
                        TextField(Tr.k("gpui.mgmt.filter"), text: $q).dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled()
                            .padding(.horizontal, 10).frame(minHeight: 44).dbox().accessibilityIdentifier("mgmt.bom.filter")
                        Button { shortages.toggle() } label: {
                            Image(systemName: shortages ? "exclamationmark.triangle.fill" : "exclamationmark.triangle").frame(width: 44, height: 44)
                        }.accessibilityLabel(Tr.k("gpui.mgmt.bom.stock")).accessibilityAddTraits(shortages ? .isSelected : [])
                    }.padding(.horizontal, 12).padding(.bottom, 6)
                }
                DLine()
                if editing == nil { ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        // what it holds, where from, the cost a board
                        ScrollView(.horizontal, showsIndicators: false) { HStack(spacing: 8) {
                            Text(Tr.gpui_mgmt_bom_summary(parts: mInt(d, "parts"), lines: lines.count)).dmono(11).foregroundStyle(BackplaneDesign.dim)
                            let live = mStr(d, "source") == "kicad"
                            MgmtPill(text: Tr.k(live ? "history.live" : "gpui.mgmt.bom.saved.state"), color: live ? BackplaneDesign.accent : BackplaneDesign.dim, line: live ? BackplaneDesign.accent : BackplaneDesign.line)
                            let priced = mInt(d, "priced"); let looked = mInt(d, "lookups")
                            if priced > 0 && mInt(d, "checking") == 0, let cost = mNum(d, "cost") {
                                Text(priced < looked ? Tr.gpui_mgmt_bom_cost_least(cost: Mgmt.money(cost)) : Tr.gpui_mgmt_bom_cost(cost: Mgmt.money(cost))).dmono(11).foregroundStyle(BackplaneDesign.dim)
                            }
                            if mFlag(d, "paused") { Text(Tr.k("gpui.mgmt.bom.paused")).dmono(11).foregroundStyle(BackplaneDesign.faint) }
                            Spacer(minLength: 0)
                        }.lineLimit(1).padding(.horizontal, 12).padding(.vertical, 6) }
                        // where stock and prices come from (the hub's words)
                        let stockNote = mStr(d, "stock_note")
                        if !stockNote.isEmpty {
                            Text(Tr.t(stockNote)).dui(12).foregroundStyle(BackplaneDesign.faint).fixedSize(horizontal: false, vertical: true).padding(.horizontal, 12).padding(.bottom, 4)
                        }
                        DLine()
                        if lines.isEmpty { note(Tr.k("gpui.mgmt.bom.noparts")) } else if shown.isEmpty { note(Tr.k("gpui.mgmt.bom.nomatch")) }
                        ForEach(shown) { l in
                            row(l, started: started)
                            DLine()
                        }
                    }
                }.scrollDismissesKeyboard(.immediately).accessibilityIdentifier("mgmt.bom.rows") }
            }
            // another board's BOM: no row of the last one stays picked or open
            .onChange(of: client.mgmtDigest) { _, _ in sel = ""; editing = nil }
        } else {
            Text(Tr.k("gpui.mgmt.bom.reading")).dui(13).foregroundStyle(BackplaneDesign.dim).padding(12).frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func note(_ s: String) -> some View { Text(s).dui(13).foregroundStyle(BackplaneDesign.dim).padding(12).frame(maxWidth: .infinity, alignment: .leading) }

    private func row(_ l: BomLine, started: Bool) -> some View {
        let faint = l.dnp ? BackplaneDesign.faint : BackplaneDesign.text
        let desc = ["\(l.qty)×", l.value, Mgmt.pkg(l.footprint)].filter { !$0.isEmpty }.joined(separator: " · ")
        return VStack(alignment: .leading, spacing: 0) {
            Button { sel = sel == l.id ? "" : l.id } label: {
                let compact = verticalSize == .compact
                let layout = compact ? AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 16))
                                     : AnyLayout(VStackLayout(alignment: .leading, spacing: 5))
                layout {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(Mgmt.refsFit(l.refs, max: 22)).dmono(14, bold: true).foregroundStyle(faint)
                        if !compact { Spacer(minLength: 0) }
                        if l.dnp { MgmtPill(text: Tr.k("gpui.mgmt.bom.dnp"), color: BackplaneDesign.faint) }
                        else if let s = l.stock {
                            Text(Tr.k("gpui.mgmt.bom.stock") + " " + stockText(s)).dmono(12).foregroundStyle(mgmtTone(s.tone))
                        }
                    }
                    Text(desc).dui(14).foregroundStyle(BackplaneDesign.dim)
                    if compact { Spacer(minLength: 0) }
                    if !l.mpn.isEmpty { Text(l.mpn).dmono(13).foregroundStyle(faint) }
                    else if !l.dnp { Text(Tr.k("gpui.mgmt.bom.nompn")).dmono(12).foregroundStyle(started ? BackplaneDesign.warn : BackplaneDesign.dim) }
                    if !l.dnp {
                        let price = [l.fab, l.price.map(Mgmt.money) ?? "", Tr.t(l.cls)].filter { !$0.isEmpty }.joined(separator: " · ")
                        if !price.isEmpty { Text(price).dmono(12).foregroundStyle(BackplaneDesign.dim) }
                    }
                }.multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, compact ? 6 : 12).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
            }.buttonStyle(.plain).accessibilityIdentifier("mgmt.bom.row.\(l.id)")
            if sel == l.id {
                Text(l.footprint).dmono(12).textSelection(.enabled)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack {
                        Button(Tr.k("queue.edit")) { editing = l }.buttonStyle(DButton(compact: true)).accessibilityIdentifier("mgmt.bom.row.edit")
                        ForEach(l.refs, id: \.self) { ref in
                            Button { locate("", DesignFocus(value: ref), "") } label: {
                                Label(ref, systemImage: "scope").dmono(13).padding(.horizontal, 8).frame(minHeight: 44)
                            }
                        }
                    }
                }
            }
        }.padding(.horizontal, 12).background(sel == l.id ? BackplaneDesign.panel : BackplaneDesign.background)
            .contextMenu { Button { editing = l } label: { Label(Tr.k("queue.edit"), systemImage: "pencil") } }
    }
}

/// A line's MPN and DNP, written as the person's own edit (the same call as the desktop's): into the open KiCad, else the saved schematic.
private struct DataBomEdit: View {
    @Bindable var client: DataClient
    let line: BomLine
    let close: () -> Void
    @State private var saved: Mgmt.BomValues?
    private var baseline: Mgmt.BomValues { saved ?? .init(mpn: line.mpn, dnp: line.dnp) }
    @State private var mpn = ""
    @State private var said = ""
    @State private var last: (field: String, was: String)?
    @State private var busy = false

    private func write(_ field: String, _ value: String, undo: Bool = false) {
        let submitted = mpn
        busy = true; said = Tr.k("gpui.mgmt.bom.writing")
        Task {
            do {
                let r = try await client.bomEdit(refs: line.refs, field: field, value: value)
                let changed = mInt(r, "changed")
                var next = baseline
                next.accepted(field, value: mStr(r, "value"))
                if field == "mpn", mpn == submitted, !undo || submitted == baseline.mpn { mpn = next.mpn }
                saved = next
                last = undo || changed == 0 ? nil : (mStr(r, "field"), mStr(r, "was"))
                said = Tr.k(Mgmt.editSaid(undo: undo, changed: changed, via: mStr(r, "via"), undoIn: mStr(r, "undo")))
            } catch { said = Tr.t(error.localizedDescription) }
            busy = false
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(Mgmt.refsFit(line.refs, max: 28)).dmono(13, bold: true).foregroundStyle(BackplaneDesign.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                Button(action: close) { Image(systemName: "xmark").font(.system(size: 13, weight: .semibold)).foregroundStyle(BackplaneDesign.dim).frame(width: 36, height: 36).contentShape(Rectangle()) }
                    .buttonStyle(.plain).accessibilityLabel(Tr.k("common.close")).accessibilityIdentifier("mgmt.bom.edit.close")
            }
            Text([line.value, Mgmt.pkg(line.footprint)].filter { !$0.isEmpty }.joined(separator: " · ")).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1)
            TextField(Tr.k("gpui.mgmt.bom.mpn.ph"), text: $mpn).dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled()
                .padding(.horizontal, 10).frame(minHeight: 40).dbox().accessibilityIdentifier("mgmt.bom.edit.mpn")
            HStack(spacing: 8) {
                Button(Tr.k("common.save")) { write("mpn", mpn.trimmingCharacters(in: .whitespaces)) }.buttonStyle(DButton(primary: true, compact: true))
                    .disabled(busy || mpn == baseline.mpn).accessibilityIdentifier("mgmt.bom.edit.save")
                Button(Tr.k("gpui.mgmt.bom.dnp")) { write("dnp", baseline.dnp ? "no" : "yes") }.buttonStyle(DButton(primary: baseline.dnp, compact: true))
                    .disabled(busy).accessibilityIdentifier("mgmt.bom.edit.dnp")
                // the panel's own undo: the old value written back the same way
                if let l = last { Button(Tr.k("gpui.mgmt.bom.undo")) { write(l.field, l.was, undo: true) }.buttonStyle(DButton(compact: true)).disabled(busy).accessibilityIdentifier("mgmt.bom.edit.undo") }
            }
            if !said.isEmpty { Text(said).dui(13).foregroundStyle(BackplaneDesign.dim).lineLimit(3).accessibilityIdentifier("mgmt.bom.edit.said") }
        }
        .padding(.horizontal, 12).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading).background(BackplaneDesign.panel)
        .accessibilityElement(children: .contain).accessibilityIdentifier("mgmt.bom.edit")
        .onAppear { if saved == nil { saved = baseline; mpn = line.mpn } }
    }
}

/// A group of findings or one finding, by what names it (a group: its source and rule; a finding: its id), so a list keeps each row's place.
private struct MgmtRow: Identifiable {
    let o: [String: Any]
    var id: String { let i = mStr(o, "id"); return i.isEmpty ? "g:" + mStr(o, "source") + "|" + mStr(o, "rule") : "r:" + i }
    init(_ o: [String: Any]) { self.o = o }
}

// MARK: Checks: DRC/ERC and every other source, by rule, worst first; a tap picks a finding (and shows it on the phone), "Fix with agent" sends it to the thread
private struct DataChecksPanel: View {
    @Bindable var client: DataClient
    let thread: String
    let locate: DesignLocate
    @State private var src = ""
    @State private var pending: String?
    @State private var sel = ""
    @State private var said = ""

    var body: some View {
        if let d = client.mgmtObject("checks") {
            let groups = mObjs(d["groups"])
            let sources = groups.map { mStr($0, "source") }.reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
            let meta = d["sources"] as? [String: Any]
            let label = { (s: String) -> String in let l = mStr(meta?[s] as? [String: Any], "label"); return l.isEmpty ? s.uppercased() : l }
            let shown = groups.filter { src.isEmpty || mStr($0, "source") == src }
            VStack(alignment: .leading, spacing: 0) {
                // the sources as filters: DRC, ERC, the review's rules, the agent-judged ones (marked)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        Button(Tr.k("gpui.mgmt.checks.all")) { src = "" }.buttonStyle(DButton(primary: src.isEmpty, compact: true)).accessibilityIdentifier("mgmt.checks.src.all")
                        ForEach(sources, id: \.self) { s in
                            let judged = mFlag(meta?[s] as? [String: Any], "judged")
                            Button(streamed(label(s) + (judged ? " · " + Tr.k("gpui.mgmt.checks.judged") : ""))) { src = src == s ? "" : s }
                                .buttonStyle(DButton(primary: src == s, compact: true)).accessibilityIdentifier("mgmt.checks.src.\(s)")
                        }
                    }.padding(.horizontal, 12).padding(.vertical, 6)
                }
                if !said.isEmpty { Text(said).dui(13).foregroundStyle(BackplaneDesign.dim).padding(.horizontal, 12).padding(.bottom, 6).accessibilityIdentifier("mgmt.checks.said") }
                DLine()
                ScrollView {
                    LazyVStack(spacing: 0) {
                        if shown.isEmpty { Text(Tr.k("gpui.mgmt.checks.none")).dui(13).foregroundStyle(BackplaneDesign.dim).padding(12).frame(maxWidth: .infinity, alignment: .leading) }
                        ForEach(shown.map(MgmtRow.init)) { gr in
                            let g = gr.o
                            let t = mgmtTone(Mgmt.tone(severity: mStr(g, "severity")))
                            let head = label(mStr(g, "source")) + " · " + mStr(g, "rule")
                            HStack(spacing: 8) {
                                DDot(color: t, size: 7)
                                Text(head).dmono(12, bold: true).foregroundStyle(BackplaneDesign.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                                Text(String(mInt(g, "n"))).dmono(11).foregroundStyle(t)
                            }.padding(.horizontal, 12).padding(.vertical, 6).background(BackplaneDesign.panel)
                            ForEach(mObjs(g["rows"]).map(MgmtRow.init)) { r in
                                finding(r.o)
                                DLine()
                            }
                        }
                    }
                }.accessibilityIdentifier("mgmt.checks.rows")
            }
        } else {
            Text(Tr.k("gpui.mgmt.checks.reading")).dui(13).foregroundStyle(BackplaneDesign.dim).padding(12).frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func jump(_ row: [String: Any]) async {
        let id = mStr(row, "id"), project = client.mgmtProject
        var offset = 0
        do {
            while pending == id && client.mgmtProject == project {
                let page: DesignFindings = try await client.call("kicad.checks.list",
                    ["project": project, "source": mStr(row, "source"), "rule": mStr(row, "rule"), "limit": 200, "offset": offset])
                guard pending == id, client.mgmtProject == project, !Task.isCancelled else { return }
                if let finding = page.findings.first(where: { $0.id == id }) {
                    for anchor in finding.anchors {
                        guard var target = anchor.focus else { continue }
                        target.title = mStr(row, "title")
                        locate(anchor.page, target, anchor.sheet ?? "")
                        return
                    }
                    break
                }
                offset += page.findings.count
                if page.findings.isEmpty || offset >= page.total { break }
            }
        } catch { said = error.localizedDescription }
    }

    private func finding(_ r: [String: Any]) -> some View {
        let id = mStr(r, "id"); let names = mStr(r, "names"); let title = mStr(r, "title"); let on = sel == id
        return HStack(spacing: 8) {
            Button { sel = id; pending = id } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text(Tr.t(title)).dui(14).foregroundStyle(BackplaneDesign.text).multilineTextAlignment(.leading)
                    if !names.isEmpty { Text(names).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1) }
                }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }.buttonStyle(.plain).frame(minHeight: 44).accessibilityIdentifier("mgmt.checks.row.\(id)")
                .task(id: pending) { if pending == id { await jump(r); if pending == id { pending = nil } } }
            if on && pending == id { ProgressView() }
            Menu {
                Button(Tr.k("palette.kicad")) { Task { await client.checksFocus(id) } }
                Button(Tr.k("gpui.mgmt.checks.fix")) {
                    Task {
                        do {
                            let text = try await client.checksFix(id)
                            if !text.isEmpty && !thread.isEmpty { client.send(thread, text); said = Tr.k("android.mgmt.sent") }
                        } catch { said = Tr.t(error.localizedDescription) }
                    }
                }.accessibilityIdentifier("mgmt.checks.fix.\(id)")
            } label: {
                Image(systemName: "ellipsis.circle").frame(width: 44, height: 44)
            }.accessibilityLabel(Tr.k("common.more")).accessibilityIdentifier("mgmt.checks.actions.\(id)")
        }
        .padding(.horizontal, 12).padding(.vertical, 8).background(on ? BackplaneDesign.panel : BackplaneDesign.background)
    }
}
