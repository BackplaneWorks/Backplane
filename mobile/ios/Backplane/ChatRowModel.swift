import Foundation

/// What a conversation's rows decide without drawing anything: where the time is said, and the mark of each kind of work.
enum ChatRowModel {
    struct Mark: Equatable {
        var id: String
        var at: Int // ms
    }

    /// A pause this long starts a new stretch of the conversation.
    static let pause = 10 * 60 * 1000

    /// The rows the time stands over: the first one of a stretch and the first one of a day. While older messages are still to come
    /// (`hasOlder`) the top row is not known to be a first one, so it has none that would go again when they arrive.
    static func stamped(_ rows: [Mark], hasOlder: Bool, calendar: Calendar = .current) -> Set<String> {
        var out: Set<String> = []
        var last = 0
        for r in rows where r.at > 0 {
            if last == 0 {
                if !hasOlder { out.insert(r.id) }
            } else if r.at - last >= pause || !sameDay(last, r.at, calendar) {
                out.insert(r.id)
            }
            last = max(last, r.at)
        }
        return out
    }

    private static func sameDay(_ a: Int, _ b: Int, _ calendar: Calendar) -> Bool {
        calendar.isDate(Date(timeIntervalSince1970: Double(a) / 1000), inSameDayAs: Date(timeIntervalSince1970: Double(b) / 1000))
    }

    /// One entry, as far as `once` needs it.
    struct Line {
        enum Kind { case user, reply, ask, tool, turnError, other }
        var id: String
        var kind: Kind
        var words = "" // a tool's name, or what a reply or an error says
    }
    /// What the hub writes for a turn that failed without a word (present/thread.rs).
    static let noReason = "The turn ended with an error; the agent gave no reason."

    /// What is said twice is shown once. `gone`: a call that only put the question or the plan whose card stands in the same turn, and a turn's
    /// error that adds nothing to the reply before it. `failed`: the replies that are such an error. (`window.rs` api_err knows them by the same words.)
    static func once(_ lines: [Line]) -> (gone: Set<String>, failed: Set<String>) {
        var gone: Set<String> = [], failed: Set<String> = []
        var asking: [String] = [], carded = false, reply: Line?
        for l in lines {
            switch l.kind {
            case .user: asking = []; carded = false; reply = nil
            case .ask:
                gone.formUnion(asking); asking = []; carded = true
            case .tool:
                guard ["askuserquestion", "exitplanmode"].contains(l.words.lowercased()) else { continue }
                if carded { gone.insert(l.id); carded = false } else { asking.append(l.id) }
            case .reply: reply = l
            case .turnError:
                guard let r = reply, r.words.hasPrefix("API Error") else { continue }
                if l.words == noReason || r.words.contains(l.words) { gone.insert(l.id); failed.insert(r.id) }
                else if l.words.contains(r.words) { gone.insert(r.id) } // the same with a hint how to go on
            case .other: break
            }
        }
        return (gone, failed)
    }

    /// The SF Symbol of a tool, by what it does to the project. Every agent names its tools its own way; an unknown one is a plain wrench.
    static func symbol(tool name: String) -> String {
        let n = name.lowercased()
        func has(_ words: String...) -> Bool { words.contains { n.contains($0) } }
        if n == "to-do" || has("todo", "plan") { return "checklist" }
        if n == "agent" || n == "task" || has("delegate", "subagent", "thread_") { return "person.2" }
        if has("bash", "shell", "exec", "terminal", "command") { return "terminal" }
        if has("edit", "write", "patch", "replace") { return "pencil" }
        if has("browser", "preview", "web", "fetch", "http") { return "globe" }
        if has("grep", "glob", "search", "find") { return "magnifyingglass" }
        if has("kicad", "pcb", "schematic") { return "cpu" }
        if has("solidcraft", "blender", "freecad", "step") { return "cube" }
        if has("read", "view", "cat", "list", "ls") { return "doc.text" }
        return "wrench.and.screwdriver"
    }

    /// The mark of a run: its one kind of work, the work of the moment while it runs, or a stack when it did several things.
    static func symbol(tools: [String], steps: Int, live: Bool) -> String {
        if live, let last = tools.last { return symbol(tool: last) }
        let kinds = Set(tools.map(symbol(tool:)))
        if kinds.isEmpty { return steps > 0 ? "square.and.pencil" : "brain" }
        return kinds.count == 1 && steps == 0 ? kinds.first! : "square.stack.3d.up"
    }

    /// The hub's words in capitals ("NEEDS YOU", "3 UPDATES") as a sentence has them. Words that are not all capitals, and a short one
    /// that is a name ("PR"), stay as they are.
    static func sentence(_ words: String) -> String {
        guard words == words.uppercased(), words.count > 3 else { return words }
        let low = words.lowercased()
        guard let i = low.firstIndex(where: \.isLetter), i == low.startIndex else { return low }
        return low.prefix(1).uppercased() + low.dropFirst()
    }
}
