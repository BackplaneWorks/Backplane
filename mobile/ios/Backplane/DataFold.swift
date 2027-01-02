import Foundation

// A thread's rows as the desktop draws them: a run of thoughts, tool calls and design steps is one row, opened with a tap (the hub's present/thread.rs `entries`, whose
// words test/mobile/fold_labels.json holds this file to; scripts/mobile/fold-check.sh runs it). The same as the Android app's DataFold.kt. Pure: entries in, rows out.
struct DFold: Equatable, Identifiable {
    var id: String          // the run's first entry
    var items: [DEntry]
    var label: String
    var live: Bool
}

enum DRow: Equatable, Identifiable {
    case entry(DEntry)
    case fold(DFold)
    var id: String { switch self { case .entry(let e): e.id; case .fold(let f): "fold:" + f.id } }
    var at: Int { switch self { case .entry(let e): e.at; case .fold(let f): f.items.first?.at ?? 0 } }
}

enum DataFold {
    // Same estimate as desktop and Web. A closed thought shows one line,
    // a tool preview at most three. Expanded details have their own control.
    static func detailLines(_ text: String) -> Int {
        var lines = 1, column = 0
        for c in text.unicodeScalars {
            if c == "\n" { lines += 1; column = 0 }
            else {
                if column == 64 { lines += 1; column = 0 }
                column += 1
            }
            if lines >= 8 { break }
        }
        return lines
    }

    static func needsCollapse(_ items: [DEntry]) -> Bool {
        items.count >= 5 || items.reduce(0) { $0 + (isThought($1) ? 1 : min(3, detailLines($1.text))) } >= 8
    }

    static func toggle(_ key: String, in open: inout Set<String>) {
        open.formSymmetricDifference([key])
    }

    static func isThought(_ e: DEntry) -> Bool {
        e.kind == "note" && (e.tone == "thinking" || (e.folds && e.tone.isEmpty))
    }

    private static func hasContent(_ e: DEntry) -> Bool {
        e.ask != nil || e.push != nil || !e.card.isEmpty || !e.attachments.isEmpty ||
        !e.images.isEmpty || !e.attached.isEmpty || !e.files.isEmpty || !e.refs.isEmpty
    }

    static func folds(_ e: DEntry) -> Bool {
        (e.kind == "tool" || e.kind == "step" || isThought(e)) && e.tone != "error" && !hasContent(e)
    }

    private static func calls(_ n: Int) -> String { "\(n) tool \(n == 1 ? "call" : "calls")" }
    private static func steps(_ n: Int) -> String { "\(n) design \(n == 1 ? "change" : "changes")" }

    static func label(_ run: [DEntry], live: Bool) -> String {
        let tools = run.filter { $0.kind == "tool" }
        let d = run.filter { $0.kind == "step" }.count
        var parts: [String] = []
        if run.contains(where: isThought) { parts.append("thinking") }
        if !tools.isEmpty { parts.append(calls(tools.count)) }
        if let last = tools.last, live, run.last.map(isThought) != true {
            let name = last.tool?.name ?? ""
            let firstLine = last.text.split(separator: "\n", omittingEmptySubsequences: false).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty } ?? ""
            let first = String(firstLine.prefix(160))
            let what = name == "To-do" || first.isEmpty ? name : first
            if d > 0 { parts.append(steps(d)) }
            parts.append("running: " + what)
        } else {
            var names: [String] = []
            for t in tools {
                if let n = t.tool?.name, n != "To-do", !names.contains(n) { names.append(n) }
                if names.count > 3 { break }
            }
            if !names.isEmpty { parts.append(names.prefix(3).joined(separator: ", ") + (names.count > 3 ? ", …" : "")) }
            if d > 0 { parts.append(steps(d)) }
        }
        return parts.joined(separator: " · ")
    }

    /// A thought shut (data/1 `folds`): its first line with words, " …" when more follows (the desktop's screens/thought.rs `head_line`; test/mobile/thought_lines.json).
    static func thoughtLine(_ text: String) -> String {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let first = t.components(separatedBy: .newlines).map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty } ?? ""
        return first.count < t.count ? first + " …" : first
    }

    /// `running`: the thread's turn runs, so a run at the very end of the thread is still growing. `split`: runs the reader opened, by first
    /// entry; older entries that arrive before one fold on their own, so the open run keeps its id, its state and its place.
    static func rows(_ all: [DEntry], running: Bool, split: Set<String> = []) -> [DRow] {
        // Older snapshots cleared the live flag but kept the synthetic ID.
        // A :stopped message was committed when the turn was interrupted.
        let entries = all.filter { e in
            let partial = e.kind == "assistant" && (e.live || (e.id.hasPrefix("live:") && !e.id.hasSuffix(":stopped")))
            let blank = e.kind == "assistant" && e.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !hasContent(e)
            return !e.agentOnly && !partial && !blank
        }
        var out: [DRow] = []; var i = 0
        while i < entries.count {
            guard folds(entries[i]) else { out.append(.entry(entries[i])); i += 1; continue }
            var j = i
            while j < entries.count, folds(entries[j]), j == i || !split.contains(entries[j].id) { j += 1 }
            let run = Array(entries[i..<j]); let live = running && j == entries.count
            out.append(.fold(DFold(id: run[0].id, items: run, label: label(run, live: live), live: live)))
            i = j
        }
        return out
    }
}
