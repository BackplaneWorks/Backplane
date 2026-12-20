import Foundation

func expect(_ cond: Bool, _ msg: String, file: StaticString = #file, line: UInt = #line) {
    if !cond {
        fputs("FAIL \(file):\(line): \(msg)\n", stderr)
        exit(1)
    }
}

// 1. Canonical order, slugs, nav labels, and page headers
do {
    let ids = SettingsSectionId.allCases
    expect(ids.map(\.rawValue) == [
        "general", "accounts", "enterprise", "notifications",
        "agents", "voice", "machines", "editors", "labs", "about"
    ], "canonical slug order mismatch")
    expect(ids.map(\.navLabel) == [
        "General", "Accounts", "Enterprise", "Notifications",
        "Agents", "Voice", "Machines", "Editors", "Labs", "About"
    ], "canonical navLabel mismatch")
    expect(ids.map(\.pageHeader) == [
        "General", "Accounts & Providers", "Enterprise & Cloud", "Notifications",
        "Agents & Permissions", "Voice & Audio", "Machines & Pairing", "Hardware & Editors", "Labs", "About & System"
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
    expect(SettingsSectionId.canonical(from: "improve") == .about, "improve -> about")
    expect(SettingsSectionId.canonical(from: "writing") == .agents, "writing -> agents")
    expect(SettingsSectionId.canonical(from: "git") == .general, "git -> general")
    expect(SettingsSectionId.canonical(from: "network") == .about, "network -> about")
    expect(SettingsSectionId.canonical(from: "import") == .about, "import -> about")
    expect(SettingsSectionId.canonical(from: "developer") == .about, "developer -> about")
    expect(SettingsSectionId.canonical(from: "unknown.page") == nil, "unknown -> nil")
}

// 2b. Copy condensation keeps hub rows <= 1 short line and tucks details behind disclosure
do {
    let short = SettingsCopy.concise("Short one-line helper.")
    expect(short.summary == "Short one-line helper.", "short unchanged")
    expect(short.detail == nil, "short has no detail")

    let verbose = SettingsCopy.concise("The microphone stays open on this machine. A message starts when you say real words, goes into the open thread, and sends itself when you are done.")
    expect(verbose.summary == "The microphone stays open on this machine.", "first sentence extracted")
    expect(!verbose.summary.contains("…"), "never cuts mid-sentence with ellipsis")
    expect(verbose.detail != nil && verbose.detail!.contains("sends itself"), "full detail preserved")

    let longSingle = SettingsCopy.concise("A small cloud server that stays on, set up and managed by Backplane on your hosting account.")
    expect(longSingle.summary == "A small cloud server that stays on, set up and managed by Backplane on your hosting account.", "single sentence kept intact without ellipsis")
    expect(longSingle.detail == nil, "single sentence has no extra detail")

    expect(SettingsCopy.cleanOfflineError("offline Can't reach 10.0.2.2:3898: check network") == "Can't reach 10.0.2.2:3898: check network", "strip offline prefix")
    expect(SettingsCopy.cleanOfflineError("offline: timed out") == "Timed out", "capitalize after offline:")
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

// 6. Optimistic pending state for slow Settings -> Machines actions
do {
    expect(DPageActionPending.pendingLabel(action: "machine-home", value: "p1") == "Moving…", "machine-home -> Moving…")
    expect(DPageActionPending.pendingLabel(action: "machine-home-replace", value: "p1") == "Moving…", "machine-home-replace -> Moving…")
    expect(DPageActionPending.pendingLabel(action: "machine-home-reclaim", value: "reclaim") == "Reclaiming…", "machine-home-reclaim -> Reclaiming…")
    expect(DPageActionPending.pendingLabel(action: "machine-home-preflight", value: "p1") == "Checking…", "machine-home-preflight -> Checking…")
    expect(DPageActionPending.pendingLabel(action: "fleet-update-start", value: "p1") == "Updating…", "fleet-update-start -> Updating…")
    expect(DPageActionPending.pendingLabel(action: "fleet-update-retry", value: "p1") == "Retrying…", "fleet-update-retry -> Retrying…")
    expect(DPageActionPending.pendingLabel(action: "fleet-update-cancel", value: "") == "Cancelling…", "fleet-update-cancel -> Cancelling…")
    expect(DPageActionPending.pendingLabel(action: "alwayson-move", value: "p1") == "Moving…", "alwayson-move -> Moving…")
    expect(DPageActionPending.pendingLabel(action: "alwayson-move-replace", value: "p1") == "Moving…", "alwayson-move-replace -> Moving…")
    expect(DPageActionPending.pendingLabel(action: "secret-save", value: "@signin\u{1f}p1\u{1f}claude") == "Sending…", "secret-save @signin -> Sending…")
    expect(DPageActionPending.pendingLabel(action: "secret-save", value: "@signin-sync") == "Sending…", "secret-save @signin-sync -> Sending…")
    expect(DPageActionPending.pendingLabel(action: "secret-save", value: "mcp-gh\u{1f}tok") == nil, "non-signin secret-save -> nil")
    expect(DPageActionPending.pendingLabel(action: "machine-signin", value: "p1\u{1f}claude") == "Starting…", "machine-signin -> Starting…")
    expect(DPageActionPending.pendingLabel(action: "machine-signin-install", value: "p1\u{1f}grok") == "Installing…", "machine-signin-install -> Installing…")
    expect(DPageActionPending.pendingLabel(action: "machine-signin-open", value: "p1") == "Checking…", "machine-signin-open -> Checking…")
    expect(DPageActionPending.pendingLabel(action: "enterprise-connect", value: "vm1") == "Connecting…", "enterprise-connect -> Connecting…")
    expect(DPageActionPending.pendingLabel(action: "enterprise-vm-connect", value: "vm1") == "Connecting…", "enterprise-vm-connect -> Connecting…")
    expect(DPageActionPending.pendingLabel(action: "copy", value: "abc") == nil, "copy -> nil")

    var p = DPageActionPending()
    expect(p.start(action: "alwayson-move", value: "p1"), "first tap starts pending")
    expect(p.labelFor(action: "alwayson-move", value: "p1") == "Moving…", "shows Moving… immediately")
    expect(!p.start(action: "alwayson-move", value: "p1"), "double-tap is rejected while in flight")
    p.finish(action: "alwayson-move", value: "p1")
    expect(!p.isPending(action: "alwayson-move", value: "p1"), "clears on finish")
    expect(p.start(action: "alwayson-move", value: "p1"), "can start again after finish")
}

print("SettingsModelTests: all 6 suites passed")

do {
    var choice = StreamerChoice()
    choice.choose(true)
    choice.receive(false)
    expect(choice.on && choice.pending, "stale hello")
    choice.choose(false)
    choice.acknowledged(true)
    expect(!choice.on && choice.pending, "late reply")
    choice.acknowledged(false)
    choice.receive(true)
    expect(choice.on && !choice.pending, "remote switch")
    let mask = StreamerMask([("private-box", "machine"), ("prototype", "Project 1")])
    expect(mask.shown("Call +1 415 55…") == "Call •••…", "truncated phone")
    expect(mask.shown("Call +1 415 55...") == "Call •••...", "truncated phone ASCII")
    expect(mask.shown("private-box Prototype") == "machine Project 1", "inventory")
    let inventory = StreamerMask([("Studio", "account 1")], slots: ["docs": "Project 1", "test": "Group 1"], accounts: ["Studio"])
    expect(inventory.shown("Docs") == "Project 1" && inventory.shown("test") == "Group 1", "short and generic slots")
    expect(inventory.shown("studio Studio") == "studio account 1", "case-sensitive account")
    expect(inventory.shown("https://lab.tail7.ts.net:8443/x") == "https://•••.ts.net:8443/x", "URL structure")
    expect(inventory.shown("bp1:http://hub:1:peer:abc") == "bp1:http://hub:1:•••", "machine invite")
    if let path = CommandLine.arguments.dropFirst().first {
        let cases = try JSONDecoder().decode([[String]].self, from: Data(contentsOf: URL(fileURLWithPath: path)))
        for pair in cases {
            let out = mask.shown(pair[0])
            expect(out == pair[1], "mask \(pair[0]) -> \(out)")
        }
        print("Streamer: \(cases.count) fixtures passed")
    }
}
