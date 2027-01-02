package dev.backplane.mobile

/**
 * Canonical Settings IA shared 1:1 across GPUI, Web, iOS, and Android.
 * Order, slugs, single-noun nav labels, and page headers are locked across all four clients.
 */
enum class SettingsSectionId(
    val slug: String,
    val navLabel: String,
    val pageHeader: String,
    val groupBucket: Int,
) {
    GENERAL("general", "General", "General", 0),
    ACCOUNTS("accounts", "Accounts", "Accounts & Providers", 0),
    ENTERPRISE("enterprise", "Enterprise", "Enterprise & Cloud", 0),
    NOTIFICATIONS("notifications", "Notifications", "Notifications", 0),
    AGENTS("agents", "Agents", "Agents & Permissions", 1),
    VOICE("voice", "Voice", "Voice & Audio", 1),
    MACHINES("machines", "Machines", "Machines & Pairing", 1),
    EDITORS("editors", "Editors", "Hardware & Editors", 1),
    LABS("labs", "Labs", "Labs", 2),
    ABOUT("about", "About", "About & System", 2);

    val testTag: String
        get() = when (this) {
            ACCOUNTS -> "settings.accounts"
            ENTERPRISE -> "settings.hubs"
            GENERAL -> "settings.appearance"
            ABOUT -> "settings.updates"
            else -> "settings.$slug"
        }

    companion object {
        /** Maps canonical and legacy page IDs (including hub `canon()` aliases) so deep links never break. */
        fun canonical(raw: String): SettingsSectionId? {
            val trimmed = raw.trim().lowercase()
            val key = if (trimmed.startsWith("settings.")) trimmed.removePrefix("settings.") else trimmed
            return when (key) {
                "general", "appearance", "browser", "threads", "git", "mouse", "keyboard", "lang" -> GENERAL
                "accounts", "providers", "limits", "keys", "usage", "ordering" -> ACCOUNTS
                "enterprise", "hubs", "hub", "cloud" -> ENTERPRISE
                "notifications", "notify", "alerts", "timezone" -> NOTIFICATIONS
                "agents", "permissions", "sandbox", "bots", "cats", "mcp", "skills", "rules", "writing" -> AGENTS
                "voice", "ring", "audio" -> VOICE
                "machines", "devices", "home", "pairing", "web" -> MACHINES
                "labs" -> LABS
                "editors", "hardware", "cad" -> EDITORS
                "about", "updates", "privacy", "setup", "diagnostics", "advanced", "improvements", "improve", "network", "import", "developer" -> ABOUT
                else -> null
            }
        }
    }
}

/**
 * Pure copy helpers that keep hub-driven rows crisp (<= 1 short helper line by default,
 * with any multi-sentence detail tucked behind an expandable info disclosure).
 */
object SettingsCopy {
    data class ConciseNote(val summary: String, val detail: String?)

    /**
     * Splits a multi-sentence hub note into the complete first sentence (`summary`)
     * plus an optional expandable full detail string when additional sentences exist.
     * Never cuts mid-sentence or emits an ellipsis.
     */
    fun concise(raw: String): ConciseNote {
        val cleaned = raw
            .replace("\r\n", "\n")
            .split('\n')
            .map { it.trim() }
            .filter { it.isNotEmpty() }
            .joinToString(" ")
        if (cleaned.isEmpty()) return ConciseNote("", null)

        val sentenceSplit = Regex("(?<=[.!?])\\s+").find(cleaned)
        if (sentenceSplit != null) {
            val firstSentence = cleaned.substring(0, sentenceSplit.range.first).trim()
            val rest = cleaned.substring(sentenceSplit.range.last + 1).trim()
            return ConciseNote(firstSentence, if (rest.isNotEmpty()) cleaned else null)
        }
        return ConciseNote(cleaned, null)
    }

    fun cleanOfflineError(raw: String): String {
        var s = raw.trim()
        if (s.lowercase().startsWith("offline ")) s = s.drop("offline ".length).trim()
        if (s.lowercase().startsWith("offline:")) s = s.drop("offline:".length).trim()
        if (s.isEmpty()) return ""
        return s.replaceFirstChar { it.uppercase() }
    }
}

data class SettingsCapabilities(
    val accounts: Boolean = false,
    val mcpsettings: Boolean = false,
    val approvalcards: Boolean = false,
    val cats: Boolean = false,
    val hasDeletableBots: Boolean = false,
    val voice: Boolean = false,
    val ring: Boolean = false,
    val machines: Boolean = false,
    val devices: Boolean = false,
    val hasHome: Boolean = false,
    val browserstart: Boolean = false,
    val notifysettings: Boolean = false,
    val push: Boolean = false,
    val editors: Boolean = false,
    val sandbox: Boolean = false,
)

data class SettingsSearchEntry(
    val section: SettingsSectionId,
    val rowId: String,
    val title: String,
    val subtitle: String = "",
    val keywords: List<String> = emptyList(),
    val inAdvanced: Boolean = false,
) {
    val id: String get() = "${section.slug}/$rowId"
}

data class SettingsSearchHit(
    val entry: SettingsSearchEntry,
    /** 0 = title prefix, 1 = title contains, 2 = keyword/synonym, 3 = subtitle or section name */
    val rank: Int,
    /** Non-null when matched via a synonym/keyword rather than the visible title. */
    val matchedKeyword: String? = null,
) {
    val id: String get() = entry.id
}

/** Pure, unit-tested Settings IA visibility and search engine (1:1 mirror of iOS SettingsModel.swift). */
object SettingsCatalog {
    fun visibleSections(cap: SettingsCapabilities): List<SettingsSectionId> =
        SettingsSectionId.entries.filter { section ->
            when (section) {
                SettingsSectionId.GENERAL,
                SettingsSectionId.ENTERPRISE,
                SettingsSectionId.NOTIFICATIONS,
                SettingsSectionId.ABOUT -> true
                SettingsSectionId.ACCOUNTS -> cap.accounts
                SettingsSectionId.AGENTS -> cap.cats || cap.hasDeletableBots || cap.approvalcards || cap.mcpsettings || cap.sandbox
                SettingsSectionId.VOICE -> cap.voice || cap.ring
                SettingsSectionId.MACHINES -> cap.hasHome || cap.machines || cap.devices
                SettingsSectionId.LABS, SettingsSectionId.EDITORS -> cap.editors
            }
        }

    fun groupedSections(cap: SettingsCapabilities): List<List<SettingsSectionId>> {
        val visible = visibleSections(cap)
        return listOf(0, 1, 2).mapNotNull { bucket ->
            val group = visible.filter { it.groupBucket == bucket }
            group.takeIf { it.isNotEmpty() }
        }
    }

    fun searchEntries(cap: SettingsCapabilities): List<SettingsSearchEntry> {
        val list = mutableListOf(
            // General
            SettingsSearchEntry(SettingsSectionId.GENERAL, "theme", "Appearance", "System, Light, or Dark", listOf("theme", "dark", "light", "dark mode", "light mode", "color", "colour")),
            SettingsSearchEntry(SettingsSectionId.GENERAL, "language", "Language", "App display language", listOf("locale", "english", "japanese", "spanish", "ja", "es", "en")),
            SettingsSearchEntry(SettingsSectionId.GENERAL, "textsize", "Text size", "System or custom scale", listOf("font", "font size", "scale", "bigger", "smaller")),
            SettingsSearchEntry(SettingsSectionId.GENERAL, "viewerbg", "3D viewer background", "Auto, Light, Dark, or Custom", listOf("3d", "background", "backdrop", "swatch", "hex", "cad", "mech")),
        )
        if (cap.browserstart) {
            list += SettingsSearchEntry(SettingsSectionId.GENERAL, "browser", "Browser start page", "Default URL for new tabs", listOf("browser", "start page", "homepage", "url", "web"))
        }
        // Accounts
        if (cap.accounts) {
            list += SettingsSearchEntry(SettingsSectionId.ACCOUNTS, "providers", "AI providers", "Sign in and manage accounts", listOf("accounts", "claude", "codex", "antigravity", "grok", "openai", "anthropic", "google", "login", "oauth"))
            list += SettingsSearchEntry(SettingsSectionId.ACCOUNTS, "usage", "Usage & limits", "Active usage windows", listOf("usage", "quota", "limits", "budget", "spend", "rate limit", "5-hour", "weekly"))
        }
        // Enterprise
        list += SettingsSearchEntry(SettingsSectionId.ENTERPRISE, "hubs", "Connected hubs", "Switch, reconnect, or add a hub", listOf("hub", "hubs", "pair", "add hub", "reconnect", "home hub", "switch"))
        list += SettingsSearchEntry(SettingsSectionId.ENTERPRISE, "enterprise", "Enterprise & Cloud", "SSO sign-in and Cloud Hubs", listOf("enterprise", "sso", "cloud", "cloud hub", "cloud vm", "autolink", "organization"))
        list += SettingsSearchEntry(SettingsSectionId.ENTERPRISE, "diagnostics", "Hub diagnostics", "Address, status, and hub logs", listOf("diagnostics", "status", "hub info", "connection", "error", "advanced"), inAdvanced = true)
        list += SettingsSearchEntry(SettingsSectionId.ENTERPRISE, "forget", "Forget hub", "Remove saved hub from this device", listOf("forget", "remove hub", "disconnect", "unpair"))
        // Notifications (extensible for sibling notifications swarm)
        list += SettingsSearchEntry(SettingsSectionId.NOTIFICATIONS, "alerts", "Alerts on this phone", "Push notifications on this device", listOf("alerts", "push", "mute", "notifications", "dnd"))
        list += SettingsSearchEntry(SettingsSectionId.NOTIFICATIONS, "haptics", "Haptics", "Tactile feedback on taps", listOf("haptics", "vibrate", "vibration"))
        list += SettingsSearchEntry(SettingsSectionId.NOTIFICATIONS, "quiet", "Quiet hours", "Mute alerts during scheduled hours", listOf("quiet", "dnd", "do not disturb", "sleep", "schedule", "urgent", "timezone"))
        if (cap.notifysettings) {
            list += SettingsSearchEntry(SettingsSectionId.NOTIFICATIONS, "rules", "Notification rules", "Hub alert categories and webhook", listOf("rules", "webhook", "categories", "needs me", "settled", "reminders", "push", "sound"))
        }
        // Agents
        if (cap.cats) {
            list += SettingsSearchEntry(SettingsSectionId.AGENTS, "assistant", "Assistant", "Name, color, and avatar", listOf("assistant", "uberbot", "cat", "name", "colour", "color", "avatar"))
        }
        if (cap.hasDeletableBots) {
            list += SettingsSearchEntry(SettingsSectionId.AGENTS, "bots", "Bots", "Manage or delete custom bots", listOf("bots", "delete bot", "agent"))
        }
        if (cap.sandbox) {
            list += SettingsSearchEntry(SettingsSectionId.AGENTS, "sandbox", "Sandbox", "What agent CLIs may write, read and reach", listOf("sandbox", "shield", "bwrap", "landlock", "seatbelt", "strict", "workspace", "writable", "network"))
        }
        if (cap.approvalcards) {
            list += SettingsSearchEntry(SettingsSectionId.AGENTS, "permissions", "Permissions", "Saved tool approval grants", listOf("permissions", "grants", "approval", "revoke", "tools", "allow"))
        }
        if (cap.mcpsettings) {
            list += SettingsSearchEntry(SettingsSectionId.AGENTS, "mcp", "MCP servers", "External tool servers for agents", listOf("mcp", "servers", "tools", "plugins", "extensions"))
        }
        // Voice
        if (cap.voice) {
            list += SettingsSearchEntry(SettingsSectionId.VOICE, "dictation", "Speech to text", "Voice dictation and microphone", listOf("voice", "dictation", "mic", "microphone", "speech", "transcribe", "whisper", "always on", "auto-send", "auto send", "autosend"))
            list += SettingsSearchEntry(SettingsSectionId.VOICE, "voice-adv", "Voice dictionary & commands", "Custom terms and silence tuning", listOf("dictionary", "learned fixes", "eagerness", "silence", "voice commands", "advanced"), inAdvanced = true)
        }
        if (cap.ring) {
            list += SettingsSearchEntry(SettingsSectionId.VOICE, "ring", "Ring & recordings", "Pebble Index wearable voice notes", listOf("ring", "pebble", "pebble index", "recordings", "notes", "wearable"))
        }
        // Machines
        if (cap.hasHome) {
            list += SettingsSearchEntry(SettingsSectionId.MACHINES, "home", "Home machine", "Where your assistant runs", listOf("home", "home machine", "move here", "fleet", "presence", "cloud vm"))
        }
        if (cap.machines) {
            list += SettingsSearchEntry(SettingsSectionId.MACHINES, "machines", "Paired machines", "Linked computers and remote hosts", listOf("machines", "computers", "linked", "pair", "tailscale", "remote"))
        }
        if (cap.devices) {
            list += SettingsSearchEntry(SettingsSectionId.MACHINES, "devices", "Paired devices", "Phones, web access, and QR pairing", listOf("devices", "phone", "qr", "web ui", "shared files", "add device"))
        }
        if (cap.editors) {
            list += SettingsSearchEntry(SettingsSectionId.LABS, "bloodroute", "Bloodroute", "", listOf("labs", "beta", "experimental", "autorouter", "router"))
            list += SettingsSearchEntry(SettingsSectionId.LABS, "kicad-code", "KiCad Code Mode", "Sandboxed scripts for KiCad", listOf("labs", "beta", "experimental"))
            list += SettingsSearchEntry(SettingsSectionId.LABS, "kicad-blood", "Backplane-eCAD (Experimental)", "Experimental KiCad-compatible editor", listOf("labs", "experimental", "backplane-ecad", "ecad", "blood", "kicad"))
        }
        // About
        list += SettingsSearchEntry(SettingsSectionId.ABOUT, "updates", "Updates", "Hub version and release channel", listOf("updates", "version", "stable", "beta", "check now", "upgrade"))
        list += SettingsSearchEntry(SettingsSectionId.ABOUT, "improvements", "Improvements", "Send feedback or ideas", listOf("improvements", "feedback", "suggestions", "bugs"))
        list += SettingsSearchEntry(SettingsSectionId.ABOUT, "diagnostics", "System diagnostics", "Build, hub address, and capabilities", listOf("diagnostics", "advanced", "debug", "build", "version", "tailscale"), inAdvanced = true)
        list += SettingsSearchEntry(SettingsSectionId.ABOUT, "unpair", "Unpair this device", "Disconnect this device from its hub", listOf("unpair", "reset", "sign out", "forget"))
        return list
    }

    fun search(rawQuery: String, entries: List<SettingsSearchEntry>): List<SettingsSearchHit> {
        val q = rawQuery.trim().lowercase()
        if (q.isEmpty()) return emptyList()
        val tokens = q.split(Regex("\\s+")).filter { it.isNotEmpty() }
        if (tokens.isEmpty()) return emptyList()

        val hits = mutableListOf<SettingsSearchHit>()
        for (entry in entries) {
            val title = entry.title.lowercase()
            val subtitle = entry.subtitle.lowercase()
            val sectionLabel = entry.section.navLabel.lowercase()
            val sectionHeader = entry.section.pageHeader.lowercase()
            val keywordsLower = entry.keywords.map { it.lowercase() }

            val allMatch = tokens.all { tok ->
                title.contains(tok) ||
                    subtitle.contains(tok) ||
                    sectionLabel.contains(tok) ||
                    sectionHeader.contains(tok) ||
                    keywordsLower.any { it.contains(tok) }
            }
            if (!allMatch) continue

            when {
                title.startsWith(q) -> hits += SettingsSearchHit(entry, rank = 0)
                title.contains(q) || tokens.all { title.contains(it) } -> hits += SettingsSearchHit(entry, rank = 1)
                else -> {
                    val kwIdx = keywordsLower.indexOfFirst { kw -> kw.contains(q) || tokens.any { kw.contains(it) } }
                    if (kwIdx >= 0) {
                        hits += SettingsSearchHit(entry, rank = 2, matchedKeyword = entry.keywords[kwIdx])
                    } else {
                        hits += SettingsSearchHit(entry, rank = 3)
                    }
                }
            }
        }

        return hits.sortedWith(
            compareBy<SettingsSearchHit> { it.rank }
                .thenBy { it.entry.section.ordinal }
                .thenBy { it.entry.title.lowercase() }
        )
    }
}

data class BloodButton(
    val label: String,
    val action: String,
    val value: String,
)

data class BloodOffer(
    val label: String,
    val note: String,
    val active: Boolean,
    val running: Boolean,
    val buttons: List<BloodButton>,
    val confirmNote: String = "",
    val confirmVersion: String = "",
    val confirmLabel: String = "",
)

sealed class BloodAction {
    data class Install(val label: String, val version: String, val confirmNote: String, val confirmLabel: String) : BloodAction()
    data class Engine(val label: String, val engine: String) : BloodAction()
}

/** Pure decision for the Settings -> Labs Backplane-eCAD button; never installs without explicit confirmation. */
fun bloodAction(offer: BloodOffer?): BloodAction? {
    if (offer == null || offer.running) return null
    val btn = offer.buttons.firstOrNull() ?: return null
    return when (btn.action) {
        "kicad-blood-ask" -> {
            if (offer.confirmVersion.isBlank()) return null
            val note = offer.confirmNote.ifBlank { offer.note }
            val confirmLabel = offer.confirmLabel.ifBlank { btn.label }
            BloodAction.Install(
                label = btn.label,
                version = offer.confirmVersion,
                confirmNote = note,
                confirmLabel = confirmLabel,
            )
        }
        "setting" -> {
            val engine = btn.value.removePrefix("kicad.engine=")
            if (engine.isBlank() || engine == btn.value) null else BloodAction.Engine(btn.label, engine)
        }
        else -> null
    }
}

enum class BloodPending { NONE, INSTALL, SWITCH_TO_LEGACY, SWITCH_TO_BLOOD }

data class BloodRowState(
    val shown: BloodOffer?,
    val keepPolling: Boolean,
    val settled: Boolean,
    val nextDelayMs: Long,
)

const val BLOOD_POLL_FAST_MS = 400L
const val BLOOD_POLL_SLOW_MS = 1_500L
const val BLOOD_POLL_FAST_WINDOW_MS = 5_000L
const val BLOOD_WAIT_TIMEOUT_MS = 60_000L

/** True when a hub-supplied row is itself in progress (downloading/unpacking or switching without buttons). */
fun bloodNeedsPoll(offer: BloodOffer?): Boolean =
    offer != null && (offer.running || (!offer.active && offer.buttons.isEmpty()))

/**
 * Pure keep / wait / drop decision for the Settings -> Labs Backplane-eCAD row.
 * `elapsedMs` is time spent in a non-running gap while waiting for `pending` to settle.
 */
fun reconcileBloodOffer(
    previous: BloodOffer?,
    incoming: BloodOffer?,
    pending: BloodPending,
    elapsedMs: Long,
): BloodRowState {
    if (pending == BloodPending.NONE) {
        if (incoming == null) return BloodRowState(shown = null, keepPolling = false, settled = true, nextDelayMs = 0L)
        if (incoming.running) {
            return BloodRowState(shown = incoming, keepPolling = true, settled = false, nextDelayMs = BLOOD_POLL_SLOW_MS)
        }
        if (!incoming.active && incoming.buttons.isEmpty()) {
            if (elapsedMs >= BLOOD_WAIT_TIMEOUT_MS) {
                return BloodRowState(shown = incoming, keepPolling = false, settled = true, nextDelayMs = 0L)
            }
            val delay = if (elapsedMs < BLOOD_POLL_FAST_WINDOW_MS) BLOOD_POLL_FAST_MS else BLOOD_POLL_SLOW_MS
            return BloodRowState(shown = incoming, keepPolling = true, settled = false, nextDelayMs = delay)
        }
        return BloodRowState(shown = incoming, keepPolling = false, settled = true, nextDelayMs = 0L)
    }
    if (incoming?.running == true) {
        return BloodRowState(shown = incoming, keepPolling = true, settled = false, nextDelayMs = BLOOD_POLL_SLOW_MS)
    }
    val firstBtn = incoming?.buttons?.firstOrNull()
    val btnVal = firstBtn?.value
    val isSettled = when (pending) {
        BloodPending.NONE -> true
        BloodPending.INSTALL ->
            incoming != null && (
                incoming.active ||
                    btnVal == "kicad.engine=legacy" ||
                    (firstBtn?.action == "kicad-blood-ask" && (previous?.running == true || (previous != null && incoming.note != previous.note)))
                )
        BloodPending.SWITCH_TO_BLOOD ->
            incoming != null && (incoming.active || btnVal == "kicad.engine=legacy")
        BloodPending.SWITCH_TO_LEGACY ->
            incoming != null && btnVal == "kicad.engine=auto"
    }
    if (isSettled) {
        return BloodRowState(shown = incoming, keepPolling = false, settled = true, nextDelayMs = 0L)
    }
    if (elapsedMs >= BLOOD_WAIT_TIMEOUT_MS) {
        return BloodRowState(shown = incoming, keepPolling = false, settled = true, nextDelayMs = 0L)
    }
    val delay = if (elapsedMs < BLOOD_POLL_FAST_WINDOW_MS) BLOOD_POLL_FAST_MS else BLOOD_POLL_SLOW_MS
    return BloodRowState(shown = incoming ?: previous, keepPolling = true, settled = false, nextDelayMs = delay)
}
