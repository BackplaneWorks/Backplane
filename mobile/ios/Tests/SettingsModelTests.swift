import Foundation

func expect(_ cond: Bool, _ msg: String, file: StaticString = #file, line: UInt = #line) {
    if !cond {
        fputs("FAIL \(file):\(line): \(msg)\n", stderr)
        exit(1)
    }
}

// 1. Canonical 9-section order, slugs, nav labels, and page headers
do {
    let ids = SettingsSectionId.allCases
    expect(ids.map(\.rawValue) == [
        "general", "accounts", "enterprise", "notifications",
        "agents", "voice", "machines", "editors", "about"
    ], "canonical slug order mismatch")
    expect(ids.map(\.navLabel) == [
        "General", "Accounts", "Enterprise", "Notifications",
        "Agents", "Voice", "Machines", "Editors", "About"
    ], "canonical navLabel mismatch")
    expect(ids.map(\.pageHeader) == [
        "General", "Accounts & Providers", "Enterprise & Cloud", "Notifications",
        "Agents & Permissions", "Voice & Audio", "Machines & Pairing", "Hardware & Editors", "About & System"
    ], "canonical pageHeader mismatch")
}

// 2. Legacy page IDs map cleanly to canonical sections
do {
    expect(SettingsSectionId.canonical(from: "settings.appearance") == .general, "appearance -> general")
    expect(SettingsSectionId.canonical(from: "settings.browser") == .general, "browser -> general")
    expect(SettingsSectionId.canonical(from: "settings.hubs") == .enterprise, "hubs -> enterprise")
    expect(SettingsSectionId.canonical(from: "settings.permissions") == .agents, "permissions -> agents")
    expect(SettingsSectionId.canonical(from: "settings.ring") == .voice, "ring -> voice")
    expect(SettingsSectionId.canonical(from: "settings.updates") == .about, "updates -> about")
    expect(SettingsSectionId.canonical(from: "accounts") == .accounts, "accounts -> accounts")
    expect(SettingsSectionId.canonical(from: "settings.notifications") == .notifications, "notifications")
    expect(SettingsSectionId.canonical(from: "settings.machines") == .machines, "machines")
    expect(SettingsSectionId.canonical(from: "unknown.page") == nil, "unknown -> nil")
}

// 3. Visibility hides unsupported sections (e.g. Editors on mobile) and never shows empty groups
do {
    let minimal = SettingsCapabilities()
    let vis = SettingsCatalog.visibleSections(for: minimal)
    expect(vis == [.general, .enterprise, .notifications, .about], "minimal visible sections mismatch")
    expect(!vis.contains(.editors), "editors hidden on mobile")
    let groups = SettingsCatalog.groupedSections(for: minimal)
    expect(groups.allSatisfy { !$0.isEmpty }, "no empty groups")

    let full = SettingsCapabilities(
        accounts: true, mcpsettings: true, approvalcards: true, cats: true,
        hasDeletableBots: true, voice: true, ring: true, machines: true,
        devices: true, hasHome: true, browserstart: true, notifysettings: true,
        push: true, editors: false
    )
    expect(SettingsCatalog.visibleSections(for: full) == [
        .general, .accounts, .enterprise, .notifications, .agents, .voice, .machines, .about
    ], "full mobile visible sections mismatch")
}

// 4. Search ranking, synonym matching, and inAdvanced flag
do {
    let cap = SettingsCapabilities(
        accounts: true, mcpsettings: true, approvalcards: true, cats: true,
        voice: true, ring: true, machines: true, devices: true, hasHome: true,
        browserstart: true, notifysettings: true
    )
    let entries = SettingsCatalog.searchEntries(for: cap)

    let appHits = SettingsCatalog.search("appear", in: entries)
    expect(appHits.first?.entry.rowId == "theme", "appear -> theme")
    expect(appHits.first?.rank == 0, "prefix rank 0")
    expect(appHits.first?.matchedKeyword == nil, "title match has no keyword badge")

    let dndHits = SettingsCatalog.search("dnd", in: entries)
    let quietHit = dndHits.first(where: { $0.entry.section == .notifications && $0.entry.rowId == "quiet" })
    expect(quietHit != nil, "dnd -> quiet hours")
    expect(quietHit?.rank == 2, "synonym rank 2")
    expect(quietHit?.matchedKeyword != nil, "synonym exposes matchedKeyword")

    let assistantHits = SettingsCatalog.search("uberbot", in: entries)
    expect(assistantHits.first?.entry.section == .agents && assistantHits.first?.entry.title == "Assistant", "uberbot -> Assistant")

    let ringHits = SettingsCatalog.search("pebble", in: entries)
    expect(ringHits.first?.entry.section == .voice && ringHits.first?.entry.title == "Ring & recordings", "pebble -> Ring & recordings")

    let diagHits = SettingsCatalog.search("diagnostics", in: entries)
    expect(diagHits.contains(where: { $0.entry.inAdvanced }), "diagnostics flagged inAdvanced")

    expect(SettingsCatalog.search("   ", in: entries).isEmpty, "blank query returns empty")
}

// 5. Zero Boat branding anywhere in search entries
do {
    let cap = SettingsCapabilities(
        accounts: true, mcpsettings: true, approvalcards: true, cats: true,
        hasDeletableBots: true, voice: true, ring: true, machines: true,
        devices: true, hasHome: true, browserstart: true, notifysettings: true,
        push: true, editors: true
    )
    for entry in SettingsCatalog.searchEntries(for: cap) {
        expect(!entry.title.localizedCaseInsensitiveContains("boat"), "Boat in title: \(entry.title)")
        expect(!entry.subtitle.localizedCaseInsensitiveContains("boat"), "Boat in subtitle: \(entry.subtitle)")
    }
}

print("SettingsModelTests: all 5 suites passed")
