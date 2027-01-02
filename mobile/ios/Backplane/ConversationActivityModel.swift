import Foundation

// What the line over the composer says. A conversation has at most one: the most urgent thing in words, the rest as counts, all of it in the sheet a tap
// opens. With nothing going on there is no line, and the conversation has its height. No SwiftUI here: Tests/ConversationActivityModelTests.swift runs it.

struct ConversationActivity: Equatable {
    /// In the order of what the person would want to know first.
    enum Kind: Int, Comparable, CaseIterable {
        /// The agent waits for an answer, and the card that asks is out of sight.
        case asks
        /// A message that did not go.
        case refused
        case queue
        /// Other threads wait for an answer.
        case elsewhere
        case work, plan, context
        static func < (a: Kind, b: Kind) -> Bool { a.rawValue < b.rawValue }
    }

    struct Facts: Equatable {
        /// What is asked, when its card is not on the screen ("" for none).
        var asks = ""
        /// The waiting messages' first lines, the next to go first.
        var queue: [String] = []
        /// How many of them did not go.
        var refused = 0
        /// The other threads that wait for an answer, by title.
        var elsewhere: [String] = []
        /// What runs beside the turn, by name.
        var work: [String] = []
        /// The plan mode's phase ("" or "off" for none).
        var plan = ""
        /// How full the context is, in percent.
        var context: Int?
    }

    /// From here the context is worth a line: below it, the ring round the model says it.
    static let contextFull = 85

    let lead: Kind
    /// The others, by urgency: an icon and a count each.
    let rest: [Kind]

    init?(_ f: Facts) {
        let on = Kind.allCases.filter { kind in
            switch kind {
            case .asks: !f.asks.isEmpty
            case .refused: f.refused > 0
            case .queue: f.queue.count > f.refused
            case .elsewhere: !f.elsewhere.isEmpty
            case .work: !f.work.isEmpty
            case .plan: !f.plan.isEmpty && f.plan != "off"
            case .context: (f.context ?? 0) >= Self.contextFull
            }
        }
        guard let first = on.first else { return nil }
        lead = first
        rest = Array(on.dropFirst())
    }
}

/// A model as people say it: "claude-opus-5-6" is "Opus 5.6". A name it does not know the shape of stays as it is.
enum ModelWords {
    /// From the hub's chip ("claude / claude-opus-5-6 / high", or "Opus 5.6 · 40%").
    static func short(chip: String) -> String {
        let fields = chip.components(separatedBy: " / ")
        let model = fields.count > 1 ? fields[1] : chip.components(separatedBy: " · ")[0]
        return short(model: model)
    }

    static func short(model: String) -> String {
        let name = model.trimmingCharacters(in: .whitespaces)
        guard !name.isEmpty, name != "default", !name.contains(" "), !name.contains("/") else { return name == "default" ? "" : name }
        var words = name.split(separator: "-").map(String.init)
        if words.count > 1, words[0] == "claude" { words.removeFirst() }
        // a date at the end is a build, not a name
        if words.count > 1, let last = words.last, last.count == 8, Int(last) != nil { words.removeLast() }
        var out: [String] = []
        for w in words {
            let digits = !w.isEmpty && w.allSatisfy(\.isNumber)
            if digits, let last = out.last, last.last?.isNumber == true, last.allSatisfy({ $0.isNumber || $0 == "." }) { out[out.count - 1] = last + "." + w }
            else if w.lowercased() == "gpt" { out.append("GPT") }
            else { out.append(w.prefix(1).uppercased() + w.dropFirst()) }
        }
        return out.joined(separator: " ")
    }
}
