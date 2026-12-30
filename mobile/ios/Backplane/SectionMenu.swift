import Foundation

// A sections project row's menu, the hub's (native/host/src/present/sections.rs `project_menu`): Pin, New swarm, Rename, Badge, Open folder,
// Move to group (the other groups, then New group…), Archive, Remove project. The hub decides the items and their order; the app draws them.

/// One item: `id` says what it does here, `value` what it acts on, `sub` Move to group's list; `confirm` asks first (Remove).
struct DMenuItem: Codable, Equatable, Identifiable {
    var id: String; var label: String; var action: String; var value: String; var confirm: Bool; var sub: [DMenuItem]
    enum CodingKeys: String, CodingKey { case id, label, action, value, confirm, sub }
    init(id: String, label: String, action: String = "", value: String = "", confirm: Bool = false, sub: [DMenuItem] = []) {
        self.id = id; self.label = label; self.action = action; self.value = value; self.confirm = confirm; self.sub = sub
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        func s(_ k: CodingKeys) -> String { (try? c.decode(String.self, forKey: k)) ?? "" }
        id = s(.id); label = s(.label); action = s(.action); value = s(.value)
        confirm = (try? c.decode(Bool.self, forKey: .confirm)) ?? false; sub = (try? c.decode([DMenuItem].self, forKey: .sub)) ?? []
    }
    /// A chat's Move to project… (`id` "move") or thread's Move to machine… (`id` "move_machine"): its `sub` sends `sidebar.act`.
    static let moveProject = "row-move-project"
    static let moveMachine = "row-move-machine"
    /// Move to folder… (`id` "file"): its `sub` is the project's folders (each a `thread-file`), then New folder… (`isNewFolder`), which asks its name here.
    private static let lists: Set<String> = ["move", "move_machine", "file"]
    var isMove: Bool { Self.lists.contains(id) && !sub.isEmpty }
    /// A thread row's menu: the hub's items that have words; Move to project… / machine… / folder… only while there is a target.
    static func thread(_ menu: [DMenuItem]) -> [DMenuItem] { menu.filter { !$0.label.isEmpty && (!lists.contains($0.id) || !$0.sub.isEmpty) } }
    static let threadFile = "thread-file"
    static let folderNew = "folder-new"
    var isNewFolder: Bool { id == "new-folder" }
    /// Remove from folder: a `sidebar.act` like the folders of the list, not a `thread.act`.
    var isUnfile: Bool { id == "unfile" && action == Self.threadFile && !value.isEmpty }
    /// What `sidebar.act` `folder-new` takes: New folder…'s value is "<project>" or "<project>\u{1f}<thread>", and the name goes between. nil without a name.
    func folderNamed(_ name: String) -> String? {
        let sep: Character = "\u{1f}"
        let n = String(name.filter { $0 != sep }).trimmingCharacters(in: .whitespacesAndNewlines)
        var at = value.split(separator: sep, maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
        guard !n.isEmpty, let project = at.first, !project.isEmpty else { return nil }
        at.insert(n, at: 1)
        return at.filter { !$0.isEmpty }.joined(separator: String(sep))
    }
    /// What a phone's long press lists: the hub's menu without Open folder (the folder is on the hub's machine) and New swarm when swarms are off.
    static func phone(_ menu: [DMenuItem], swarms: Bool) -> [DMenuItem] { menu.filter { $0.id != "open" && (swarms || $0.id != "swarm") && !$0.label.isEmpty } }
}


/// A reply belongs to one request, even if Done was opened, closed and opened again.
struct ProjectPageRead<Page> {
    private var generation = 0
    private(set) var page: Page?
    private(set) var failed = false

    mutating func begin() -> Int {
        generation += 1
        failed = false
        return generation
    }

    mutating func finish(_ request: Int, _ reply: Page?) {
        guard request == generation else { return }
        page = reply
        failed = reply == nil
    }

    mutating func fail(_ request: Int) {
        if request == generation { failed = true }
    }
}

enum ProjectNoteRead: Equatable {
    case loading, ready(String), failed(String)

    var needsRead: Bool {
        if case .ready = self { return false }
        return true
    }
}
