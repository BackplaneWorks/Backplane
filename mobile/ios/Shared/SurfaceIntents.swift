import AppIntents
import Foundation
import SwiftUI
import WidgetKit

// The buttons on widgets and controls. They run in whichever process drew them, act through the vault's hubs, and say a failure on the widget itself: nothing looks
// done before the hub has answered.

@MainActor
enum SurfaceRouter {
    private static var waiting: SurfaceRoute?
    static var take: ((SurfaceRoute) -> Void)? { didSet { if let w = waiting, let take { waiting = nil; take(w) } } }
    static func go(_ r: SurfaceRoute) { if let take { take(r) } else { waiting = r } }
}

/// What the last press on a widget came to, shown on it for a minute.
struct SurfaceNote: Codable, Hashable {
    var text: String; var bad: Bool; var at: Date
    /// `stop`: the thread a second press ends.
    static func put(_ widget: String, _ text: String, bad: Bool, stop: String = "") {
        let n = SurfaceNote(text: text, bad: bad, at: .now)
        SurfaceVault.write("note", stop.isEmpty ? ["": n, widget: n] : ["": n, widget: n, "stop": SurfaceNote(text: stop, bad: true, at: .now)])
    }
    static func of(_ widget: String) -> SurfaceNote? { SurfaceVault.read("note", [String: SurfaceNote].self)?[widget].flatMap { $0.at.timeIntervalSinceNow > -60 ? $0 : nil } }
    static func clear() { SurfaceVault.write("note", [String: SurfaceNote]?.none) }
}

/// A press that changes the widget itself: a tick, a switch, a value. Fine on a locked phone.
struct WidgetTap: AppIntent {
    static var title: LocalizedStringResource = "Widget button"
    static var isDiscoverable: Bool { false }
    @Parameter(title: "Hub") var hub: String
    @Parameter(title: "Widget") var widget: String
    /// The action as the blueprint gives it, filled, as JSON.
    @Parameter(title: "Action") var action: String
    init() {}
    init(_ hub: String, _ widget: String, _ action: [String: JSONValue]) {
        self.hub = hub; self.widget = widget
        self.action = (try? JSONEncoder().encode(action)).map { String(decoding: $0, as: UTF8.self) } ?? "{}"
    }
    func perform() async throws -> some IntentResult {
        guard !["prompt", "refresh"].contains(WidgetPress.what(action)) else { return .result() } // those need `WidgetSend`
        await WidgetPress.run(hub, widget, action); return .result()
    }
}
/// A press that writes to an agent. Whoever holds a locked phone cannot do that: iOS asks for its owner first.
struct WidgetSend: AppIntent {
    static var title: LocalizedStringResource = "Send from widget"
    static var isDiscoverable: Bool { false }
    static var authenticationPolicy: IntentAuthenticationPolicy { .requiresLocalDeviceAuthentication }
    @Parameter(title: "Hub") var hub: String
    @Parameter(title: "Widget") var widget: String
    @Parameter(title: "Action") var action: String
    init() {}
    init(_ hub: String, _ widget: String, _ action: [String: JSONValue]) { self.hub = hub; self.widget = widget; self.action = WidgetTap(hub, widget, action).action }
    func perform() async throws -> some IntentResult { await WidgetPress.run(hub, widget, action); return .result() }
}
private enum WidgetPress {
    static func read(_ action: String) -> [String: JSONValue]? { try? JSONDecoder().decode([String: JSONValue].self, from: Data(action.utf8)) }
    static func what(_ action: String) -> String { read(action)?["do"]?.text ?? "" }
    static func run(_ hub: String, _ widget: String, _ action: String) async {
        defer { WidgetCenter.shared.reloadAllTimelines() }
        guard let a = read(action) else { return }
        func t(_ k: String) -> String { a[k]?.text ?? "" }
        do {
            let h = try SurfaceHubs.hub(hub)
            switch t("do") {
            case "check": _ = try await HubWire.call(h.socket, "widgets.act", ["id": widget, "do": "check", "key": t("key"), "index": Int(t("index")) ?? -1, "text": t("text")])
            case "toggle": _ = try await HubWire.call(h.socket, "widgets.act", ["id": widget, "do": "toggle", "key": t("key")])
            case "set":
                let v: Any = switch a["value"] ?? .null { case .bool(let b): b; case .number(let n): n; default: t("value") }
                _ = try await HubWire.call(h.socket, "widgets.act", ["id": widget, "do": "set", "key": t("key"), "value": v])
            case "prompt":
                let g = await SurfaceHubs.glance(h).glance
                let to = t("thread").isEmpty ? g.bub?.thread ?? "" : t("thread")
                guard !to.isEmpty else { throw HubWire.Refused(message: Tr.k("surface.talk.nobody")) }
                try await SurfaceHubs.send(hub, thread: to, t("text"))
                SurfaceNote.put(widget, Tr.k("surface.sent"), bad: false); return
            case "refresh": // the numbers are read again below; when the widget says how, its maker is asked for new ones too
                if let w = SurfaceVault.widgets(hub).first(where: { $0.id == widget }), !w.how.isEmpty {
                    let g = await SurfaceHubs.glance(h).glance
                    let to = w.by.isEmpty ? g.bub?.thread ?? "" : w.by
                    if !to.isEmpty { try await SurfaceHubs.send(hub, thread: to, WidgetAsk.refresh(w)); SurfaceNote.put(widget, Tr.k("surface.widget.asked"), bad: false); return }
                }
            default: return
            }
            SurfaceNote.clear()
        } catch { SurfaceNote.put(widget, SurfaceError.text(error), bad: true) }
    }
}
/// What a widget's maker is told, in words any agent acts on.
enum WidgetAsk {
    static func refresh(_ w: HubWidget) -> String { "Refresh the phone widget \"\(w.title)\" (id `\(w.id)`): get fresh data and push it with widget_set {id, data}. How: \(w.how.isEmpty ? "as you made it" : w.how)" }
    static func make(_ text: String) -> String { "Make me a phone widget with widget_set: \(text)\nFill it with real data now, add a `small` and a `large` layout, and say in how_to_refresh where the data comes from." }
    static func edit(_ w: HubWidget, _ text: String) -> String { "Change my phone widget \"\(w.title)\" (id `\(w.id)`) with widget_set: \(text)" }
}
enum SurfaceError {
    static func text(_ e: Error) -> String { (e as? HubWire.Refused).map { Tr.t($0.message) } ?? Tr.k("surface.offline") }
}

/// Allow or deny from a widget: only what the hub says one tap may allow, after the phone knows its owner.
struct WidgetAnswer: AppIntent {
    static var title: LocalizedStringResource = "Answer request"
    static var isDiscoverable: Bool { false }
    static var authenticationPolicy: IntentAuthenticationPolicy { .requiresLocalDeviceAuthentication }
    @Parameter(title: "Hub") var hub: String
    @Parameter(title: "Thread") var thread: String
    @Parameter(title: "Request") var ask: String
    @Parameter(title: "Details") var quick: String
    @Parameter(title: "Allow") var allow: Bool
    @Parameter(title: "Widget") var widget: String
    init() {}
    init(_ hub: String, _ a: Glance.Ask, allow: Bool, widget: String) { self.hub = hub; thread = a.thread; ask = a.id; quick = a.quick ?? ""; self.allow = allow; self.widget = widget }
    func perform() async throws -> some IntentResult {
        defer { WidgetCenter.shared.reloadAllTimelines() }
        do {
            try await SurfaceHubs.answer(hub, thread: thread, ask: ask, allow ? "accept" : "decline", quick: allow || !quick.isEmpty ? quick : nil)
            SurfaceNote.put(widget, Tr.k(allow ? "surface.allowed" : "surface.denied"), bad: false)
        } catch { SurfaceNote.put(widget, SurfaceError.text(error), bad: true) }
        return .result()
    }
}

/// Open the app and start listening. The Action button, a control, a widget and Siri all press this.
struct TalkIntent: AppIntent {
    static var title: LocalizedStringResource = "Talk to Backplane"
    static var description = IntentDescription("Opens Backplane and starts listening. The words go to the default destination chosen in Settings.")
    static var openAppWhenRun: Bool { true }
    @Parameter(title: "Hub", default: "") var hub: String
    @Parameter(title: "Thread", default: "") var thread: String
    init() {}
    init(hub: String, thread: String) { self.hub = hub; self.thread = thread }
    static var parameterSummary: some ParameterSummary { Summary("Talk to Backplane") }
    @MainActor func perform() async throws -> some IntentResult { SurfaceRouter.go(.talk(hub: hub, thread: thread)); return .result() }
}
struct OpenNeedsIntent: AppIntent {
    static var title: LocalizedStringResource = "Review pending requests"
    static var description = IntentDescription("Opens the requests waiting for you.")
    static var openAppWhenRun: Bool { true }
    @MainActor func perform() async throws -> some IntentResult { SurfaceRouter.go(.needs); return .result() }
}
/// Open a link from a small widget, where a plain link cannot be pressed.
struct OpenLinkIntent: AppIntent {
    static var title: LocalizedStringResource = "Open in Backplane"
    static var isDiscoverable: Bool { false }
    static var openAppWhenRun: Bool { true }
    @Parameter(title: "Link") var link: String
    init() {}
    init(_ link: String) { self.link = link }
    @MainActor func perform() async throws -> some IntentResult { SurfaceRouter.go(.open(link)); return .result() }
}
