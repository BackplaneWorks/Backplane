import Foundation

// The System tab's list (mirrors Android `ViewerSystem.kt` and web `system-pane.ts`): a project's multi-board systems, from `viewer.files`' `systems`
// (host kicad/system.rs). The hub decides what is missing, what lies outside the project's folder and what can be opened.

struct DSystemBoard: Decodable, Equatable {
    var title: String
    var path: String
    /// Its path from the project's folder; "" when it cannot be opened from here.
    var rel: String
    var placed: Int
    var missing: Bool
    var outside: Bool
    enum CodingKeys: String, CodingKey { case title, path, rel, placed, missing, outside }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        func s(_ k: CodingKeys) -> String { (try? c.decode(String.self, forKey: k)) ?? "" }
        func b(_ k: CodingKeys) -> Bool { (try? c.decode(Bool.self, forKey: k)) ?? false }
        title = s(.title); path = s(.path); rel = s(.rel)
        placed = (try? c.decode(Int.self, forKey: .placed)) ?? 0
        missing = b(.missing); outside = b(.outside)
    }
    var opens: Bool { !missing && !outside && !rel.isEmpty }
    var name: String { placed > 1 ? "\(title) ×\(placed)" : title }
    /// Its row's accessibility id: two systems can have the same board.
    func rowId(system: Int) -> String { "data.system.\(system).board.\(path)" }
    /// What its row says at its end; "" for one that opens.
    var note: String { missing ? Tr.k("gpui.c.system.missing") : outside ? Tr.k("gpui.c.system.outside") : "" }
}

struct DSystemUnread: Decodable, Equatable {
    var file: String
    var why: String
}

/// A multi-board schematic with its 3D assembly, or one of the two alone.
struct DBoardSystem: Decodable, Equatable {
    var title: String
    var sch: String
    var asm: String
    var asmMissing: Bool
    /// The assembly's path from the project's folder; "" when it cannot be opened from here.
    var asmRel: String
    /// Files that could not be read, each with the hub's code for why.
    var unread: [DSystemUnread]
    var boards: [DSystemBoard]
    enum CodingKeys: String, CodingKey { case title, sch, asm, asmMissing = "asm_missing", asmRel = "asm_rel", unread, boards }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        func s(_ k: CodingKeys) -> String { (try? c.decode(String.self, forKey: k)) ?? "" }
        title = s(.title); sch = s(.sch); asm = s(.asm); asmRel = s(.asmRel)
        asmMissing = (try? c.decode(Bool.self, forKey: .asmMissing)) ?? false
        unread = (try? c.decode([DSystemUnread].self, forKey: .unread)) ?? []
        boards = (try? c.decode([DSystemBoard].self, forKey: .boards)) ?? []
    }
    var paths: String { [sch, asm].filter { !$0.isEmpty }.joined(separator: " · ") }
    /// What is wrong with it, a line each. The boards say it in their own rows.
    var troubles: [String] {
        let files = unread.map { u in
            let why = u.why == "cut" ? Tr.k("gpui.c.system.cut") : u.why == "other" ? Tr.k("gpui.c.system.other") : Tr.k("gpui.c.system.closed")
            return Tr.gpui_c_system_unread(file: u.file, why: why)
        }
        return files + (asmMissing ? [Tr.gpui_c_system_asm_missing(file: asm)] : [])
    }
}
