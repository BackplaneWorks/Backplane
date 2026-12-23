import AppIntents
import Foundation

// The widgets a person can pick, on the Home Screen and by voice, from every paired hub.
struct WidgetEntity: AppEntity {
    static var typeDisplayRepresentation: TypeDisplayRepresentation { "Widget" }
    static var defaultQuery = WidgetEntityQuery()
    var id: String   // "<hub>|<widget>"
    var title: String
    var place: String
    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(title)", subtitle: "\(place)") }
    static func parts(_ id: String) -> (hub: String, widget: String) { let p = id.split(separator: "|", maxSplits: 1).map(String.init); return (p.first ?? "", p.count > 1 ? p[1] : "") }
}
struct WidgetEntityQuery: EntityQuery {
    func suggestedEntities() async throws -> [WidgetEntity] { await Self.all() }
    func entities(for ids: [String]) async throws -> [WidgetEntity] {
        let all = await Self.all()
        // one whose hub is away keeps its place, or the widget would lose what it was set to
        return ids.map { id in all.first { $0.id == id } ?? WidgetEntity(id: id, title: WidgetEntity.parts(id).widget, place: "") }
    }
    func defaultResult() async -> WidgetEntity? { await Self.all().first }
    static func all() async -> [WidgetEntity] {
        let s = SurfaceVault.share
        return await withTaskGroup(of: [WidgetEntity].self) { g in
            for h in s.hubs { g.addTask { await WidgetStore.list(h, hidden: s.hidden.contains(h.key)).map { WidgetEntity(id: h.key + "|" + $0.id, title: $0.isPrivate ? Tr.k("surface.widget.hidden") : $0.title, place: h.name) } } }
            var out: [WidgetEntity] = []; for await x in g { out += x }; return out.sorted { $0.title < $1.title }
        }
    }
}
enum WidgetStore {
    private struct List: Decodable { var widgets: [HubWidget] }
    private struct One: Decodable { var widget: HubWidget; var glance: Glance? }
    /// A Focus on this phone that hides names has the hub hide them.
    private static var hush: [String: Any] { SurfaceVault.focus.hide ? ["private": true] : [:] }
    static func list(_ h: SurfaceHub, hidden: Bool) async -> [HubWidget] {
        if let d = try? await HubWire.call(h.socket, "widgets.list", hush, seconds: 6), let l = try? JSONDecoder().decode(List.self, from: d) { SurfaceVault.remember(h.key, widgets: l.widgets); return l.widgets }
        return hidden || SurfaceVault.focus.hide ? [] : SurfaceVault.widgets(h.key)
    }
    enum Got { case live(HubWidget, Glance?), old(HubWidget, Glance?), gone }
    static func one(_ h: SurfaceHub, _ id: String, hidden: Bool) async -> Got {
        do {
            let r = try JSONDecoder().decode(One.self, from: try await HubWire.call(h.socket, "widgets.get", ["id": id].merging(hush) { a, _ in a }, seconds: 6))
            SurfaceVault.remember(h.key, widgets: SurfaceVault.widgets(h.key).filter { $0.id != id } + [r.widget])
            return .live(r.widget, r.glance)
        } catch is HubWire.Refused { return .gone } catch {
            guard !hidden, !SurfaceVault.focus.hide, let w = SurfaceVault.widgets(h.key).first(where: { $0.id == id }) else { return .old(HubWidget(id: id, title: ""), nil) }
            return .old(w, SurfaceVault.remembered(h.key))
        }
    }
}
