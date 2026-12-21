import Foundation

/// Only an explicit picker choice changes the preference. File links are temporary.
struct BoardPreference: Equatable {
    private let key: String?

    init(hub: String, project: String, thread: String) {
        let scope = [hub, project, thread]
        guard !scope.contains(""), let data = try? JSONEncoder().encode(scope) else {
            key = nil
            return
        }
        key = "viewer.board.v1." + data.base64EncodedString()
    }

    func pick(_ value: String, available: [String], defaults: UserDefaults = .standard) {
        guard let key, !value.isEmpty, available.contains(value) else { return }
        defaults.set(value, forKey: key)
    }

    func saved(in available: [String], defaults: UserDefaults = .standard) -> String {
        guard let key, let pick = defaults.string(forKey: key), available.contains(pick) else { return "" }
        return pick
    }

    static func resolve(_ choices: [String], explicit: String, saved: String,
                        active: String, projectDefault: String) -> String? {
        [explicit, saved, active, projectDefault].first { !$0.isEmpty && choices.contains($0) } ?? choices.first
    }
}
