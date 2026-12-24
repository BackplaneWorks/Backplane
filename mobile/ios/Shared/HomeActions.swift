import Foundation

// The menu on the app's icon: Talk and New thread are always there (Info.plist), Needs you and Resume follow the hubs. A name or a count is shown only when it is known to be
// right now and may be seen.
struct HomeAction: Equatable {
    var kind: String
    var title: String
    var subtitle = ""
    var icon: String
    var info: [String: String] = [:]
}
struct LastProject: Codable, Equatable { var hub: String; var id: String; var title: String }
enum HomeActions {
    /// The project last worked in, on any hub that answers: its newest thread with a project.
    static func last(_ o: Overview) -> LastProject? {
        let rows = (o.threads + o.recent).filter { r in !r.row.projectId.isEmpty && o.hubs.contains { $0.key == r.hub && $0.live } }
        return rows.max { ($0.row.at, $1.id) < ($1.row.at, $0.id) }.map { LastProject(hub: $0.hub, id: $0.row.projectId, title: $0.row.project) }
    }
    static func dynamic(_ o: Overview, last: LastProject?, hidden: Bool) -> [HomeAction] {
        // one hub that did not answer makes the count a guess
        let known = !o.hubs.isEmpty && o.hubs.allSatisfy(\.live), hide = hidden || o.streamer
        var out = [HomeAction(kind: "needs", title: Tr.k("surface.needs"), subtitle: known && !hide && o.pendingCount > 0 ? Tr.surface_needs_waiting(n: o.pendingCount) : "", icon: "hand.raised.fill")]
        if let last, !last.id.isEmpty { out.append(HomeAction(kind: "resume", title: Tr.k("surface.quick.resume"), subtitle: hide ? "" : last.title, icon: "folder.fill", info: ["hub": last.hub, "project": last.id, "title": hide ? "" : last.title])) }
        return out
    }
    static func route(_ kind: String, _ info: [String: String] = [:]) -> SurfaceRoute? {
        switch kind {
        case "talk": .talk(hub: "", thread: "")
        case "needs": .needs
        case "new": .compose
        case "resume": (info["project"] ?? "").isEmpty ? nil : .project(hub: info["hub"] ?? "", id: info["project"] ?? "", title: info["title"] ?? "")
        default: nil
        }
    }
}
