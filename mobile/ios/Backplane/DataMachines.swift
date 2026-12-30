import SwiftUI

// Settings, Machines: the hub's rows (machines.page), drawn by the same rows view as Voice. A press goes to machines.page.act {action, value, fields}.
@MainActor
@Observable
final class MachinesModel {
    private(set) var rows: [DVoiceRow] = []
    /// The hub says the page changes by itself now (a sign-in on another machine runs): read again every 2 s while it does.
    private(set) var busy = false
    private(set) var openingTerminal = false
    /// The rows were read from this hub at least once (until then nothing is known of what they offer).
    private(set) var loaded = false
    /// The rows offer to move the bot's home back to this computer (`machine-home`): the presence's own Move here is then not drawn beside it.
    var offersMoveHome: Bool { DVoiceRow.offers(rows, action: "machine-home") }
    @ObservationIgnored weak var client: DataClient?

    func load() async {
        guard let client else { return }
        // (a read that failed is still an answer: what the rows offer is then what was last read, and nothing waits on it)
        guard let r: DMachinesPage = try? await client.call("machines.page") else { loaded = true; return }
        rows = DVoiceRow.parse(r.rows); busy = r.busy; loaded = true
    }
    /// Trims pasted sign-in codes/keys (`sikeys`/`sicode`) before `machines.page.act` sends `secret-save`.
    static func actFields(action: String, fields: [String: String]) -> [String: String] {
        guard action == "secret-save" else { return fields }
        var out = fields
        for k in ["sikeys", "sicode"] {
            if let v = out[k] { out[k] = v.trimmingCharacters(in: .whitespacesAndNewlines) }
        }
        return out
    }
    /// A press on a row's button; returns the hub's error for the row, if any.
    func act(action: String, value: String, fields: [String: String]) async -> String {
        guard let client else { return "" }
        let sendFields = Self.actFields(action: action, fields: fields)
        do {
            if action == "machine-terminal-open" {
                guard !openingTerminal else { return "" }
                openingTerminal = true
                defer { openingTerminal = false }
                try await client.terms.openMachine(value, name: rows.compactMap { $0.machine?.machineNames[value] }.first ?? value)
                return ""
            }
            if action == "machine-signin-term" {
                guard !openingTerminal else { return "" }
                let parts = value.split(separator: "\u{1f}", maxSplits: 1).map(String.init)
                guard parts.count == 2 else { return "" }
                openingTerminal = true
                defer { openingTerminal = false }
                let label = rows.compactMap { $0.machine?.machineNames[parts[0]] }.first ?? parts[0]
                try await client.terms.openMachineSignin(parts[0], provider: parts[1], name: "\(parts[1]) · \(label)")
                return ""
            }
            let reply: DMachinesActReply = try await client.call("machines.page.act", ["action": action, "value": value, "fields": sendFields])
            if let u = reply.url, !u.isEmpty { _ = DPageLocal.run("open-url", u) }
            await load()
            return ""
        } catch { await load(); return error.localizedDescription }
    }
}

struct DataMachinesSection: View {
    @Bindable var client: DataClient
    var highlighted: Bool = false
    /// Whether the Machines rows on this screen are where the bot's home is moved back from: they are drawn (the hub has the page), and
    /// they offer the press or have not been read yet (the presence's button is not drawn for a moment and then taken away).
    static func movesHome(_ client: DataClient) -> Bool { client.has("machines") && (!client.machines.loaded || client.machines.offersMoveHome) }
    private var filteredRows: [DVoiceRow] {
        client.machines.rows.filter { r in
            if let vm = r.machine?.vm, !vm.isEmpty { return true }
            let low = r.label.lowercased()
            let isEnt = low.contains("enterprise") || r.buttons.contains(where: { $0.action == "enterprise-login" })
            return !isEnt
        }
    }
    var body: some View {
        if client.machines.openingTerminal {
            HStack(spacing: 8) {
                ProgressView()
                Text(Tr.t("Connecting")).dmono(12).foregroundStyle(BackplaneDesign.dim)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 8)
        }
        DPageRows(title: Tr.t("Machines"), idPrefix: "machines", rows: filteredRows, empty: Tr.t("Not connected"), highlighted: highlighted) { _, b, fields in
            await client.machines.act(action: b.action, value: b.value, fields: fields)
        }
        // read again when the bot's presence changed (its home moved): the rows name where it runs, and no push carries them
        .task(id: "\(client.conn)-\(client.presence?.revision ?? "")") { if client.conn == .online { await client.machines.load() } }
        // while a sign-in there runs, its link, code and screen change without a press: the page is read again every 2 s, as the desktop redraws
        .task(id: "\(client.conn)-\(client.machines.busy)") {
            while client.conn == .online, client.machines.busy, !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 2_000_000_000)
                if Task.isCancelled { break }
                await client.machines.load()
            }
        }
    }
}

/// `machines.page`: the rows, and whether they change by themselves now.
struct DMachinesPage: Decodable {
    var rows: [[String: Any]]
    var busy: Bool
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: K.self)
        rows = (try c.decode(DJSON.self, forKey: .rows)).value as? [[String: Any]] ?? []
        busy = (try? c.decode(Bool.self, forKey: .busy)) ?? false
    }
    enum K: String, CodingKey { case rows, busy }
}

private struct DMachinesActReply: Decodable {
    var url: String?
}
