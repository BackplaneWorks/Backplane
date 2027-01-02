import AuthenticationServices
import SwiftUI
import UIKit

// Settings > MCP servers: the MCP servers every agent Backplane runs gets. The hub draws the page (native/host/src/mcpx/page.rs) as rows over
// data/1: `mcp.page {ui, fields}` -> {rows, ui}, `mcp.page.act {action, value, ui, fields}` -> {rows, ui} or a refusal. The phone keeps the
// hub's `ui` (McpPage.swift), sends what is typed, asks again as the person types (the hub parses a paste live) and every few seconds while
// the page is open (a check's "Checking" turns into its result). A vault box's value goes only to secret.set, never to the page.

@MainActor
@Observable
final class McpModel {
    private(set) var rows: [McpRow] = []
    private(set) var state = McpState()
    /// the hub's refusal of the last press, shown at the top until the next one
    private(set) var error = ""
    private(set) var loaded = false
    /// vault boxes: typed here, sent only to the vault
    private var secrets: [String: String] = [:]
    @ObservationIgnored weak var client: DataClient?
    @ObservationIgnored private var gen = 0
    @ObservationIgnored private var acting = 0
    @ObservationIgnored private var debounce: Task<Void, Never>?

    init() {
        #if DEBUG
        // a check without hands (the screenshots): the page state and the typed boxes to start with, as JSON
        let env = ProcessInfo.processInfo.environment
        func obj(_ k: String) -> [String: String] { McpState.strings(env[k].flatMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) }) }
        state.ui = obj("BACKPLANE_MCP_UI"); state.typed = obj("BACKPLANE_MCP_FIELDS")
        #endif
    }

    private var vaultNames: Set<String> { Set(rows.flatMap { $0.fields.filter(\.vault).map(\.name) }).union(["msec"]) }
    private func params() -> [String: Any] { ["ui": state.ui, "fields": state.sent(vault: vaultNames)] }

    func load() async {
        guard let client, client.conn == .online, acting == 0 else { return }
        gen += 1; let g = gen
        guard let r: McpReply = try? await client.call("mcp.page", params()), g == gen, acting == 0 else { return }
        rows = McpRow.parse(r.rows); loaded = true
    }

    func text(_ f: McpField) -> String { f.vault ? secrets[f.name] ?? "" : state.typed[f.name] ?? f.value }
    func type(_ f: McpField, _ t: String) {
        if f.vault { secrets[f.name] = t; return }
        state.typed[f.name] = t
        debounce?.cancel()
        debounce = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(250))
            if !Task.isCancelled { await self?.load() }
        }
    }
    func dismissError() { error = "" }

    /// A press: the phone's own (open-url), the vault's Save, or the hub's.
    func press(_ p: McpPress, row: McpRow) {
        if DPageLocal.run(p.action, p.value) { return }
        Task { await act(p, row: row) }
    }
    private func act(_ p: McpPress, row: McpRow) async {
        guard let client else { return }
        if p.action == "secret-save" {
            let box = row.fields.first { $0.vault } ?? row.fields.first { $0.secret }
            guard let box, let submitted = secrets[box.name], let q = mcpVaultSave(packed: p.value, value: submitted) else { error = Tr.k("secret.value.ph"); return }
            do {
                let _: DEmpty = try await client.call("secret.set", q)
                secrets[box.name] = McpState.afterVaultSave(sent: submitted, current: secrets[box.name]); error = ""
                await load()
            } catch { self.error = error.localizedDescription }
            return
        }
        acting += 1; gen += 1
        defer { acting -= 1 }
        do {
            var q = params(); q["action"] = p.action; q["value"] = p.value
            if p.action == "mcp-oauth-start" || p.action == "mcp-oauth-reauth" {
                q["callback_mode"] = "mobile"
                q["mobile_scheme"] = AppIdentity.scheme
            }
            let r: McpReply = try await client.call("mcp.page.act", q)
            state.acted(p.action, p.value, ui: McpState.strings(r.ui))
            if McpState.clearing.contains(p.action) { secrets = [:] }
            rows = McpRow.parse(r.rows); loaded = true; error = ""
            if let authUrl = r.openUrl, !authUrl.isEmpty {
                McpOAuthBrowser.shared.start(urlString: authUrl, scheme: AppIdentity.scheme) { [weak self] in
                    Task { @MainActor in await self?.load() }
                }
            }
        } catch { self.error = error.localizedDescription }
    }
}

struct McpReply: Decodable {
    var rows: [[String: Any]]
    var ui: [String: Any]
    var openUrl: String?
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: K.self)
        rows = (try? c.decode(DJSON.self, forKey: .rows))?.value as? [[String: Any]] ?? []
        ui = (try? c.decode(DJSON.self, forKey: .ui))?.value as? [String: Any] ?? [:]
        openUrl = try? c.decodeIfPresent(String.self, forKey: .openUrl)
    }
    enum K: String, CodingKey { case rows, ui; case openUrl = "open_url" }
}

/// Opens MCP OAuth authorization URLs in iOS ASWebAuthenticationSession through the hub-proxied callback.
@MainActor
final class McpOAuthBrowser: NSObject, ASWebAuthenticationPresentationContextProviding {
    static let shared = McpOAuthBrowser()
    private var session: ASWebAuthenticationSession?

    func start(urlString: String, scheme: String, onComplete: @escaping () -> Void) {
        guard let url = URL(string: urlString), url.scheme == "https" || url.scheme == "http" else { return }
        session?.cancel()
        let s = ASWebAuthenticationSession(url: url, callbackURLScheme: scheme) { [weak self] _, _ in
            Task { @MainActor in
                self?.session = nil
                onComplete()
            }
        }
        s.presentationContextProvider = self
        s.prefersEphemeralWebBrowserSession = false
        session = s
        if !s.start() { session = nil }
    }

    nonisolated func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        MainActor.assumeIsolated {
            UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
                .flatMap(\.windows).first(where: \.isKeyWindow) ?? ASPresentationAnchor()
        }
    }
}

// MARK: the page

struct DataMcpView: View {
    @Bindable var client: DataClient
    @State private var model = McpModel()

    private var title: String { model.rows.first { $0.kind == .head }.map { Tr.t($0.label) } ?? Tr.t("MCP servers") }
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if !model.error.isEmpty {
                    McpNotice(label: model.error, note: "", tone: "bad", buttons: [McpPress(label: Tr.t("Dismiss"), action: "", value: "")]) { _ in model.dismissError() }
                        .padding(.bottom, Kit.Space.medium)
                        .accessibilityIdentifier("mcp.error")
                }
                ForEach(McpBlock.of(model.rows)) { b in McpBlockView(model: model, block: b) }
                if !model.loaded && model.rows.isEmpty {
                    HStack(spacing: Kit.Space.small) {
                        if client.conn == .online { ProgressView() }
                        Text(Tr.t(client.conn == .online ? "Loading…" : "Not connected"))
                            .font(Kit.TypeRole.detail)
                            .foregroundStyle(Kit.secondary)
                    }
                    .padding(.top, Kit.Space.medium)
                }
            }
            .padding(.horizontal, Kit.Space.gutter)
            .padding(.top, Kit.Space.medium)
            .padding(.bottom, 40)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(Kit.ground)
        .dataBar(title)
        .task(id: client.conn) {
            model.client = client
            guard client.conn == .online else { return }
            await model.load()
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(4))
                if Task.isCancelled { break }
                await model.load()
            }
        }
    }
}

/// A row by its kind; a card with the rows drawn inside it.
struct McpBlockView: View {
    let model: McpModel
    let block: McpBlock
    var body: some View {
        let r = block.row
        switch r.kind {
        case .card: McpCard(model: model, row: r, inner: block.inner)
        default: McpRowView(model: model, row: r, inCard: false)
        }
    }
}

struct McpRowView: View {
    let model: McpModel
    let row: McpRow
    let inCard: Bool

    var body: some View {
        let r = row
        switch r.kind {
        case .head: headView(r)
        case .group: groupView(r)
        case .notice:
            McpNotice(label: r.label, note: r.note, tone: r.tone, buttons: r.buttons) { b in model.press(b, row: r) }
                .padding(.vertical, Kit.Space.tight)
        case .code: codeView(r)
        case .empty: emptyView(r)
        case .panel: panelView(r)
        case .paste: pasteView(r)
        case .actions: actionsView(r)
        case .tool: toolView(r)
        case .card: McpCard(model: model, row: r, inner: [])
        case .plain: McpPlainRow(model: model, row: r).padding(.vertical, Kit.Space.small)
        }
    }

    private func headView(_ r: McpRow) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            if !r.note.isEmpty {
                Text(Tr.t(r.note)).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if !r.buttons.isEmpty {
                if r.buttons.count <= 2 {
                    HStack(spacing: Kit.Space.small) {
                        ForEach(Array(r.buttons.enumerated()), id: \.offset) { i, b in
                            McpChipButton(b: b, primary: i == r.primary, wide: true) { model.press(b, row: r) }
                        }
                    }
                } else {
                    McpFlow(spacing: Kit.Space.small, align: .leading) {
                        ForEach(Array(r.buttons.enumerated()), id: \.offset) { i, b in
                            McpChipButton(b: b, primary: i == r.primary) { model.press(b, row: r) }
                        }
                    }
                }
            }
        }
        .padding(.bottom, Kit.Space.small)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func groupView(_ r: McpRow) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                Text(Tr.t(r.label)).font(Kit.TypeRole.section).foregroundStyle(Kit.ink).lineLimit(1)
                if !r.note.isEmpty {
                    Text(verbatim: r.note).font(Kit.TypeRole.meta).foregroundStyle(Kit.tertiary).lineLimit(1).truncationMode(.middle)
                }
            }
            VStack(alignment: .leading, spacing: Kit.Space.hair) {
                Text(Tr.t(r.label)).font(Kit.TypeRole.section).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true)
                if !r.note.isEmpty {
                    Text(verbatim: r.note).font(Kit.TypeRole.meta).foregroundStyle(Kit.tertiary).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .padding(.top, inCard ? Kit.Space.medium : Kit.Space.large)
        .padding(.bottom, Kit.Space.small)
        .accessibilityAddTraits(.isHeader)
    }

    private func codeView(_ r: McpRow) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.hair) {
            ForEach(Array(r.text.split(separator: "\n", omittingEmptySubsequences: false).prefix(14).enumerated()), id: \.offset) { _, l in
                Text(verbatim: String(l)).dmono(11.5).foregroundStyle(Kit.secondary).lineLimit(1).truncationMode(.tail)
            }
        }
        .padding(Kit.Space.medium)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
        .textSelection(.enabled)
        .padding(.vertical, Kit.Space.tight)
    }

    private func emptyView(_ r: McpRow) -> some View {
        VStack(spacing: Kit.Space.medium) {
            Image(systemName: "powerplug.fill")
                .font(.title2)
                .foregroundStyle(Kit.secondary)
                .frame(width: 48, height: 48)
                .background(Kit.well, in: Circle())
                .accessibilityHidden(true)
            Text(Tr.t(r.label)).font(Kit.TypeRole.title).foregroundStyle(Kit.ink).multilineTextAlignment(.center)
            if !r.note.isEmpty {
                Text(Tr.t(r.note)).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
            }
            if !r.buttons.isEmpty {
                McpFlow(spacing: Kit.Space.small, align: .center) {
                    ForEach(Array(r.buttons.enumerated()), id: \.offset) { i, b in
                        McpChipButton(b: b, primary: i == 0) { model.press(b, row: r) }
                    }
                }
                .padding(.top, Kit.Space.tight)
            }
        }
        .frame(maxWidth: .infinity)
        .kitCard(padding: Kit.Space.large)
        .padding(.vertical, Kit.Space.small)
    }

    private func panelView(_ r: McpRow) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            HStack(alignment: .center, spacing: Kit.Space.medium) {
                Text(Tr.t(r.label)).font(Kit.TypeRole.title).foregroundStyle(Kit.ink).frame(maxWidth: .infinity, alignment: .leading)
                if r.buttons.count == 1, let b = r.buttons.first {
                    McpChipButton(b: b, small: true) { model.press(b, row: r) }
                }
            }
            if !r.note.isEmpty {
                Text(Tr.t(r.note)).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if r.buttons.count > 1 {
                McpSegments(buttons: r.buttons) { b in model.press(b, row: r) }
            }
        }
        .padding(.top, Kit.Space.gutter)
        .padding(.bottom, Kit.Space.small)
    }

    private func pasteView(_ r: McpRow) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            if !r.note.isEmpty {
                Text(Tr.t(r.note)).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
            }
            ForEach(r.fields, id: \.name) { f in McpBox(model: model, field: f) }
        }
        .padding(.vertical, Kit.Space.small)
    }

    private func actionsView(_ r: McpRow) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            if !r.note.isEmpty {
                Text(Tr.t(r.note))
                    .font(Kit.TypeRole.meta)
                    .foregroundStyle(r.buttons.contains { $0.action == "mcp-remove" && $0.on } ? Kit.bad : Kit.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            McpFlow(spacing: Kit.Space.small, align: .trailing) {
                ForEach(Array(r.buttons.enumerated()), id: \.offset) { _, b in
                    McpChipButton(b: b, primary: b.on && b.action != "mcp-remove", danger: b.action == "mcp-remove" && b.on, small: inCard) { model.press(b, row: r) }
                }
            }
            .frame(maxWidth: .infinity, alignment: .trailing)
        }
        .padding(.vertical, Kit.Space.medium)
    }

    private func toolView(_ r: McpRow) -> some View {
        let on = r.toggle?.on ?? true
        return HStack(alignment: .center, spacing: Kit.Space.medium) {
            VStack(alignment: .leading, spacing: Kit.Space.hair) {
                Text(verbatim: r.label).dmono(13, bold: true).foregroundStyle(on ? Kit.ink : Kit.tertiary).lineLimit(1).truncationMode(.middle)
                if !r.note.isEmpty {
                    Text(verbatim: r.note).font(Kit.TypeRole.meta).foregroundStyle(on ? Kit.secondary : Kit.tertiary).lineLimit(2)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let t = r.toggle { McpSwitch(toggle: t, label: r.label) { model.press(t.press, row: r) } }
        }
        .padding(.vertical, Kit.Space.small)
        .frame(minHeight: Kit.touch)
        .padding(.leading, inCard ? Kit.Space.medium : 0)
        .overlay(alignment: .bottom) { Rectangle().fill(Kit.hairline).frame(height: 1).padding(.leading, inCard ? Kit.Space.medium : 0) }
    }
}

/// A row with no kind: the same as every other Settings page draws it (DPageRowView).
struct McpPlainRow: View {
    let model: McpModel
    let row: McpRow
    var body: some View {
        let r = row
        let v = DVoiceRow(id: 0, label: r.label, note: r.note, tone: r.tone, buttons: r.buttons.map { ($0.label, $0.action, $0.value, $0.on) },
                          fields: r.fields.map { DVoiceField(name: $0.name, hint: $0.hint, value: $0.value, secret: $0.secret || $0.vault) })
        DPageRowView(row: v, idPrefix: "mcp", note: r.note, noteTone: r.tone, told: nil, compact: true,
                     text: { f in
                         let mf = r.fields.first { $0.name == f.name }!
                         return Binding(get: { model.text(mf) }, set: { model.type(mf, $0) })
                     },
                     press: { b in model.press(McpPress(label: b.label, action: b.action, value: b.value, on: b.on), row: r) })
    }
}

// MARK: a server's card

struct McpCard: View {
    let model: McpModel
    let row: McpRow
    let inner: [McpRow]
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let r = row
        let shape = RoundedRectangle(cornerRadius: Kit.Corner.card, style: .continuous)
        VStack(alignment: .leading, spacing: 0) {
            head
            if !r.fields.isEmpty || !r.cardButtons.isEmpty {
                VStack(alignment: .leading, spacing: Kit.Space.small) {
                    ForEach(r.fields, id: \.name) { f in McpBox(model: model, field: f) }
                    if !r.cardButtons.isEmpty {
                        McpFlow(spacing: Kit.Space.small, align: .trailing) {
                            ForEach(Array(r.cardButtons.enumerated()), id: \.offset) { _, b in McpChipButton(b: b, primary: b.on, small: true) { model.press(b, row: r) } }
                        }
                        .frame(maxWidth: .infinity, alignment: .trailing)
                    }
                }
                .padding(.horizontal, Kit.Space.gutter)
                .padding(.bottom, Kit.Space.medium)
            }
            if !inner.isEmpty {
                Rectangle().fill(Kit.hairline).frame(height: 1)
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(inner) { x in McpRowView(model: model, row: x, inCard: true) }
                }
                .padding(.horizontal, Kit.Space.gutter)
                .padding(.top, Kit.Space.tight)
            }
        }
        .background(Kit.card, in: shape)
        .overlay {
            if r.open {
                shape.strokeBorder(Kit.accent.opacity(0.65), lineWidth: 1.5)
            } else if contrast == .increased {
                shape.strokeBorder(Kit.hairline, lineWidth: 1)
            }
        }
        .padding(.top, r.open ? Kit.Space.medium : Kit.Space.small)
        .padding(.bottom, r.open ? Kit.Space.tight : 0)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("mcp.card." + (r.cardId.isEmpty ? r.shownTitle : r.cardId))
    }

    private var tile: CGFloat { row.compact ? 30 : 38 }

    private var head: some View {
        let r = row
        return HStack(alignment: .center, spacing: Kit.Space.medium) {
            McpTile(text: r.iconText, bg: r.iconBg, size: tile)
            VStack(alignment: .leading, spacing: Kit.Space.tight) {
                Text(Tr.t(r.shownTitle))
                    .font(r.compact ? Kit.TypeRole.detail.weight(.semibold) : Kit.TypeRole.rowStrong)
                    .foregroundStyle(Kit.ink)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                if !r.badge.isEmpty || !r.pillText.isEmpty {
                    McpFlow(spacing: Kit.Space.small, align: .leading) {
                        if !r.badge.isEmpty {
                            Text(Tr.t(r.badge))
                                .font(Kit.TypeRole.meta.weight(.medium))
                                .foregroundStyle(Kit.secondary)
                                .lineLimit(1)
                                .padding(.horizontal, Kit.Space.small)
                                .padding(.vertical, 2)
                                .background(Kit.well, in: Capsule())
                        }
                        if !r.pillText.isEmpty { McpPill(text: r.pillText, tone: r.pillTone) }
                    }
                }
                if !r.sub.isEmpty {
                    Text(verbatim: r.sub).dmono(11.5).foregroundStyle(Kit.secondary).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                }
                if !r.meta.isEmpty {
                    Text(Tr.t(r.meta)).font(Kit.TypeRole.meta).foregroundStyle(Kit.tertiary).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let t = r.toggle { McpSwitch(toggle: t, label: Tr.t(r.shownTitle)) { model.press(t.press, row: r) } }
            if r.press != nil {
                Image(systemName: r.open ? "chevron.up" : "chevron.down")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(Kit.tertiary)
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, Kit.Space.gutter)
        .padding(.vertical, r.compact ? Kit.Space.small : Kit.Space.medium)
        .frame(minHeight: Kit.touch)
        .contentShape(Rectangle())
        .onTapGesture { if let p = r.press { model.press(p, row: r) } }
        .accessibilityAddTraits(r.press != nil ? .isButton : [])
    }
}

/// A server's icon tile: continuous squircle, its colour, crisp white bold letters.
struct McpTile: View {
    let text: String
    let bg: String
    let size: CGFloat
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        let c = McpRow.hex(bg).map { Color(red: Double(($0 >> 16) & 255) / 255, green: Double(($0 >> 8) & 255) / 255, blue: Double($0 & 255) / 255) } ?? Kit.well
        let t = text.isEmpty ? "·" : text
        let shape = RoundedRectangle(cornerRadius: size * 0.26, style: .continuous)
        Text(verbatim: streamed(t))
            .font(.mono(size: size * (t.count > 1 ? 0.36 : 0.46), weight: .bold))
            .foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(c, in: shape)
            .overlay(shape.strokeBorder(Color.white.opacity(scheme == .dark ? 0.12 : 0), lineWidth: 0.5))
            .accessibilityHidden(true)
    }
}

func mcpTone(_ t: String) -> Color {
    switch t { case "ok": Kit.good; case "warn": Kit.warn; case "bad": Kit.bad; case "busy": Kit.accent; default: Kit.secondary }
}

private func mcpStatusSymbol(_ tone: String) -> String? {
    switch tone {
    case "ok": return "checkmark.circle.fill"
    case "warn": return "exclamationmark.triangle.fill"
    case "bad": return "xmark.octagon.fill"
    case "busy": return "circle.dotted.circle"
    default: return nil
    }
}

struct McpPill: View {
    let text: String
    let tone: String
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        let c = mcpTone(tone)
        HStack(spacing: Kit.Space.tight) {
            if let sym = mcpStatusSymbol(tone) {
                Image(systemName: sym).imageScale(.small)
            }
            Text(Tr.t(text)).lineLimit(1).fixedSize()
        }
        .font(Kit.TypeRole.meta.weight(.semibold))
        .foregroundStyle(c)
        .padding(.horizontal, Kit.Space.small)
        .padding(.vertical, 2)
        .background(c.opacity(scheme == .dark ? 0.18 : 0.12), in: Capsule())
    }
}

/// A native switch, or a rounded check box for a pick.
struct McpSwitch: View {
    let toggle: McpToggle
    var label: String = ""
    let action: () -> Void
    var body: some View {
        let on = toggle.on
        if toggle.check {
            Button(action: action) {
                ZStack {
                    RoundedRectangle(cornerRadius: 6, style: .continuous).fill(on ? Kit.accentFill : Kit.well)
                    if on {
                        Image(systemName: "checkmark").font(.system(size: 12, weight: .heavy)).foregroundStyle(Kit.onAccent)
                    } else {
                        RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Kit.tertiary, lineWidth: 1.5)
                    }
                }
                .frame(width: 22, height: 22)
                .frame(minWidth: Kit.touch, minHeight: Kit.touch)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(label)
            .accessibilityValue(Tr.t(on ? "on" : "off"))
            .accessibilityAddTraits(.isToggle)
            .accessibilityIdentifier("mcp.toggle." + toggle.press.value)
            .kitHaptic(.pick, trigger: on)
        } else {
            Toggle(label, isOn: Binding(get: { on }, set: { _ in action() }))
                .labelsHidden()
                .tint(Kit.accentFill)
                .accessibilityIdentifier("mcp.toggle." + toggle.press.value)
        }
    }
}

/// A tinted notice card with a leading status stripe.
struct McpNotice: View {
    let label: String
    let note: String
    let tone: String
    let buttons: [McpPress]
    let press: (McpPress) -> Void
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        let c = mcpTone(tone)
        let shape = RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous)
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            HStack(alignment: .center, spacing: Kit.Space.medium) {
                if let sym = mcpStatusSymbol(tone) {
                    Image(systemName: sym).foregroundStyle(c).accessibilityHidden(true)
                }
                VStack(alignment: .leading, spacing: Kit.Space.hair) {
                    Text(Tr.t(label)).font(Kit.TypeRole.detail.weight(.medium)).foregroundStyle(tone == "ok" || tone == "busy" ? Kit.ink : c).fixedSize(horizontal: false, vertical: true)
                    if !note.isEmpty { Text(Tr.t(note)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if buttons.count == 1 && note.isEmpty, let b = buttons.first {
                    McpChipButton(b: b, small: true) { press(b) }
                }
            }
            if buttons.count > 1 || (buttons.count == 1 && !note.isEmpty) {
                McpFlow(spacing: Kit.Space.small, align: .leading) {
                    ForEach(Array(buttons.enumerated()), id: \.offset) { _, b in McpChipButton(b: b, small: true) { press(b) } }
                }
            }
        }
        .padding(.horizontal, Kit.Space.medium)
        .padding(.vertical, Kit.Space.medium)
        .background(c.opacity(scheme == .dark ? 0.12 : 0.08), in: shape)
        .overlay(alignment: .leading) { Capsule().fill(c).frame(width: 3).padding(.vertical, Kit.Space.small) }
    }
}

/// A form's modes, side by side as a single segmented control (44 pt minimum height).
struct McpSegments: View {
    let buttons: [McpPress]
    let press: (McpPress) -> Void
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    private var activeValue: String { buttons.first(where: \.on)?.value ?? "" }

    var body: some View {
        let trackShape = RoundedRectangle(cornerRadius: Kit.Corner.inner + 2, style: .continuous)
        let pillShape = RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous)
        HStack(spacing: Kit.Space.hair) {
            ForEach(Array(buttons.enumerated()), id: \.offset) { _, b in
                Button { press(b) } label: {
                    Text(Tr.t(b.label))
                        .font(Kit.TypeRole.detail.weight(b.on ? .semibold : .regular))
                        .lineLimit(1)
                        .minimumScaleFactor(0.82)
                        .foregroundStyle(b.on ? Kit.ink : Kit.secondary)
                        .padding(.horizontal, Kit.Space.small)
                        .frame(maxWidth: .infinity, minHeight: Kit.touch - 6)
                        .background {
                            if b.on {
                                pillShape.fill(Kit.card)
                                    .shadow(color: .black.opacity(scheme == .dark ? 0.28 : 0.08), radius: 2, y: 1)
                            }
                        }
                        .frame(minHeight: Kit.touch)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(b.on ? .isSelected : [])
                .accessibilityIdentifier("mcp.mode." + b.value)
            }
        }
        .padding(3)
        .background(Kit.well, in: trackShape)
        .overlay { if contrast == .increased { trackShape.strokeBorder(Kit.hairline, lineWidth: 1) } }
        .dChromeCap()
        .kitAnimation(Kit.Motion.quick, value: activeValue)
        .kitHaptic(.pick, trigger: activeValue)
    }
}

/// The page's buttons: filled for primary/danger, quiet tinted pill for secondary, always meeting the 44 pt touch target.
struct McpChipButton: View {
    let b: McpPress
    var primary = false
    var danger = false
    var small = false
    var wide = false
    let action: () -> Void
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let lit = b.on && !primary && !danger
        let lines = typeSize.isAccessibilitySize ? 2 : 1
        Button(action: action) {
            if lit {
                Text(Tr.t(b.label))
                    .lineLimit(lines)
                    .foregroundStyle(Kit.accent)
                    .frame(maxWidth: wide ? .infinity : nil)
            } else {
                Text(Tr.t(b.label))
                    .lineLimit(lines)
                    .frame(maxWidth: wide ? .infinity : nil)
            }
        }
        .buttonStyle(KitButton(kind: primary || danger ? .filled : .tinted, destructive: danger, wide: wide))
        .accessibilityAddTraits(b.on ? .isSelected : [])
        .accessibilityIdentifier("mcp.btn." + b.action + (b.value.isEmpty ? "" : "." + b.value))
    }
}

/// Chips that wrap, each line set to the leading edge, the middle or the trailing edge.
struct McpFlow: Layout {
    var spacing: CGFloat = 6
    var align: HorizontalAlignment = .leading
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let w = proposal.width ?? 320
        let ls = lines(w, subviews)
        let h = ls.reduce(0) { $0 + $1.h } + spacing * CGFloat(max(0, ls.count - 1))
        return CGSize(width: proposal.width ?? (ls.map(\.w).max() ?? 0), height: h)
    }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for l in lines(bounds.width, subviews) {
            var x = bounds.minX + (align == .trailing ? bounds.width - l.w : align == .center ? (bounds.width - l.w) / 2 : 0)
            for i in l.items {
                let raw = subviews[i].sizeThatFits(.unspecified)
                let w = min(raw.width, bounds.width)
                let z = CGSize(width: w, height: raw.height)
                subviews[i].place(at: CGPoint(x: x, y: y + (l.h - z.height) / 2), proposal: ProposedViewSize(z))
                x += z.width + spacing
            }
            y += l.h + spacing
        }
    }
    private func lines(_ width: CGFloat, _ subviews: Subviews) -> [(items: [Int], w: CGFloat, h: CGFloat)] {
        var out: [(items: [Int], w: CGFloat, h: CGFloat)] = []; var cur: [Int] = []; var w: CGFloat = 0, h: CGFloat = 0
        for (i, s) in subviews.enumerated() {
            let raw = s.sizeThatFits(.unspecified)
            let sw = min(raw.width, width)
            if !cur.isEmpty, w + spacing + sw > width { out.append((cur, w, h)); cur = []; w = 0; h = 0 }
            w += (cur.isEmpty ? 0 : spacing) + sw; h = max(h, raw.height); cur.append(i)
        }
        if !cur.isEmpty { out.append((cur, w, h)) }
        return out
    }
}

// MARK: boxes: no smart quotes or dashes (a pasted JSON or a command line must stay as typed), mono

/// A field of the page: one line, several (`lines`), or masked (a vault box).
struct McpBox: View {
    let model: McpModel
    let field: McpField
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let f = field
        let t = Binding(get: { model.text(f) }, set: { model.type(f, $0) })
        let shape = RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous)
        Group {
            if f.secret || f.vault {
                SecureField(Tr.t(f.hint), text: t)
                    .dmono(13)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .padding(.horizontal, Kit.Space.medium)
                    .frame(minHeight: Kit.touch)
            } else {
                McpTextView(text: t, hint: f.hint, lines: f.lines)
                    .frame(height: f.lines > 1 ? CGFloat(f.lines) * 18 + 20 : Kit.touch)
            }
        }
        .background(Kit.well, in: shape)
        .overlay { if contrast == .increased { shape.strokeBorder(Kit.hairline, lineWidth: 1) } }
        .accessibilityIdentifier("mcp.field." + f.name)
    }
}

struct McpTextView: UIViewRepresentable {
    @Binding var text: String
    let hint: String
    let lines: Int
    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeUIView(context: Context) -> UITextView {
        let v = UITextView()
        let multi = lines > 1
        v.font = Mono.uiFont(size: multi ? 12 : 13)
        v.adjustsFontForContentSizeCategory = true
        v.backgroundColor = .clear
        v.textColor = UIColor(Kit.ink)
        v.textContainerInset = multi ? UIEdgeInsets(top: 10, left: 8, bottom: 10, right: 8) : UIEdgeInsets(top: 12, left: 8, bottom: 10, right: 8)
        v.textContainer.maximumNumberOfLines = multi ? 0 : 1
        v.textContainer.lineBreakMode = multi ? .byCharWrapping : .byTruncatingTail
        v.isScrollEnabled = multi
        v.autocorrectionType = .no; v.autocapitalizationType = .none; v.spellCheckingType = .no
        v.smartQuotesType = .no; v.smartDashesType = .no; v.smartInsertDeleteType = .no
        v.keyboardType = .asciiCapable
        v.returnKeyType = multi ? .default : .done
        v.delegate = context.coordinator
        v.text = text
        let label = UILabel()
        label.text = hint; label.font = v.font; label.textColor = UIColor(Kit.tertiary)
        label.numberOfLines = multi ? 0 : 1; label.lineBreakMode = .byTruncatingTail; label.tag = 77; label.isAccessibilityElement = false
        label.translatesAutoresizingMaskIntoConstraints = false
        v.addSubview(label)
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: v.leadingAnchor, constant: 8 + v.textContainer.lineFragmentPadding),
            label.topAnchor.constraint(equalTo: v.topAnchor, constant: v.textContainerInset.top),
            label.trailingAnchor.constraint(lessThanOrEqualTo: v.frameLayoutGuide.trailingAnchor, constant: -8),
        ])
        label.isHidden = !text.isEmpty
        v.accessibilityLabel = hint
        return v
    }
    func updateUIView(_ v: UITextView, context: Context) {
        context.coordinator.parent = self
        if v.text != text, v.markedTextRange == nil { v.text = text }
        v.textColor = UIColor(Kit.ink)
        if let l = v.viewWithTag(77) as? UILabel { if l.text != hint { l.text = hint }; l.isHidden = !text.isEmpty }
    }
    final class Coordinator: NSObject, UITextViewDelegate {
        var parent: McpTextView
        init(_ p: McpTextView) { parent = p }
        func textViewDidChange(_ v: UITextView) { parent.text = v.text; v.viewWithTag(77)?.isHidden = !v.text.isEmpty }
        func textView(_ v: UITextView, shouldChangeTextIn range: NSRange, replacementText t: String) -> Bool {
            guard v.markedTextRange == nil else { return true }
            if parent.lines <= 1, t.contains("\n") {
                if t == "\n" { v.resignFirstResponder(); return false }
                // a pasted line break in a one-line box: one line
                let one = t.replacingOccurrences(of: "\n", with: " ")
                if let r = Range(range, in: v.text) { v.text = v.text.replacingCharacters(in: r, with: one); textViewDidChange(v) }
                return false
            }
            return true
        }
    }
}
