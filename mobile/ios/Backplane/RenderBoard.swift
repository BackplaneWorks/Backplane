import Foundation

enum RenderBoard {
    static func path(tab: String, explicit: String?, selected: String?, fallback: String?) -> String? {
        guard ["Board", "3D", "Split"].contains(tab) else { return nil }
        return [tab == "Board" ? explicit : nil, selected, fallback].compactMap { $0 }.first { !$0.isEmpty } ?? ""
    }
}

struct RenderStandins: Decodable, Equatable {
    let count: Int
    let refs: [String]

    var partsText: String {
        refs.joined(separator: ", ") + (count > refs.count ? "…" : "")
    }

    func note(_ format: (String, String) -> String) -> String? {
        guard count > 0 else { return nil }
        return format(String(count), partsText)
    }
}

struct RenderState: Decodable {
    static func optionKey(_ value: String) -> String { "sexcrandr.phone." + value }
    let phase: String
    var modes: [String]?
    var shots: [String]?
    var hdris: [String]?
    var job: String?
    var step: Int?
    var total: Int?
    var blob: String?
    var revision: String?
    var standins: RenderStandins?

    /// A failed capture should wait for another edit. A busy GPU has not tried this board yet.
    func watchAfterFailure(previous: String, attempted: String?) -> String? {
        switch phase {
        case "unavailable": return nil
        case "failed": return attempted ?? previous
        default: return previous
        }
    }

    var running: Bool {
        ["prepare", "geometry", "parts", "maps", "solder", "cached", "render", "samples", "denoise", "encode"].contains(phase)
    }
    var fraction: Double? {
        guard let step, let total, total > 0, step > 0 else { return nil }
        return min(1, Double(step) / Double(total))
    }
    var label: String {
        switch phase {
        case "prepare": return "sexcrandr.starting"
        case "geometry", "parts", "maps", "solder", "cached": return "sexcrandr." + phase
        case "samples", "render": return "sexcrandr.phone.render"
        case "denoise", "encode", "busy", "unavailable", "download": return "sexcrandr.phone." + phase
        case "board": return "android.viewer.noboard"
        default: return "sexcrandr.phone.error"
        }
    }
}
