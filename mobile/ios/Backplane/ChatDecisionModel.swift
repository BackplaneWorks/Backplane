import Foundation

/// What a card that asks something says and in which order its answers stand. No SwiftUI here (ChatDecisionModelTests).
enum ChatDecisionModel {
    /// An approval's words from the hub are "Tool: what it would do". Apart, the tool makes the question and the rest is shown as code.
    /// Words that are not of that form (a sentence with a colon, a question over several lines) stay whole.
    static func split(_ question: String) -> (tool: String, detail: String)? {
        guard let colon = question.range(of: ": ") else { return nil }
        let tool = String(question[..<colon.lowerBound])
        guard !tool.isEmpty, tool.count <= 48, !tool.contains(where: { $0.isWhitespace }) else { return nil }
        let detail = question[colon.upperBound...].trimmingCharacters(in: .whitespacesAndNewlines)
        return detail.isEmpty ? nil : (tool, detail)
    }

    enum Role: Equatable { case yes, no, other }
    /// What an answer's id means; any other id is the agent's own words.
    static func role(_ id: String) -> Role {
        switch id {
        case "accept", "implement", "allow_once": .yes
        case "deny", "decline", "dismiss", "notnow": .no
        default: .other
        }
    }

    /// The answers of a card that is answered with a button: yes and no side by side (no at the leading edge, yes under the thumb),
    /// the rest in their order on lines of their own. nil when nothing among them is a plain yes: then they are a list of choices.
    static func split(ids: [String]) -> (pair: [String], rest: [String])? {
        guard let yes = ids.first(where: { role($0) == .yes }) else { return nil }
        let no = ids.first { role($0) == .no }
        let pair = [no, yes].compactMap { $0 }
        return (pair, ids.filter { !pair.contains($0) })
    }

    /// A command longer than this is shown by its first lines and opened with a button, so what is cut is always said.
    static let commandLines = 8
    static func isLong(_ command: String) -> Bool {
        var lines = 1, column = 0
        for c in command {
            if c == "\n" { lines += 1; column = 0 } else { column += 1; if column > 40 { lines += 1; column = 1 } }
            if lines > commandLines { return true }
        }
        return false
    }

    /// The answer of several ticks and typed words, in the order the card shows them.
    static func combined(_ options: [String], selected: Set<String>, typed: String) -> String {
        var parts = options.filter(selected.contains)
        let extra = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        if !extra.isEmpty && !parts.contains(extra) { parts.append(extra) }
        return parts.joined(separator: ", ")
    }
}
