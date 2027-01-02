import Foundation

private func check(_ cond: Bool, _ msg: String) {
    if !cond {
        fputs("FAIL: \(msg)\n", stderr)
        exit(1)
    }
}

var accountErrors = AccountErrors(action: "wrong attempt", read: "offline")
accountErrors.refreshed(from: "connecting", url: "one", to: "connecting", url: "one")
check(accountErrors.message == "wrong attempt", "account poll preserves a refusal")
accountErrors.refreshed(from: "connecting", url: "one", to: "connected", url: "one")
check(accountErrors.message.isEmpty, "finished sign-in clears the refusal")
accountErrors.action = "old attempt"
accountErrors.refreshed(from: "connecting", url: "one", to: "connecting", url: "two")
check(accountErrors.message.isEmpty, "new sign-in address clears the refusal")
accountErrors.action = ""
check(accountErrors.message.isEmpty, "successful retry clears the refusal")

check(ImprovementSend.canClear("idea", visible: "idea", stored: "idea"), "acknowledged idea")
check(!ImprovementSend.canClear("idea", visible: "next", stored: "idea"), "new edit")
check(!ImprovementSend.canClear("idea", visible: "idea", stored: "next"), "new edit after reopening")
for enabled in [true, false] {
    let snapshot = Data(#"{"enabled":\#(enabled),"soloCalendar":true,"rhythm":"manual","pendingCount":3}"#.utf8)
    let settings = try JSONDecoder().decode(FocusPreferences.self, from: snapshot)
    check(settings == FocusPreferences(enabled: enabled, soloCalendar: true, rhythm: "manual"), "focus.setting.set answers with the saved preferences")
}

var botName = BotNameField()
botName.receive("old")
botName.text = "next"
botName.receive("saved")
check(botName.text == "next", "late rename preserves newer typing")
botName.text = ""
botName.receive("changed")
check(botName.text.isEmpty, "intentional deletion survives refresh")
botName.text = "changed"
botName.receive("new")
check(botName.text == "new", "clean field follows external rename")

// 1. Missing or running offer yields no action (older hubs & in-progress downloads).
check(bloodAction(nil) == nil, "nil offer should yield nil")
let running = BloodOffer(
    label: "Backplane-eCAD (Experimental)",
    note: "Downloading…",
    active: false,
    running: true,
    buttons: [BloodButton(label: "Install", action: "kicad-blood-ask", value: "")],
    confirmation: BloodConfirm(
        note: "Downloads experimental Backplane-eCAD 10.99.0-bp.18.0…",
        buttons: [BloodButton(label: "Install", action: "kicad-blood-install", value: "10.99.0-bp.18.0")]
    )
)
check(bloodAction(running) == nil, "running offer should yield nil")

// 2. Ask-install requires an explicit confirmation button with a non-empty version.
let ask = BloodOffer(
    label: "Backplane-eCAD (Experimental)",
    note: "An experimental version…",
    active: false,
    running: false,
    buttons: [BloodButton(label: "Install", action: "kicad-blood-ask", value: "")],
    confirmation: BloodConfirm(
        note: "Downloads experimental Backplane-eCAD 10.99.0-bp.18.0…",
        buttons: [BloodButton(label: "Install", action: "kicad-blood-install", value: "10.99.0-bp.18.0")]
    )
)
check(
    bloodAction(ask) == .install(
        label: "Install",
        version: "10.99.0-bp.18.0",
        confirmNote: "Downloads experimental Backplane-eCAD 10.99.0-bp.18.0…",
        confirmLabel: "Install"
    ),
    "ask offer should resolve to .install"
)

let askNoVersion = BloodOffer(
    label: ask.label, note: ask.note, active: false, running: false,
    buttons: ask.buttons,
    confirmation: BloodConfirm(note: "note", buttons: [BloodButton(label: "Install", action: "kicad-blood-install", value: "")])
)
check(bloodAction(askNoVersion) == nil, "empty confirm version should yield nil")

// 3. Switch back and switch forward via setting action.
let goBack = BloodOffer(
    label: "Backplane-eCAD (Experimental)",
    note: "Using experimental Backplane-eCAD 10.99.0-bp.18.0.",
    active: true,
    running: false,
    buttons: [BloodButton(label: "Go back to 10.99.0-bp.17.3", action: "setting", value: "kicad.engine=legacy")],
    confirmation: nil
)
check(
    bloodAction(goBack) == .engine(label: "Go back to 10.99.0-bp.17.3", engine: "legacy"),
    "goBack should resolve to .engine(legacy)"
)

let useBlood = BloodOffer(
    label: goBack.label, note: goBack.note, active: false, running: false,
    buttons: [BloodButton(label: "Use Backplane-eCAD", action: "setting", value: "kicad.engine=auto")],
    confirmation: nil
)
check(
    bloodAction(useBlood) == .engine(label: "Use Backplane-eCAD", engine: "auto"),
    "useBlood should resolve to .engine(auto)"
)

// 4. Settings search finds Backplane-eCAD under Labs when editors capability is present.
let entries = SettingsCatalog.searchEntries(for: SettingsCapabilities(editors: true))
let hits = SettingsCatalog.search("Backplane-eCAD", in: entries)
check(hits.first?.entry.rowId == "kicad-blood", "search should rank kicad-blood first")
check(hits.first?.entry.section == .labs, "kicad-blood should live in .labs")

// 5. Reconcile keep / wait / drop: older hub nil, switch nil gap, and install nil gap.
check(
    reconcileBloodOffer(previous: nil, incoming: nil, pending: .none, elapsedMs: 0)
        == BloodRowState(shown: nil, keepPolling: false, settled: true, nextDelayMs: 0),
    "older hub nil should drop and not poll"
)
check(
    reconcileBloodOffer(previous: goBack, incoming: nil, pending: .switchToLegacy, elapsedMs: 1_000)
        == BloodRowState(shown: goBack, keepPolling: true, settled: false, nextDelayMs: bloodPollFastMs),
    "switch nil gap under 5s should keep previous and poll at 400ms"
)
check(
    reconcileBloodOffer(previous: goBack, incoming: nil, pending: .switchToLegacy, elapsedMs: 6_000)
        == BloodRowState(shown: goBack, keepPolling: true, settled: false, nextDelayMs: bloodPollSlowMs),
    "switch nil gap over 5s should keep previous and poll at 1500ms"
)
check(
    reconcileBloodOffer(previous: goBack, incoming: nil, pending: .switchToLegacy, elapsedMs: bloodWaitTimeoutMs)
        == BloodRowState(shown: nil, keepPolling: false, settled: true, nextDelayMs: 0),
    "switch nil gap at 60s should drop"
)
check(
    reconcileBloodOffer(previous: goBack, incoming: useBlood, pending: .switchToLegacy, elapsedMs: 1_200)
        == BloodRowState(shown: useBlood, keepPolling: false, settled: true, nextDelayMs: 0),
    "switch settles on Use Backplane-eCAD"
)
check(
    reconcileBloodOffer(previous: goBack, incoming: running, pending: .install, elapsedMs: 90_000)
        == BloodRowState(shown: running, keepPolling: true, settled: false, nextDelayMs: bloodPollSlowMs),
    "running install should keep polling at 1500ms"
)
check(
    reconcileBloodOffer(previous: running, incoming: nil, pending: .install, elapsedMs: 800)
        == BloodRowState(shown: running, keepPolling: true, settled: false, nextDelayMs: bloodPollFastMs),
    "post-install nil gap should keep last row and poll at 400ms"
)
check(
    reconcileBloodOffer(previous: running, incoming: nil, pending: .install, elapsedMs: bloodWaitTimeoutMs)
        == BloodRowState(shown: nil, keepPolling: false, settled: true, nextDelayMs: 0),
    "post-install nil gap at 60s should drop"
)
check(
    reconcileBloodOffer(previous: running, incoming: goBack, pending: .install, elapsedMs: 1_600)
        == BloodRowState(shown: goBack, keepPolling: false, settled: true, nextDelayMs: 0),
    "install settles when active Blood row arrives"
)

// 6. Failed install settles immediately so "Try again" is enabled (after running or on fast failure with changed note).
let failedInstall = BloodOffer(
    label: ask.label,
    note: "Download failed: connection reset",
    active: false,
    running: false,
    buttons: [BloodButton(label: "Try again", action: "kicad-blood-ask", value: "")],
    confirmation: ask.confirmation
)
check(
    reconcileBloodOffer(previous: running, incoming: failedInstall, pending: .install, elapsedMs: 400)
        == BloodRowState(shown: failedInstall, keepPolling: false, settled: true, nextDelayMs: 0),
    "failed install after running should settle immediately"
)
check(
    reconcileBloodOffer(previous: ask, incoming: failedInstall, pending: .install, elapsedMs: 400)
        == BloodRowState(shown: failedInstall, keepPolling: false, settled: true, nextDelayMs: 0),
    "fast failed install with changed note should settle immediately"
)
check(
    reconcileBloodOffer(previous: ask, incoming: ask, pending: .install, elapsedMs: 400)
        == BloodRowState(shown: ask, keepPolling: true, settled: false, nextDelayMs: bloodPollFastMs),
    "unchanged pre-install row should keep polling"
)

// Notifications: the hub's rows without a control of the phone's own, and none that has one (no doubles)
check(NotifyRows.refusal("unregistered", from: "a", current: "a") == "unregistered", "device refusal is shown")
check(NotifyRows.refusal("", from: "a", current: "a") == nil && NotifyRows.refusal("late", from: "a", current: "b") == nil, "success and another hub trigger no alert")
for (action, value) in [("notify-quiet", "on"), ("notify-quiet", "save"), ("setting", "notify.sound=on"), ("setting", "notify.quiet.urgent=off")] { check(NotifyRows.other(action, value), "drawn: " + action + " " + value) }
for (action, value) in [("setting", "notify.needs=on"), ("setting", "notify.reminders=off"), ("notify-mute", "ab=on"), ("notify-sound-test", ""), ("setting", "notify.desk.timeout.s=120")] { check(!NotifyRows.other(action, value), "not twice: " + action + " " + value) }

// 7. Labs opened mid-switch (pending == .none): inactive buttonless "Switching to…" row keeps polling up to 60s.
let switching = BloodOffer(
    label: goBack.label,
    note: "Switching to Backplane KiCad 10.99.0-bp.17.3…",
    active: false,
    running: false,
    buttons: [],
    confirmation: nil
)
let activeNoButtons = BloodOffer(
    label: goBack.label,
    note: goBack.note,
    active: true,
    running: false,
    buttons: [],
    confirmation: nil
)
check(bloodNeedsPoll(switching), "inactive buttonless switching row should need polling")
check(!bloodNeedsPoll(activeNoButtons), "active buttonless row should not need polling")
check(!bloodNeedsPoll(useBlood), "settled row with button should not need polling")
check(
    reconcileBloodOffer(previous: nil, incoming: switching, pending: .none, elapsedMs: 0)
        == BloodRowState(shown: switching, keepPolling: true, settled: false, nextDelayMs: bloodPollFastMs),
    "mid-switch row at 0ms should poll at 400ms"
)
check(
    reconcileBloodOffer(previous: switching, incoming: switching, pending: .none, elapsedMs: 6_000)
        == BloodRowState(shown: switching, keepPolling: true, settled: false, nextDelayMs: bloodPollSlowMs),
    "mid-switch row at 6s should poll at 1500ms"
)
check(
    reconcileBloodOffer(previous: switching, incoming: switching, pending: .none, elapsedMs: bloodWaitTimeoutMs)
        == BloodRowState(shown: switching, keepPolling: false, settled: true, nextDelayMs: 0),
    "mid-switch row at 60s should stop polling"
)
check(
    reconcileBloodOffer(previous: switching, incoming: useBlood, pending: .none, elapsedMs: 800)
        == BloodRowState(shown: useBlood, keepPolling: false, settled: true, nextDelayMs: 0),
    "mid-switch settles when Use Backplane-eCAD arrives"
)
check(
    reconcileBloodOffer(previous: nil, incoming: activeNoButtons, pending: .none, elapsedMs: 0)
        == BloodRowState(shown: activeNoButtons, keepPolling: false, settled: true, nextDelayMs: 0),
    "active buttonless row should not poll"
)

check(SandboxDraft.afterAdd("first", current: "second") == "second", "next folder survives Add")
check(SandboxDraft.afterAdd("first ", current: "first ") == nil, "unchanged folder clears")
check(SandboxDraft.afterAdd(nil, current: "second") == "second", "typing into a blank field survives")

check(DeviceOwner.matches("a", rows: "a", current: "a"), "own controls")
check(!DeviceOwner.matches("a", rows: "a", current: "b"), "old press before new rows arrive")
check(!DeviceOwner.matches("a", rows: "b", current: "b"), "old press after new rows arrive")
check(!DeviceOwner.matches("", rows: "", current: ""), "no hub owns no controls")

// 6. Search: the words on screen as well as the English ones, every page within reach, a slip of the finger forgiven.
let everything = SettingsCatalog.searchEntries(for: SettingsCapabilities(
    accounts: true, mcpsettings: true, approvalcards: true, sandbox: true, cats: true, hasDeletableBots: true, voice: true, ring: true,
    machines: true, devices: true, hasHome: true, browserstart: true, notifysettings: true, push: true, editors: true))
func first(_ q: String, _ shown: (String) -> String = { $0 }) -> String? { SettingsCatalog.search(q, in: everything, shown: shown).first?.entry.rowId }
for (q, row) in [("dark mode", "theme"), ("streamer", "streamer"), ("screen share", "streamer"), ("tscircuit", "eda-backend"), ("chief of staff", "focus"),
                 ("carplay", "surfaces"), ("widget", "widgets"), ("quiet", "quiet"), ("font", "textsize"), ("mcp", "mcp")] {
    check(first(q) == row, "\(q) should find \(row), found \(first(q) ?? "nothing")")
}
let spanish = ["Language": "Idioma", "Haptics": "Háptica"]
check(first("idioma", { spanish[$0] ?? $0 }) == "language", "the word on screen is found")
check(first("haptica", { spanish[$0] ?? $0 }) == "haptics", "without its accent")
check(first("language", { spanish[$0] ?? $0 }) == "language", "the English word still is")
check(first("langauge") == "language", "two letters swapped")
check(first("notifcation") != nil, "a letter missing")
check(SettingsCatalog.search("zzzzqq", in: everything).isEmpty, "nothing like it")
check(SettingsCatalog.search("  ", in: everything).isEmpty, "blank")
check(!SettingsCatalog.oneSlip("dark", "bar"), "short words are not guessed at")
check(Set(everything.map(\.id)).count == everything.count, "every entry has its own id")
check(everything.first { $0.rowId == "widgets" }?.target == "widgets", "a page of its own")
check(everything.first { $0.rowId == "usage" }?.target == "accounts", "accounts is one page")
check(everything.first { $0.rowId == "theme" }?.target == "settings.general#theme", "a row of a section")

print("SettingsModelTests: all passed")
