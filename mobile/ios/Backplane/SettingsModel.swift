import Foundation

struct AccountErrors {
    var action = ""
    var read = ""
    var message: String { action.isEmpty ? read : action }
    mutating func refreshed(from state: String?, url: String?, to next: String, url nextURL: String?) {
        read = ""
        if state != next || url != nextURL { action = "" }
    }
}

enum ImprovementSend {
    static func canClear(_ sent: String, visible: String, stored: String?) -> Bool {
        sent == visible && sent == stored
    }
}

struct FocusPreferences: Decodable, Equatable {
    var enabled: Bool
    var soloCalendar: Bool
    var rhythm: String
}

struct BotNameField {
    var text = ""
    private var previous: String?

    mutating func receive(_ name: String) {
        if previous == nil || text == previous { text = name }
        previous = name
    }
}

/// Canonical Settings IA shared 1:1 across GPUI, Web, iOS, and Android.
/// Order, slugs, nav labels, and page headers are locked across all four clients.
enum SettingsSectionId: String, CaseIterable, Identifiable, Hashable {
    case general
    case accounts
    case enterprise
    case notifications
    case agents
    case voice
    case machines
    case editors
    case labs
    case about

    var id: String { rawValue }

    /// Single-noun navigation label (identical across GPUI, Web, iOS, Android).
    var navLabel: String {
        switch self {
        case .general: "General"
        case .accounts: "Accounts"
        case .enterprise: "Enterprise"
        case .notifications: "Notifications"
        case .agents: "Agents"
        case .voice: "Voice"
        case .machines: "Machines"
        case .editors: "Editors"
        case .labs: "Labs"
        case .about: "About"
        }
    }

    /// Full page header title (identical across GPUI, Web, iOS, Android).
    var pageHeader: String {
        switch self {
        case .general: "General"
        case .accounts: "Accounts & Providers"
        case .enterprise: "Enterprise & Cloud"
        case .notifications: "Notifications"
        case .agents: "Agents & Permissions"
        case .voice: "Voice & Audio"
        case .machines: "Machines & Pairing"
        case .editors: "Hardware & Editors"
        case .labs: "Labs"
        case .about: "About & System"
        }
    }

    /// SF Symbol icon for the Settings index row.
    var icon: String {
        switch self {
        case .general: "slider.horizontal.3"
        case .accounts: "person.2"
        case .enterprise: "building.2"
        case .notifications: "bell"
        case .agents: "cpu"
        case .voice: "waveform"
        case .machines: "desktopcomputer"
        case .editors: "wrench.and.screwdriver"
        case .labs: "flask"
        case .about: "info.circle"
        }
    }

    /// Visual card group bucket on the Settings index (0 = core, 1 = workspace/tools, 2 = system).
    var groupBucket: Int {
        switch self {
        case .general, .accounts, .enterprise, .notifications: 0
        case .agents, .voice, .machines, .editors: 1
        case .labs, .about: 2
        }
    }

    /// Canonical DPage name used in NavigationStack routing.
    var pageName: String {
        switch self {
        case .accounts: "accounts"
        default: "settings.\(rawValue)"
        }
    }

    /// Accessibility identifier for the Settings index row (preserves legacy IDs where applicable).
    var accessibilityId: String {
        switch self {
        case .accounts: "settings.accounts"
        case .enterprise: "settings.hubs"
        case .general: "settings.appearance"
        case .about: "settings.updates"
        default: "settings.\(rawValue)"
        }
    }

    /// Maps both canonical (`settings.<slug>` or `<slug>`) and legacy page IDs (`settings.appearance`,
    /// `settings.hubs`, `settings.permissions`, `settings.ring`, `settings.updates`, `settings.browser`,
    /// `settings.devices`, `settings.improve`, `writing`, `git`, `network`, `import`, `developer`) to
    /// the canonical section so deep links never break.
    static func canonical(from raw: String) -> SettingsSectionId? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let key = trimmed.hasPrefix("settings.") ? String(trimmed.dropFirst("settings.".count)) : trimmed
        switch key {
        case "general", "appearance", "browser", "threads", "git", "mouse", "keyboard", "lang":
            return .general
        case "accounts", "providers", "limits", "keys", "usage", "ordering":
            return .accounts
        case "enterprise", "hubs", "hub", "cloud":
            return .enterprise
        case "notifications", "notify", "alerts", "timezone":
            return .notifications
        case "agents", "permissions", "sandbox", "bots", "cats", "mcp", "skills", "rules", "writing":
            return .agents
        case "voice", "ring", "audio":
            return .voice
        case "machines", "devices", "home", "pairing", "web":
            return .machines
        case "labs": return .labs
        case "editors", "hardware", "cad":
            return .editors
        case "about", "updates", "privacy", "setup", "diagnostics", "advanced", "improvements", "improve", "network", "import", "developer":
            return .about
        default:
            return nil
        }
    }
}

/// Pure copy helpers that keep hub-driven rows crisp (<= 1 short helper line by default,
/// with any multi-sentence detail tucked behind an expandable info disclosure).
enum SettingsCopy {
    struct ConciseNote: Equatable {
        let summary: String
        let detail: String?
    }

    /// Splits a multi-sentence hub note into the complete first sentence (`summary`)
    /// plus an optional expandable full detail string when additional sentences exist.
    /// Never cuts mid-sentence or emits an ellipsis.
    static func concise(_ raw: String) -> ConciseNote {
        let cleaned = raw
            .replacingOccurrences(of: "\r\n", with: "\n")
            .split(separator: "\n", omittingEmptySubsequences: true)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
            .joined(separator: " ")
        guard !cleaned.isEmpty else { return ConciseNote(summary: "", detail: nil) }

        if let range = cleaned.range(of: #"(?<=[.!?])\s+"#, options: .regularExpression) {
            let firstSentence = String(cleaned[..<range.lowerBound]).trimmingCharacters(in: .whitespaces)
            let rest = cleaned[range.upperBound...].trimmingCharacters(in: .whitespaces)
            return ConciseNote(summary: firstSentence, detail: rest.isEmpty ? nil : cleaned)
        }
        return ConciseNote(summary: cleaned, detail: nil)
    }

    /// Cleans redundant "offline " prefix from hub failure strings so offline state reads as one plain sentence.
    static func cleanOfflineError(_ raw: String) -> String {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.lowercased().hasPrefix("offline ") {
            s = String(s.dropFirst("offline ".count)).trimmingCharacters(in: .whitespaces)
        }
        if s.lowercased().hasPrefix("offline:") {
            s = String(s.dropFirst("offline:".count)).trimmingCharacters(in: .whitespaces)
        }
        guard !s.isEmpty else { return "" }
        return s.prefix(1).uppercased() + s.dropFirst()
    }
}

/// Capabilities exposed by the connected hub, used to compute visible sections without empty groups.
struct SettingsCapabilities: Equatable {
    var accounts: Bool = false
    var mcpsettings: Bool = false
    var approvalcards: Bool = false
    var sandbox: Bool = false
    var cats: Bool = false
    var hasDeletableBots: Bool = false
    var voice: Bool = false
    var ring: Bool = false
    var machines: Bool = false
    var devices: Bool = false
    var hasHome: Bool = false
    var browserstart: Bool = false
    var notifysettings: Bool = false
    var push: Bool = false
    var editors: Bool = false
}

/// One searchable setting entry pointing to a canonical section and an optional row anchor.
struct SettingsSearchEntry: Identifiable, Equatable {
    let id: String
    let section: SettingsSectionId
    let rowId: String
    let title: String
    let subtitle: String
    let keywords: [String]
    let inAdvanced: Bool
    /// The page it opens when that is not its section's own (`surfaces`, `widgets`, `mcp`, ...).
    let page: String?

    /// Where a tap on the hit goes.
    var target: String {
        if let page { return page }
        return section == .accounts ? section.pageName : "\(section.pageName)#\(rowId)"
    }

    init(
        _ section: SettingsSectionId,
        _ rowId: String,
        _ title: String,
        subtitle: String = "",
        keywords: [String] = [],
        inAdvanced: Bool = false,
        page: String? = nil
    ) {
        self.page = page
        self.id = "\(section.rawValue)/\(rowId)"
        self.section = section
        self.rowId = rowId
        self.title = title
        self.subtitle = subtitle
        self.keywords = keywords
        self.inAdvanced = inAdvanced
    }
}

/// Ranked search result with match explanation when matched via synonym/keyword.
struct SettingsSearchHit: Identifiable, Equatable {
    let entry: SettingsSearchEntry
    /// 0 = title prefix, 1 = title contains, 2 = keyword/synonym, 3 = subtitle or section name
    let rank: Int
    /// Non-empty when matched via a synonym/keyword rather than the visible title.
    let matchedKeyword: String?

    var id: String { entry.id }
}

/// Pure, unit-tested Settings IA visibility and search engine.
enum SettingsCatalog {
    /// Returns visible sections in canonical order, hiding empty/unsupported sections (e.g. Editors on mobile).
    static func visibleSections(for cap: SettingsCapabilities) -> [SettingsSectionId] {
        SettingsSectionId.allCases.filter { section in
            switch section {
            case .general, .enterprise, .notifications, .about:
                return true
            case .accounts:
                return cap.accounts
            case .agents:
                return cap.cats || cap.hasDeletableBots || cap.approvalcards || cap.mcpsettings || cap.sandbox
            case .voice:
                return cap.voice || cap.ring
            case .machines:
                return cap.hasHome || cap.machines || cap.devices
            case .labs, .editors:
                return cap.editors
            }
        }
    }

    /// Groups visible sections into visual card buckets preserving exact canonical order.
    static func groupedSections(for cap: SettingsCapabilities) -> [[SettingsSectionId]] {
        let visible = visibleSections(for: cap)
        return [0, 1, 2].compactMap { bucket in
            let group = visible.filter { $0.groupBucket == bucket }
            return group.isEmpty ? nil : group
        }
    }

    /// Full searchable index of settings for the active capabilities.
    static func searchEntries(for cap: SettingsCapabilities) -> [SettingsSearchEntry] {
        var list: [SettingsSearchEntry] = [
            // General
            SettingsSearchEntry(.general, "streamer", "Streamer mode", subtitle: "Hides names, emails, paths and keys", keywords: ["privacy", "hide", "mask", "blur", "screen share", "recording", "stream"]),
            SettingsSearchEntry(.general, "theme", "Appearance", subtitle: "System, Light, or Dark", keywords: ["theme", "dark", "light", "dark mode", "light mode", "color", "colour"]),
            SettingsSearchEntry(.general, "language", "Language", subtitle: "App display language", keywords: ["locale", "english", "japanese", "spanish", "ja", "es", "en"]),
            SettingsSearchEntry(.general, "textsize", "Text size", subtitle: "System or custom scale", keywords: ["font", "font size", "dynamic type", "scale", "bigger", "smaller"]),
            SettingsSearchEntry(.general, "viewerbg", "3D viewer background", subtitle: "Auto, Light, Dark, or Custom", keywords: ["3d", "background", "backdrop", "swatch", "hex", "cad", "mech"]),
        ]
        if cap.browserstart {
            list.append(SettingsSearchEntry(.general, "browser", "Browser start page", subtitle: "Default URL for new tabs", keywords: ["browser", "start page", "homepage", "url", "web"]))
        }
        // Accounts
        if cap.accounts {
            list += [
                SettingsSearchEntry(.accounts, "providers", "AI providers", subtitle: "Sign in and manage accounts", keywords: ["accounts", "claude", "codex", "antigravity", "grok", "openai", "anthropic", "google", "login", "oauth"]),
                SettingsSearchEntry(.accounts, "usage", "Usage & limits", subtitle: "Active usage windows", keywords: ["usage", "quota", "limits", "budget", "spend", "rate limit", "5-hour", "weekly"]),
            ]
        }
        // Enterprise
        list += [
            SettingsSearchEntry(.enterprise, "hubs", "Connected hubs", subtitle: "Switch, reconnect, or add a hub", keywords: ["hub", "hubs", "pair", "add hub", "reconnect", "home hub", "switch"]),
            SettingsSearchEntry(.enterprise, "enterprise", "Enterprise & Cloud", subtitle: "SSO sign-in and Cloud Hubs", keywords: ["enterprise", "sso", "cloud", "cloud hub", "cloud vm", "autolink", "organization"]),
            SettingsSearchEntry(.enterprise, "diagnostics", "Hub diagnostics", subtitle: "Address, status, and hub logs", keywords: ["diagnostics", "status", "hub info", "connection", "error", "advanced"], inAdvanced: true),
            SettingsSearchEntry(.enterprise, "forget", "Forget hub", subtitle: "Remove saved hub from this device", keywords: ["forget", "remove hub", "disconnect", "unpair"]),
        ]
        // Notifications (extensible for sibling notifications swarm)
        list += [
            SettingsSearchEntry(.notifications, "alerts", "Alerts on this phone", subtitle: "Push notifications on this device", keywords: ["alerts", "push", "mute", "notifications", "dnd"]),
            SettingsSearchEntry(.notifications, "sound", "Alert sound", subtitle: "Play chime for incoming alerts", keywords: ["sound", "chime", "audio", "ringtone", "test sound", "volume", "ding", "loud", "quiet"]),
            SettingsSearchEntry(.notifications, "haptics", "Haptics", subtitle: "Tactile feedback on taps", keywords: ["haptics", "vibrate", "vibration", "taptic"]),
            SettingsSearchEntry(.notifications, "quiet", "Quiet hours", subtitle: "Mute alerts during scheduled hours", keywords: ["quiet", "dnd", "do not disturb", "sleep", "schedule", "urgent", "timezone"]),
        ]
        if cap.notifysettings {
            list.append(SettingsSearchEntry(.notifications, "rules", "Notification rules", subtitle: "Hub alert categories and webhook", keywords: ["rules", "webhook", "categories", "needs me", "settled", "reminders", "push"]))
        }
        // Agents
        if cap.cats {
            list.append(SettingsSearchEntry(.agents, "assistant", "Assistant", subtitle: "Name, color, and avatar", keywords: ["assistant", "uberbot", "cat", "name", "colour", "color", "avatar"]))
        }
        if cap.hasDeletableBots {
            list.append(SettingsSearchEntry(.agents, "bots", "Bots", subtitle: "Manage or delete custom bots", keywords: ["bots", "delete bot", "agent"]))
        }
        if cap.sandbox {
            list.append(SettingsSearchEntry(.agents, "sandbox", "Sandbox", subtitle: "What agent CLIs may write, read and reach", keywords: ["sandbox", "shield", "bwrap", "landlock", "seatbelt", "strict", "workspace", "writable", "network"]))
        }
        if cap.approvalcards {
            list.append(SettingsSearchEntry(.agents, "permissions", "Permissions", subtitle: "Saved tool approval grants", keywords: ["permissions", "grants", "approval", "revoke", "tools", "allow"]))
        }
        if cap.mcpsettings {
            list.append(SettingsSearchEntry(.agents, "mcp", "MCP servers", subtitle: "External tool servers for agents", keywords: ["mcp", "servers", "tools", "plugins", "extensions"]))
        }
        list.append(SettingsSearchEntry(.agents, "focus", "Executive Focus", subtitle: "Briefs, commitments and an end-of-day sweep", keywords: ["focus", "chief of staff", "brief", "sweep", "calendar", "rhythm"]))
        // Voice
        if cap.voice {
            list += [
                SettingsSearchEntry(.voice, "dictation", "Speech to text", subtitle: "Voice dictation and microphone", keywords: ["voice", "dictation", "mic", "microphone", "speech", "transcribe", "whisper", "always on", "auto-send", "auto send", "autosend"]),
                SettingsSearchEntry(.voice, "voice-adv", "Voice dictionary & commands", subtitle: "Custom terms and silence tuning", keywords: ["dictionary", "learned fixes", "eagerness", "silence", "voice commands", "advanced"], inAdvanced: true),
            ]
        }
        if cap.ring {
            list.append(SettingsSearchEntry(.voice, "ring", "Ring & recordings", subtitle: "Pebble Index wearable voice notes", keywords: ["ring", "pebble", "pebble index", "recordings", "notes", "wearable"]))
        }
        // Machines
        if cap.hasHome {
            list.append(SettingsSearchEntry(.machines, "home", "Home machine", subtitle: "Where your assistant runs", keywords: ["home", "home machine", "move here", "fleet", "presence", "cloud vm"]))
        }
        if cap.machines {
            list.append(SettingsSearchEntry(.machines, "machines", "Paired machines", subtitle: "Linked computers and remote hosts", keywords: ["machines", "computers", "linked", "pair", "tailscale", "remote"]))
        }
        if cap.devices {
            list.append(SettingsSearchEntry(.machines, "devices", "Paired devices", subtitle: "Phones, web access, and QR pairing", keywords: ["devices", "phone", "qr", "web ui", "shared files", "add device"]))
        }
        if cap.editors {
            list.append(SettingsSearchEntry(.editors, "eda-backend", "EDA backend", subtitle: "KiCad or tscircuit", keywords: ["eda", "kicad", "tscircuit", "editor", "schematic", "pcb"]))
            list.append(SettingsSearchEntry(.labs, "bloodroute", "Bloodroute", subtitle: "", keywords: ["labs", "beta", "experimental", "autorouter", "router"]))
            list.append(SettingsSearchEntry(.labs, "kicad-code", "KiCad Code Mode", subtitle: "Sandboxed scripts for KiCad", keywords: ["labs", "beta", "experimental"]))
            list.append(SettingsSearchEntry(.labs, "kicad-blood", "Backplane-eCAD (Experimental)", subtitle: "Experimental KiCad-compatible editor", keywords: ["labs", "experimental", "backplane-ecad", "ecad", "blood", "kicad"]))
        }
        // About
        list += [
            SettingsSearchEntry(.about, "updates", "Updates", subtitle: "Hub version and release channel", keywords: ["updates", "version", "stable", "beta", "check now", "upgrade"]),
            SettingsSearchEntry(.about, "improvements", "Improvements", subtitle: "Send feedback or ideas", keywords: ["improvements", "feedback", "suggestions", "bugs"]),
            SettingsSearchEntry(.about, "diagnostics", "System diagnostics", subtitle: "Build, hub address, and capabilities", keywords: ["diagnostics", "advanced", "debug", "build", "version", "tailscale"], inAdvanced: true),
            SettingsSearchEntry(.about, "unpair", "Unpair this device", subtitle: "Disconnect this device from its hub", keywords: ["unpair", "reset", "sign out", "forget"]),
        ]
        // Pages of this phone alone
        list += [
            SettingsSearchEntry(.about, "surfaces", "Action Button & CarPlay", subtitle: "Voice, Dynamic Island, the car", keywords: ["action button", "siri", "carplay", "car", "dynamic island", "live activity", "share", "focus filter", "read aloud"], page: "surfaces"),
            SettingsSearchEntry(.about, "widgets", "Widgets", subtitle: "Your own widgets, made by asking", keywords: ["widget", "home screen", "lock screen"], page: "widgets"),
        ]
        return list
    }

    /// Searches entries by title, keywords/synonyms, subtitle, and section name.
    /// `shown` puts a word in the reader's language: the words on screen are searched as well as the English ones.
    /// Deterministic ranking: 0 = title prefix, 1 = title contains, 2 = keyword match, 3 = subtitle/section match.
    /// When nothing matches, a word one slip of the finger away from a title's or a keyword's still does (rank 4).
    static func search(_ rawQuery: String, in entries: [SettingsSearchEntry], shown: (String) -> String = { $0 }) -> [SettingsSearchHit] {
        let q = fold(rawQuery.trimmingCharacters(in: .whitespacesAndNewlines))
        let tokens = q.split(whereSeparator: \.isWhitespace).map(String.init)
        guard !tokens.isEmpty else { return [] }

        var hits: [SettingsSearchHit] = []
        for entry in entries {
            let titles = both(entry.title, shown)
            let keywords = entry.keywords.map(fold)
            let rest = both(entry.subtitle, shown) + both(entry.section.navLabel, shown) + both(entry.section.pageHeader, shown)
            let all = titles + keywords + rest
            guard tokens.allSatisfy({ tok in all.contains { $0.contains(tok) } }) else { continue }

            if titles.contains(where: { $0.hasPrefix(q) }) {
                hits.append(SettingsSearchHit(entry: entry, rank: 0, matchedKeyword: nil))
            } else if titles.contains(where: { title in title.contains(q) || tokens.allSatisfy { title.contains($0) } }) {
                hits.append(SettingsSearchHit(entry: entry, rank: 1, matchedKeyword: nil))
            } else if let i = keywords.firstIndex(where: { kw in kw.contains(q) || tokens.contains { kw.contains($0) } }) {
                hits.append(SettingsSearchHit(entry: entry, rank: 2, matchedKeyword: entry.keywords[i]))
            } else {
                hits.append(SettingsSearchHit(entry: entry, rank: 3, matchedKeyword: nil))
            }
        }
        if hits.isEmpty {
            for entry in entries {
                let words = (both(entry.title, shown) + entry.keywords.map(fold)).flatMap { $0.split(whereSeparator: \.isWhitespace).map(String.init) }
                if tokens.allSatisfy({ tok in words.contains { oneSlip(tok, $0) } }) {
                    hits.append(SettingsSearchHit(entry: entry, rank: 4, matchedKeyword: nil))
                }
            }
        }

        return hits.sorted { a, b in
            if a.rank != b.rank { return a.rank < b.rank }
            let secA = SettingsSectionId.allCases.firstIndex(of: a.entry.section) ?? 0
            let secB = SettingsSectionId.allCases.firstIndex(of: b.entry.section) ?? 0
            if secA != secB { return secA < secB }
            return a.entry.title.localizedCaseInsensitiveCompare(b.entry.title) == .orderedAscending
        }
    }

    /// Without case or accents: "notificacion" finds "Notificación".
    private static func fold(_ s: String) -> String { s.folding(options: [.caseInsensitive, .diacriticInsensitive, .widthInsensitive], locale: nil) }

    private static func both(_ english: String, _ shown: (String) -> String) -> [String] {
        let here = shown(english)
        return here == english ? [fold(english)] : [fold(here), fold(english)]
    }

    /// One letter wrong, missing or too many, or two neighbours swapped. Short words are left alone: there a slip is another word.
    static func oneSlip(_ a: String, _ b: String) -> Bool {
        let x = Array(a), y = Array(b)
        guard x.count >= 4, y.count >= 4, abs(x.count - y.count) <= 1 else { return false }
        var i = 0
        while i < min(x.count, y.count), x[i] == y[i] { i += 1 }
        if i == x.count, i == y.count { return true }
        if x.count == y.count {
            if x[(i + 1)...] == y[(i + 1)...] { return true }
            return i + 1 < x.count && x[i] == y[i + 1] && x[i + 1] == y[i] && x[(i + 2)...] == y[(i + 2)...]
        }
        return x.count > y.count ? x[(i + 1)...] == y[i...] : x[i...] == y[(i + 1)...]
    }
}

struct BloodButton: Decodable, Equatable {
    let label: String
    let action: String
    let value: String
}

struct BloodConfirm: Decodable, Equatable {
    let note: String
    let buttons: [BloodButton]
}

struct BloodOffer: Decodable, Equatable {
    let label: String
    let note: String
    let active: Bool
    let running: Bool
    let buttons: [BloodButton]
    let confirmation: BloodConfirm?
}

enum BloodAction: Equatable {
    case install(label: String, version: String, confirmNote: String, confirmLabel: String)
    case engine(label: String, engine: String)
}

/// Pure decision for the Settings -> Labs Backplane-eCAD button; never installs without explicit confirmation.
func bloodAction(_ offer: BloodOffer?) -> BloodAction? {
    guard let offer, !offer.running, let btn = offer.buttons.first else { return nil }
    switch btn.action {
    case "kicad-blood-ask":
        guard let confirm = offer.confirmation,
              let install = confirm.buttons.first(where: { $0.action == "kicad-blood-install" && !$0.value.isEmpty }) else {
            return nil
        }
        let note = confirm.note.isEmpty ? offer.note : confirm.note
        let confirmLabel = install.label.isEmpty ? btn.label : install.label
        return .install(label: btn.label, version: install.value, confirmNote: note, confirmLabel: confirmLabel)
    case "setting":
        let prefix = "kicad.engine="
        guard btn.value.hasPrefix(prefix) else { return nil }
        let engine = String(btn.value.dropFirst(prefix.count))
        return engine.isEmpty ? nil : .engine(label: btn.label, engine: engine)
    default:
        return nil
    }
}

enum BloodPending: Equatable {
    case none, install, switchToLegacy, switchToBlood
}

struct BloodRowState: Equatable {
    let shown: BloodOffer?
    let keepPolling: Bool
    let settled: Bool
    let nextDelayMs: Int
}

let bloodPollFastMs = 400
let bloodPollSlowMs = 1_500
let bloodPollFastWindowMs = 5_000
let bloodWaitTimeoutMs = 60_000

/// True when a hub-supplied row is itself in progress (downloading/unpacking or switching without buttons).
func bloodNeedsPoll(_ offer: BloodOffer?) -> Bool {
    guard let offer else { return false }
    return offer.running || (!offer.active && offer.buttons.isEmpty)
}

/// Pure keep / wait / drop decision for the Settings -> Labs Backplane-eCAD row.
/// `elapsedMs` is time spent in a non-running gap while waiting for `pending` to settle.
func reconcileBloodOffer(
    previous: BloodOffer?,
    incoming: BloodOffer?,
    pending: BloodPending,
    elapsedMs: Int
) -> BloodRowState {
    if pending == .none {
        guard let incoming else {
            return BloodRowState(shown: nil, keepPolling: false, settled: true, nextDelayMs: 0)
        }
        if incoming.running {
            return BloodRowState(shown: incoming, keepPolling: true, settled: false, nextDelayMs: bloodPollSlowMs)
        }
        if !incoming.active && incoming.buttons.isEmpty {
            if elapsedMs >= bloodWaitTimeoutMs {
                return BloodRowState(shown: incoming, keepPolling: false, settled: true, nextDelayMs: 0)
            }
            let delay = elapsedMs < bloodPollFastWindowMs ? bloodPollFastMs : bloodPollSlowMs
            return BloodRowState(shown: incoming, keepPolling: true, settled: false, nextDelayMs: delay)
        }
        return BloodRowState(shown: incoming, keepPolling: false, settled: true, nextDelayMs: 0)
    }
    if let incoming, incoming.running {
        return BloodRowState(shown: incoming, keepPolling: true, settled: false, nextDelayMs: bloodPollSlowMs)
    }
    let firstBtn = incoming?.buttons.first
    let btnVal = firstBtn?.value
    let isSettled: Bool = {
        switch pending {
        case .none: return true
        case .install:
            guard let incoming else { return false }
            if incoming.active || btnVal == "kicad.engine=legacy" { return true }
            if firstBtn?.action == "kicad-blood-ask" {
                return previous?.running == true || (previous != nil && incoming.note != previous!.note)
            }
            return false
        case .switchToBlood:
            return incoming != nil && (incoming!.active || btnVal == "kicad.engine=legacy")
        case .switchToLegacy:
            return incoming != nil && btnVal == "kicad.engine=auto"
        }
    }()
    if isSettled {
        return BloodRowState(shown: incoming, keepPolling: false, settled: true, nextDelayMs: 0)
    }
    if elapsedMs >= bloodWaitTimeoutMs {
        return BloodRowState(shown: incoming, keepPolling: false, settled: true, nextDelayMs: 0)
    }
    let delay = elapsedMs < bloodPollFastWindowMs ? bloodPollFastMs : bloodPollSlowMs
    return BloodRowState(shown: incoming ?? previous, keepPolling: true, settled: false, nextDelayMs: delay)
}

/// Optimistic in-flight tracking for async Settings/Machines buttons (0 ms feedback on tap, double-submit guard).
struct DPageActionPending: Equatable {
    struct Key: Hashable { let action: String; let value: String }
    private(set) var entries: [Key: String] = [:]

    static func pendingLabel(action: String, value: String) -> String? {
        switch action {
        case "machine-home", "machine-home-replace", "alwayson-move", "alwayson-move-replace": return "Moving…"
        case "machine-home-reclaim": return "Reclaiming…"
        case "machine-home-preflight": return "Checking…"
        case "fleet-update-start": return "Updating…"
        case "fleet-update-retry", "fleet-update-retry-failed": return "Retrying…"
        case "fleet-update-cancel": return "Cancelling…"
        case "secret-save": return value.hasPrefix("@signin") ? "Sending…" : nil
        case "machine-signin", "machine-signin-sync": return "Starting…"
        case "machine-signin-install": return "Installing…"
        case "machine-signin-open": return "Checking…"
        case "enterprise-connect", "enterprise-vm-connect", "enterprise-autolink-reconnect": return "Connecting…"
        default: return nil
        }
    }

    func labelFor(action: String, value: String) -> String? {
        entries[Key(action: action, value: value)]
    }

    func isPending(action: String, value: String) -> Bool {
        entries[Key(action: action, value: value)] != nil
    }

    /// Marks `(action, value)` in flight if it has a pending label. Returns `false` if already pending (double-submit guard).
    mutating func start(action: String, value: String) -> Bool {
        guard let label = Self.pendingLabel(action: action, value: value) else { return true }
        let key = Key(action: action, value: value)
        if entries[key] != nil { return false }
        entries[key] = label
        return true
    }

    mutating func finish(action: String, value: String) {
        entries.removeValue(forKey: Key(action: action, value: value))
    }
}

// Pending survives disconnects. Only an acknowledgement for the current
// intent may clear it, including after a rapid on/off/on sequence.
struct StreamerChoice: Codable, Equatable {
    var on = false
    var pending = false
    mutating func choose(_ value: Bool) { on = value; pending = true }
    mutating func receive(_ value: Bool) { if !pending { on = value } }
    mutating func acknowledged(_ value: Bool) { if value == on { pending = false } }
}

enum StreamerCommon {
    static let hosts: Set<String> = ["desktop", "laptop", "server", "workstation", "computer", "home", "office", "mini", "macbook", "imac", "ubuntu", "debian", "fedora", "arch", "raspberrypi", "router", "nas", "localhost", "machine", "user"]
    static let locals: Set<String> = ["admin", "administrator", "root", "user", "info", "support", "help", "sales", "contact", "hello", "mail", "email", "team", "billing", "noreply", "no-reply", "postmaster", "webmaster", "hostmaster", "abuse", "security", "privacy", "accounts", "account", "service", "services", "office", "work", "home", "personal", "default", "claude", "codex", "build", "test", "demo", "guest", "member", "owner", "staff", "engineering", "design", "product", "hardware", "firmware", "software", "backplane", "system", "notifications", "alerts", "news", "updates", "feedback", "jobs", "careers", "press", "media", "legal", "finance", "orders", "order", "shop", "store", "github", "gitlab"]
    static let projects: Set<String> = ["backplane", "project", "projects", "group", "groups", "chats", "quick chats", "scratch", "default", "untitled", "pinned", "recent", "quiet", "active", "archived", "settled", "running", "snoozed", "needs you", "all projects", "documents", "desktop", "downloads", "repos", "workspace", "work", "code", "dev", "src", "home", "tmp", "temp", "test", "tests", "docs", "doc", "app", "web", "api", "lib", "bin", "out", "dist", "build", "hardware", "firmware", "software", "board", "boards", "mech", "extra", "mfg", "local", "share", "cache", "config", "settings", "main", "master", "personal", "private", "public", "shared", "common", "core", "notes", "tools", "scripts", "demo", "example", "examples", "sample", "samples", "template", "templates", "sandbox", "playground", "archive", "backup", "client", "clients", "server", "mobile", "android", "ios", "linux", "macos", "windows", "kicad", "solidcraft", "freecad", "altium", "claude", "codex", "user", "users", "admin", "root", "model", "models", "thread", "threads", "account", "accounts", "machine", "viewer", "files", "terminal", "browser", "plan", "review", "order"]
    static let groups: Set<String> = ["other", "misc", "general", "office", "team", "internal", "external", "cloud", "infra", "ops"]
}

struct StreamerMask {
    private static let patterns: [(NSRegularExpression, String)] = [
        (#"(?i)(bp1:https?://[^\s]+):[^:\s]+:[^:\s]+"#, "$1:•••"),
        (#"(?i)\b(?:backplane://|(?:https?|wss?)://(?=[^\s/]*@))[^\s]+"#, "•••"),
        (#"(?i)(?!git@)(?<![a-z0-9])[\p{L}\p{N}_.+%'-]+@[\p{L}\p{N}_.-]+"#, "•••@•••"),
        (#"(?i)\b(?:[a-z0-9_-]+\.)+ts\.net\b"#, "•••.ts.net"),
        (#"(?i)(?:[a-z]:[\\/]users[\\/]|/(?:home|users)/)[^\s/\\]+"#, "~"),
        (#"(?i)(?<![\w.])(?!(?:127\.|0\.|255\.255\.))(?<!ver )(?<!build )(?<!release )(?<!KiCad .)(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?(?![\d-])"#, "•.•.•.•"),
        (#"(?i)(?<![\w:])(?!::1\b)(?:[0-9a-f]{0,4}:){2,7}[0-9a-f]{0,4}(?![\w:])"#, "•.•.•.•"),
        (#"(?i)(\b(?:bearer|authorization:\s*basic|pairing code:?)\s+)[^\s]+"#, "$1•••"),
        (#"(?i)(\b(?:api[_-]?key|token|invite|code|password|secret|signature|auth)\s*[:=]\s*["']?)(?!String\b|None\b|bool\b|fn\(|cfg\.pw\b|next_token\(|true$)[^"'\s,;&]+"#, "$1•••"),
        (#"(?i)\b((?:api[_-]?key|code|token)=)true\b"#, "$1•••"),
        (#"(?i)(?:sk-(?!learn\b)|gh[pousr]_|github_pat_|tskey-|AKIA|xox[baprs]-)[^\s]+"#, "•••"),
        (#"(?i)\b(?:[a-f0-9]{32}|[a-f0-9]{48}|[a-f0-9]{64})\b"#, "•••"),
        (#"(?i)\b[a-f0-9]{4,8}(?= · enter it)"#, "•••"),
        (#"(?:\+?\d[\s()-]*){9,}\d"#, "•••"),
        (#"\+\d(?:[ ()-]*\d){4,}(?=…|\.{3}|$)"#, "•••"),
        (#"(?i)\b[\w-]+\.(?:local|lan|internal)\b"#, "machine")
    ].map { (try! NSRegularExpression(pattern: $0.0), $0.1) }
    private let names: [(NSRegularExpression, String)]
    private let slots: [String: String]
    init(_ words: [(String, String)] = [], slots: [String: String] = [:], accounts: Set<String> = []) {
        self.slots = slots
        names = words.filter { !$0.0.isEmpty }.sorted { $0.0.count > $1.0.count }.compactMap { name, label in
            let literal = NSRegularExpression.escapedPattern(for: name)
            guard let pattern = try? NSRegularExpression(pattern: (accounts.contains(name) ? "" : "(?i)") + #"(?<![\p{L}\p{N}_])"# + literal + #"(?![\p{L}\p{N}_])"#) else { return nil }
            return (pattern, label)
        }
    }
    func shown(_ raw: String) -> String {
        if let slot = slots[raw.lowercased()] { return slot }
        return apply(raw)
    }
    private func apply(_ raw: String) -> String {
        (Self.patterns + names).reduce(raw) { text, rule in
            rule.0.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..., in: text), withTemplate: rule.1)
        }
    }
}

enum SandboxDraft {
    static func afterAdd(_ submitted: String?, current: String?) -> String? {
        submitted == current ? nil : current
    }
}

/// The hub's Notifications rows the phone's page has no control of its own for: sounds, quiet hours (on or off, the two times) and urgent asks.
enum NotifyRows {
    static func refusal(_ error: String, from hub: String, current: String) -> String? {
        guard !error.isEmpty, hub == current else { return nil }
        return error
    }

    static func other(_ action: String, _ value: String) -> Bool {
        action == "notify-quiet" || action == "setting" && ["notify.sound", "notify.quiet.urgent"].contains(String(value.prefix { $0 != "=" }))
    }
}

enum DeviceOwner {
    static func matches(_ owner: String, rows: String, current: String) -> Bool {
        !owner.isEmpty && owner == rows && owner == current
    }
}
