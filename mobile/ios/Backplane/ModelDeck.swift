import Foundation

// The full model picker's facts and rules: every agent with its models in one answer of the hub (`thread.picker`), what the thread is on now, and the draft
// a person puts together. A draft is the sheet's alone; `Set` sends it whole. No UIKit and no SwiftUI here: Tests/ModelDeckTests.swift runs it on
// test/mobile/model_deck_cases.json, which Android (ModelDeck.kt) and the web (model-deck.ts) read too.

struct DeckOption: Equatable {
    var value: String, label: String, note = "", cost = ""
}

struct DeckModel: Equatable, Identifiable {
    var provider: String, value: String
    /// "Opus 5.5"; "" for the agent's own default, which the sheet names.
    var name: String
    /// What its agent says beside the name: the exact id ("claude-opus-5-5") or a sentence ("Fast, go-to model for everyday work.").
    var sub: String
    var ok = true, why = ""
    /// The levels it takes, "" (auto) first; none when it takes no effort.
    var efforts: [DeckOption] = []
    /// The speeds past Normal with Normal first; none when it has only the one.
    var speeds: [DeckOption] = []
    var key: String { provider + "/" + value }
    var id: String { key }
}

struct DeckAgent: Equatable, Identifiable {
    var id: String
    var ok = true, why = ""
    /// An old CLI's "update needed", still offered.
    var update = ""
    var models: [DeckModel] = []
    /// False when the hub (an older one) lists another agent's models only when asked for that agent.
    var listed = true
}

/// A model with its effort and speed, the approvals and the account.
struct DeckPick: Equatable {
    var provider = "", model = "", effort = "", speed = "", runtime = "", account = ""
    var key: String { provider + "/" + model }
}

/// A row that is no model: an approval level, an account, a usage window to read.
struct DeckRow: Decodable, Equatable, Identifiable {
    var label: String, value: String, note: String, why: String, on: Bool, ok: Bool
    var id: String { value + "|" + label }
    enum CodingKeys: String, CodingKey { case label, value, note, why, on, ok }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        func s(_ k: CodingKeys) -> String { (try? c.decode(String.self, forKey: k)) ?? "" }
        value = s(.value); label = s(.label).isEmpty ? s(.value) : s(.label); note = s(.note); why = s(.why)
        on = (try? c.decode(Bool.self, forKey: .on)) ?? false; ok = (try? c.decode(Bool.self, forKey: .ok)) ?? true
    }
}

struct ModelDeck: Equatable {
    private(set) var agents: [DeckAgent] = []
    /// What is in force.
    private(set) var now = DeckPick()
    /// The starred models in the person's order; nil from a hub that keeps none.
    private(set) var stars: [DeckModel]?
    private(set) var approvals: [DeckRow] = []
    private(set) var accounts: [DeckRow] = []
    private(set) var usage: [DeckRow] = []

    func agent(_ id: String) -> DeckAgent? { agents.first { $0.id == id } }
    func model(_ p: DeckPick) -> DeckModel? { agent(p.provider)?.models.first { $0.value == p.model } ?? stars?.first { $0.key == p.key } }
    func starred(_ m: DeckModel) -> Bool { stars?.contains { $0.key == m.key } == true }

    /// A draft as it would be set: an effort or a speed its model does not take is the model's own, and the account is the one the thread's agent has.
    /// The draft keeps what was asked, so going through a model without "high" and back loses nothing.
    func settled(_ p: DeckPick) -> DeckPick {
        var out = p
        if let m = model(p) {
            if !m.efforts.contains(where: { $0.value == p.effort }) { out.effort = "" }
            if !m.speeds.contains(where: { $0.value == p.speed }) { out.speed = "" }
        }
        if p.provider != now.provider { out.account = "" }
        return out
    }
    func changed(_ p: DeckPick) -> Bool { let s = settled(p); return s != settled(now) }

    /// The agents that can be used first, each group in the hub's order.
    static func order(_ a: [DeckAgent]) -> [DeckAgent] { a.filter(\.ok) + a.filter { !$0.ok } }

    /// An older hub's answer for one agent, asked for by name, put into what is listed.
    mutating func add(_ id: String, from other: ModelDeck) {
        guard let a = other.agent(id), let i = agents.firstIndex(where: { $0.id == id }) else { return }
        agents[i].models = a.models; agents[i].listed = true
    }
    /// A star put on or taken off, before the hub's own list is back.
    mutating func star(_ m: DeckModel, _ on: Bool) {
        guard var s = stars else { return }
        s.removeAll { $0.key == m.key }
        if on { s.append(m) }
        stars = s
    }
    /// Only the stars of a newer answer.
    mutating func takeStars(_ other: ModelDeck) { stars = other.stars }

    /// What of `to` the hub is asked to change, for a hub that takes it whole: provider and model always, the rest when it differs or belongs to another model.
    func request(_ to: DeckPick) -> [String: String] {
        let t = settled(to)
        var p = ["provider": t.provider, "model": t.model, "effort": t.effort, "speed": t.speed]
        if t.runtime != now.runtime { p["runtime"] = t.runtime }
        return p
    }
    /// The same for an older hub, in the order that never leaves the thread on an agent with another one's model: agent and model in one, then the rest.
    func steps(_ to: DeckPick) -> [(action: String, value: String)] {
        let t = settled(to), n = settled(now), other = t.key != n.key
        var out: [(String, String)] = []
        if other { out.append(("switch", t.model)) }
        if t.effort != n.effort || t.provider != n.provider { out.append(("effort", t.effort)) }
        if t.speed != n.speed || t.provider != n.provider { out.append(("speed", t.speed)) }
        if t.runtime != n.runtime { out.append(("runtime", t.runtime)) }
        return out.map { (action: $0.0, value: $0.1) }
    }
}

// MARK: the hub's answer
extension ModelDeck: Decodable {
    private struct Level: Decodable {
        var value = "", label = "", note = "", cost = "", on = false
        enum K: String, CodingKey { case value, label, note, cost, on }
        init(from d: Decoder) throws {
            if let s = try? d.singleValueContainer().decode(String.self) { value = s; return }
            let c = try d.container(keyedBy: K.self)
            func s(_ k: K) -> String { (try? c.decode(String.self, forKey: k)) ?? "" }
            value = s(.value); label = s(.label); note = s(.note); cost = s(.cost); on = (try? c.decode(Bool.self, forKey: .on)) ?? false
        }
        var option: DeckOption { DeckOption(value: value, label: label.isEmpty ? value : label, note: note, cost: cost) }
    }
    private struct Row: Decodable {
        var value = "", label = "", note = "", why = "", on = false, ok = true, efforts: [Level]?, speeds: [Level]?
        enum K: String, CodingKey { case value, label, note, why, on, ok, efforts, speeds }
        init(from d: Decoder) throws {
            let c = try d.container(keyedBy: K.self)
            func s(_ k: K) -> String { (try? c.decode(String.self, forKey: k)) ?? "" }
            value = s(.value); label = s(.label); note = s(.note); why = s(.why)
            on = (try? c.decode(Bool.self, forKey: .on)) ?? false; ok = (try? c.decode(Bool.self, forKey: .ok)) ?? true
            efforts = try? c.decode([Level].self, forKey: .efforts); speeds = try? c.decode([Level].self, forKey: .speeds)
        }
    }
    private struct Agent: Decodable {
        var models: [Row] = [], efforts: [Level] = [], ok = true, why = "", update = ""
        enum K: String, CodingKey { case models, efforts, ok, why, update }
        init(from d: Decoder) throws {
            let c = try d.container(keyedBy: K.self)
            models = (try? c.decode([Row].self, forKey: .models)) ?? []; efforts = (try? c.decode([Level].self, forKey: .efforts)) ?? []
            ok = (try? c.decode(Bool.self, forKey: .ok)) ?? true; why = (try? c.decode(String.self, forKey: .why)) ?? ""; update = (try? c.decode(String.self, forKey: .update)) ?? ""
        }
    }
    private struct Section: Decodable {
        var action = "", choices: [Row] = [], rows: [DeckRow] = [], levels: [Level] = []
        enum K: String, CodingKey { case action, choices }
        init(from d: Decoder) throws {
            let c = try d.container(keyedBy: K.self)
            action = (try? c.decode(String.self, forKey: .action)) ?? ""
            choices = (try? c.decode([Row].self, forKey: .choices)) ?? []
            switch action {
            case "runtime", "account", "usage": rows = (try? c.decode([DeckRow].self, forKey: .choices)) ?? []
            case "effort", "speed": levels = (try? c.decode([Level].self, forKey: .choices)) ?? []
            default: break
            }
        }
    }
    private struct Star: Decodable {
        var provider = "", model = "", label = "", note = "", why = "", ok = true
        enum K: String, CodingKey { case provider, model, label, note, why, ok }
        init(from d: Decoder) throws {
            let c = try d.container(keyedBy: K.self)
            func s(_ k: K) -> String { (try? c.decode(String.self, forKey: k)) ?? "" }
            provider = s(.provider); model = s(.model); label = s(.label); note = s(.note); why = s(.why); ok = (try? c.decode(Bool.self, forKey: .ok)) ?? true
        }
    }
    private enum K: String, CodingKey { case sections, agents, favorites }

    /// "Opus 5.5 · claude-opus-5-5" is a name and what goes with it; a model without a name of its own goes by its id.
    private static func named(_ provider: String, _ value: String, _ words: String) -> (String, String) {
        let parts = words.components(separatedBy: " · ").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        if value.isEmpty { return ("", words == "default" ? "" : words) }
        guard let first = parts.first else { return (value, "") }
        let id = parts.count > 1 ? parts[1...].joined(separator: " · ") : value
        return (first, id == first ? "" : id)
    }

    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: K.self)
        let sections = (try? c.decode([Section].self, forKey: .sections)) ?? []
        let others = try? c.decode([String: Agent].self, forKey: .agents)
        func section(_ a: String) -> Section? { sections.first { $0.action == a } }
        let providers = section("provider")?.choices ?? [], models = section("model")?.choices ?? []
        let efforts = (section("effort")?.levels ?? []), speeds = (section("speed")?.levels ?? [])
        let on = providers.first { $0.on }?.value ?? ""
        approvals = section("runtime")?.rows ?? []; accounts = section("account")?.rows ?? []; usage = section("usage")?.rows ?? []
        now = DeckPick(provider: on, model: models.first { $0.on }?.value ?? "", effort: efforts.first { $0.on }?.value ?? "", speed: speeds.first { $0.on }?.value ?? "",
                       runtime: approvals.first { $0.on }?.value ?? "", account: accounts.first { $0.on }?.value ?? "")
        let ids = providers.map(\.value) + (others ?? [:]).keys.filter { k in !providers.contains { $0.value == k } }.sorted()
        agents = Self.order(ids.map { id in
            let p = providers.first { $0.value == id }, a = others?[id]
            var agent = DeckAgent(id: id, ok: a?.ok ?? p?.ok ?? true, why: a?.why ?? p?.why ?? "", update: a?.update ?? "")
            let base = a?.efforts.map(\.option) ?? []
            func levels(_ row: Row?) -> [DeckOption] {
                guard let own = row?.efforts else { return base }
                return own.map { l in base.first { $0.value == l.value } ?? DeckOption(value: l.value, label: l.value) }
            }
            // the thread's own agent: the list of its own account, as the sections have it; another agent's as `agents` has it
            if id == on, !models.isEmpty {
                agent.models = models.map { m in
                    let twin = a?.models.first { $0.value == m.value }
                    let (name, sub) = Self.named(id, m.value, m.value.isEmpty ? (m.note.isEmpty ? twin?.note ?? "" : m.note) : m.label != m.value || m.note.isEmpty ? m.label : m.note)
                    return DeckModel(provider: id, value: m.value, name: name, sub: sub, ok: m.ok && agent.ok, why: m.why,
                                     efforts: m.on ? efforts.map(\.option) : a == nil ? efforts.map(\.option) : levels(twin),
                                     speeds: m.on ? speeds.map(\.option) : twin?.speeds?.map(\.option) ?? [])
                }
            } else if let a {
                agent.models = a.models.map { m in
                    let (name, sub) = Self.named(id, m.value, m.note)
                    return DeckModel(provider: id, value: m.value, name: name, sub: sub, ok: m.ok && agent.ok, why: m.why, efforts: levels(m), speeds: m.speeds?.map(\.option) ?? [])
                }
            } else { agent.listed = !agent.ok }
            return agent
        })
        let all = agents
        stars = (try? c.decode([Star].self, forKey: .favorites))?.map { s in
            if var m = all.first(where: { $0.id == s.provider })?.models.first(where: { $0.value == s.model }) { if !s.ok { m.ok = false; m.why = s.why }; return m }
            let (name, sub) = Self.named(s.provider, s.model, s.note.isEmpty ? s.label : s.note)
            return DeckModel(provider: s.provider, value: s.model, name: name, sub: sub, ok: s.ok, why: s.why)
        }
    }
}
