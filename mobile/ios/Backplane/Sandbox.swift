import SwiftUI

// The OS sandbox agent CLIs run in (feature `sandbox`): Settings → Agents → Sandbox draws the hub's rows (`sandbox.page`), and a
// thread's shield opens what its sandbox allows (`sandbox.thread`). The hub decides every word and state; this file only draws.

struct SandboxButton: Decodable, Hashable {
    let label: String
    let action: String
    let value: String
    var on: Bool?
}

struct SandboxPage: Decodable {
    struct Field: Decodable, Hashable {
        let name: String
        var hint: String?
        var value: String?
    }
    struct Row: Decodable {
        let label: String
        var note: String?
        var buttons: [SandboxButton]?
        var fields: [Field]?
        var tone: String?
        var intro: Bool?
        var path: Bool?
        var project: String?
        var changed: Bool?
        var icon: String?
        var value: String?
        var mark: String?

        var isHeading: Bool { intro != true && (buttons ?? []).isEmpty && (fields ?? []).isEmpty && (note ?? "").isEmpty && mark == nil }
    }
    var rows: [Row]?

    /// The rows as the page has them, the split the web page makes (web/src/sandbox-folds.ts): what is in force and chosen, with each project that
    /// has a profile of its own; folded, the projects that follow the hub's, and what each profile allows with what this machine can enforce.
    static func folds(_ rows: [Row]) -> (shown: [Row], projects: [Row], details: [Row]) {
        var shown: [Row] = [], projects: [Row] = [], details: [Row] = []
        var machine = false
        for r in rows {
            let project = !(r.project ?? "").isEmpty
            if r.label == "What this machine can enforce", !project { machine = true }
            if project { if r.changed == true { shown.append(r) } else { projects.append(r) } }
            else if machine || (["Workspace allows", "Strict allows"].contains(r.label) && r.path != true) { details.append(r) }
            else if r.label != "Projects" || r.path == true { shown.append(r) }
        }
        return (shown, projects, details)
    }
}

struct SandboxThread: Decodable {
    struct Line: Decodable, Hashable {
        let label: String
        let text: String
    }
    struct Denial: Decodable {
        let path: String
        let text: String
        var allow: SandboxButton?
        var why_not: String?
    }
    var label: String?
    var icon: String?
    var state: String?
    var tone: String?
    var headline: String?
    var gaps: [String]?
    var lines: [Line]?
    var machine: String?
    var project: String?
    var source_text: String?
    var writable: [String]?
    var pending: String?
    var applies: String?
    var denials: [Denial]?
    var actions: [SandboxButton]?
}

/// One shape per state, the same as the desktop's shield-check / shield-alert / shield-x / shield-off.
func sandboxSymbol(_ icon: String?) -> String {
    switch icon {
    case "shield-check": "checkmark.shield"
    case "shield-alert": "exclamationmark.shield"
    case "shield-x": "xmark.shield"
    case "shield-off": "shield.slash"
    default: "shield"
    }
}

func sandboxTone(_ tone: String?) -> Color {
    switch tone {
    case "ok": BackplaneDesign.ok
    case "warn": BackplaneDesign.warn
    case "bad": BackplaneDesign.bad
    default: BackplaneDesign.dim
    }
}

private func sandboxAct(_ client: DataClient, _ b: SandboxButton, project: String, field: (String, String)? = nil) async throws -> SandboxPage {
    var p: [String: Any] = ["action": b.action, "value": b.value, "project": project]
    if let field { p["fields"] = [field.0: field.1] }
    return try await client.call("sandbox.page.act", p)
}

/// Settings → Agents → Sandbox: the profile, network, folders, projects and what this machine can enforce.
struct DataSandboxSection: View {
    let client: DataClient
    @State private var page: SandboxPage?
    @State private var busy = false
    @State private var failure = ""
    @State private var typed: [String: String] = [:]
    @State private var projectsOpen = false
    @State private var detailsOpen = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if page == nil && failure.isEmpty { ProgressView() }
            if !failure.isEmpty {
                Text(failure).dui(13).foregroundStyle(BackplaneDesign.bad).accessibilityIdentifier("sandbox.error")
            }
            let f = SandboxPage.folds(page?.rows ?? [])
            ForEach(f.shown.indices, id: \.self) { i in
                row(f.shown[i], first: i == 0)
            }
            if !f.projects.isEmpty { fold("Sandbox by project", f.projects, id: "sandbox.fold.projects", open: $projectsOpen) }
            if !f.details.isEmpty { fold("What the sandbox allows", f.details, id: "sandbox.fold.details", open: $detailsOpen) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityIdentifier("settings.sandbox")
        .id(client.usingKey)
        .task(id: "\(client.usingKey):\(client.conn.rawValue)") {
            guard client.conn == .online else { return }
            await run { try await client.call("sandbox.page") }
        }
    }

    private func fold(_ title: String, _ rows: [SandboxPage.Row], id: String, open: Binding<Bool>) -> some View {
        DSettingsAdvancedCard(title: Tr.t(title), count: rows.filter { !$0.isHeading || !($0.project ?? "").isEmpty }.count, id: id, isOpen: open) {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(rows.indices, id: \.self) { i in row(rows[i], first: i == 0) }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 11)
        }
    }

    @ViewBuilder private func row(_ r: SandboxPage.Row, first: Bool) -> some View {
        if r.isHeading {
            if !first { DLine() }
            Text(Tr.t(r.label).uppercased()).dmono(11, bold: true).foregroundStyle(BackplaneDesign.faint)
        } else {
            let tone = sandboxTone(r.tone)
            let own = r.path == true || !(r.project ?? "").isEmpty
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    if let icon = r.icon { Image(systemName: sandboxSymbol(icon)).font(.system(size: 15)).foregroundStyle(tone) }
                    if let mark = r.mark { Text(mark).dmono(13).foregroundStyle(tone).accessibilityHidden(true) }
                    if r.path == true { Text(r.label).dmono(13).lineLimit(1).truncationMode(.middle) }
                    else { Text(own ? r.label : Tr.t(r.label)).dui(15, weight: .semibold).lineLimit(2) }
                    if let v = r.value, !v.isEmpty { Text(v).dmono(11).foregroundStyle(tone).lineLimit(1) }
                    if r.changed == true { Text(Tr.t("Own profile")).dmono(11).foregroundStyle(BackplaneDesign.accent).lineLimit(1) }
                }
                if let note = r.note, !note.isEmpty {
                    Text(Tr.t(note)).dui(12).foregroundStyle(r.tone == "bad" ? BackplaneDesign.bad : BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
                }
                ForEach(r.fields ?? [], id: \.self) { f in
                    TextField(f.hint ?? "", text: Binding(get: { typed[f.name] ?? f.value ?? "" }, set: { typed[f.name] = $0 }))
                        .dmono(13)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .padding(8)
                        .overlay(Rectangle().stroke(BackplaneDesign.line, lineWidth: 1))
                        .accessibilityLabel(Tr.t(r.label))
                        .accessibilityIdentifier("sandbox.field.\(f.name)")
                }
                let buttons = r.buttons ?? []
                if !buttons.isEmpty {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 6) { ForEach(buttons, id: \.self) { b in button(b, r) } }
                        VStack(alignment: .leading, spacing: 6) { ForEach(buttons, id: \.self) { b in button(b, r) } }
                    }
                }
            }
        }
    }

    private func button(_ b: SandboxButton, _ r: SandboxPage.Row) -> some View {
        Button(Tr.t(b.label)) {
            let field = r.fields?.first.map { ($0.name, typed[$0.name]) }
            let params = field.map { ($0.0, ($0.1 ?? "").trimmingCharacters(in: .whitespacesAndNewlines)) }
            Task {
                await run({ try await sandboxAct(client, b, project: r.project ?? "", field: params) }, done: {
                    if let (name, sent) = field { typed[name] = SandboxDraft.afterAdd(sent, current: typed[name]) }
                })
            }
        }
        .buttonStyle(DButton(primary: b.on == true, compact: true))
        .disabled(busy || client.conn != .online)
        .accessibilityAddTraits(b.on == true ? .isSelected : [])
    }

    @MainActor private func run(_ call: () async throws -> SandboxPage, done: () -> Void = {}) async {
        guard !busy else { return }
        let hub = client.usingKey
        busy = true
        failure = ""
        defer { if client.usingKey == hub { busy = false } }
        do {
            let reply = try await call()
            guard !Task.isCancelled, client.usingKey == hub else { return }
            page = reply
            done()
        } catch {
            guard !Task.isCancelled, client.usingKey == hub else { return }
            failure = error.localizedDescription
        }
    }
}

/// The thread bar's shield: its shape and tint are the sandbox's state; a press opens the sheet. Nothing shows until the hub has answered.
struct DataSandboxBadge: View {
    let client: DataClient
    let thread: String
    /// the thread's turn state: its sandbox changes when its agent starts or stops
    let state: String
    @State private var view: SandboxThread?
    @State private var open = false

    var body: some View {
        Group {
            if client.has("sandbox"), let v = view {
                Button { open = true } label: {
                    Image(systemName: sandboxSymbol(v.icon)).foregroundStyle(sandboxTone(v.tone))
                        .frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .accessibilityLabel("\(Tr.t("Sandbox")): \(v.label ?? "")")
                .accessibilityHint(v.headline ?? "")
                .accessibilityIdentifier("data.thread.sandbox")
                .sheet(isPresented: $open) {
                    DataSandboxSheet(client: client, view: v) { await load() }
                        .presentationDetents([.medium, .large])
                }
            }
        }
        .task(id: "\(thread)|\(state)|\(client.conn == .online)|\(open)") { await load() }
    }

    @MainActor private func load() async {
        guard client.has("sandbox"), client.conn == .online else { return }
        // no answer: no shield, so nothing is claimed
        if let v: SandboxThread = try? await client.call("sandbox.thread", ["thread": thread]), !Task.isCancelled { view = v }
    }
}

private struct DataSandboxSheet: View {
    let client: DataClient
    let view: SandboxThread
    let reload: () async -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var busy = false
    @State private var failure = ""

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Image(systemName: sandboxSymbol(view.icon)).font(.system(size: 20)).foregroundStyle(sandboxTone(view.tone))
                    Text(Tr.t(view.label ?? "")).dui(16, weight: .semibold).lineLimit(2)
                    Spacer()
                    Button(Tr.t("Close")) { dismiss() }.buttonStyle(DButton(compact: true))
                }
                if let m = view.machine, !m.isEmpty { Text(m).dmono(11).foregroundStyle(BackplaneDesign.dim) }
                Text(Tr.t(view.headline ?? "")).dui(14).fixedSize(horizontal: false, vertical: true)
                ForEach(view.gaps ?? [], id: \.self) { g in
                    Text(g).dui(13).foregroundStyle(BackplaneDesign.warn).fixedSize(horizontal: false, vertical: true)
                }
                if !failure.isEmpty { Text(failure).dui(13).foregroundStyle(BackplaneDesign.bad) }
                DLine()
                ForEach(view.lines ?? [], id: \.self) { l in
                    fact(l.label) { Text(Tr.t(l.text)).dui(13).fixedSize(horizontal: false, vertical: true) }
                }
                if let w = view.writable, !w.isEmpty {
                    fact("Writable now") {
                        ForEach(w.prefix(6), id: \.self) { p in Text(p).dmono(12).lineLimit(1).truncationMode(.middle) }
                        if w.count > 6 { Text("+\(w.count - 6)").dmono(11).foregroundStyle(BackplaneDesign.dim) }
                    }
                }
                if let s = view.source_text, !s.isEmpty { fact("Set by") { Text(s).dui(13) } }
                let denials = view.denials ?? []
                if !denials.isEmpty {
                    DLine()
                    Text(Tr.t("Blocked in this thread").uppercased()).dmono(10, bold: true).foregroundStyle(BackplaneDesign.faint)
                    ForEach(denials.indices, id: \.self) { i in
                        let d = denials[i]
                        Text(d.text).dui(13).fixedSize(horizontal: false, vertical: true)
                        if let a = d.allow { button(a) }
                        else if let why = d.why_not, !why.isEmpty { Text(why).dui(12).foregroundStyle(BackplaneDesign.dim) }
                    }
                }
                DLine()
                if let p = view.pending, !p.isEmpty { Text(p).dui(13).foregroundStyle(BackplaneDesign.warn).fixedSize(horizontal: false, vertical: true) }
                else if let a = view.applies { Text(Tr.t(a)).dui(12).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true) }
                // "Sandbox settings" is the desktop's jump; on the phone the same choices are the buttons here and Settings → Agents
                ForEach((view.actions ?? []).filter { $0.action != "settings-page" }, id: \.self) { a in button(a) }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .background(BackplaneDesign.panel)
        .accessibilityIdentifier("sandbox.sheet")
    }

    private func fact<C: View>(_ label: String, @ViewBuilder _ content: () -> C) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(Tr.t(label).uppercased()).dmono(10, bold: true).foregroundStyle(BackplaneDesign.faint)
            content()
        }
    }

    private func button(_ b: SandboxButton) -> some View {
        Button(b.label) {
            guard !busy else { return }
            busy = true
            failure = ""
            Task {
                do { _ = try await sandboxAct(client, b, project: view.project ?? "") } catch { failure = error.localizedDescription }
                await reload()
                busy = false
            }
        }
        .buttonStyle(DButton(compact: true, lines: 2))
        .disabled(busy || client.conn != .online)
    }
}
