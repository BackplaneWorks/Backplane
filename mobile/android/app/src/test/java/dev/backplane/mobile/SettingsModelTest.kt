package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SettingsModelTest {
    @Test
    fun canonicalSectionOrderAndLabelsMatchContract() {
        val ids = SettingsSectionId.entries
        assertEquals(
            listOf("general", "accounts", "enterprise", "notifications", "agents", "voice", "machines", "editors", "labs", "about"),
            ids.map { it.slug },
        )
        assertEquals(
            listOf("General", "Accounts", "Enterprise", "Notifications", "Agents", "Voice", "Machines", "Editors", "Labs", "About"),
            ids.map { it.navLabel },
        )
        assertEquals(
            listOf(
                "General", "Accounts & Providers", "Enterprise & Cloud", "Notifications",
                "Agents & Permissions", "Voice & Audio", "Machines & Pairing", "Hardware & Editors", "Labs", "About & System",
            ),
            ids.map { it.pageHeader },
        )
    }

    @Test
    fun legacyPageIdsMapToCanonicalSections() {
        assertEquals(SettingsSectionId.GENERAL, SettingsSectionId.canonical("settings.appearance"))
        assertEquals(SettingsSectionId.GENERAL, SettingsSectionId.canonical("settings.browser"))
        assertEquals(SettingsSectionId.ENTERPRISE, SettingsSectionId.canonical("settings.hubs"))
        assertEquals(SettingsSectionId.AGENTS, SettingsSectionId.canonical("settings.permissions"))
        assertEquals(SettingsSectionId.VOICE, SettingsSectionId.canonical("settings.ring"))
        assertEquals(SettingsSectionId.ABOUT, SettingsSectionId.canonical("settings.updates"))
        assertEquals(SettingsSectionId.ACCOUNTS, SettingsSectionId.canonical("accounts"))
        assertEquals(SettingsSectionId.NOTIFICATIONS, SettingsSectionId.canonical("settings.notifications"))
        assertEquals(SettingsSectionId.MACHINES, SettingsSectionId.canonical("settings.machines"))
        assertEquals(SettingsSectionId.ABOUT, SettingsSectionId.canonical("improve"))
        assertEquals(SettingsSectionId.AGENTS, SettingsSectionId.canonical("writing"))
        assertEquals(SettingsSectionId.GENERAL, SettingsSectionId.canonical("git"))
        assertEquals(SettingsSectionId.ABOUT, SettingsSectionId.canonical("network"))
        assertEquals(SettingsSectionId.ABOUT, SettingsSectionId.canonical("import"))
        assertEquals(SettingsSectionId.ABOUT, SettingsSectionId.canonical("developer"))
        assertNull(SettingsSectionId.canonical("unknown.page"))
    }

    @Test
    fun copyCondensationAndOfflineCleanup() {
        val short = SettingsCopy.concise("Short one-line helper.")
        assertEquals("Short one-line helper.", short.summary)
        assertNull(short.detail)

        val verbose = SettingsCopy.concise("The microphone stays open on this machine. A message starts when you say real words, goes into the open thread, and sends itself when you are done.")
        assertEquals("The microphone stays open on this machine.", verbose.summary)
        assertFalse(verbose.summary.contains("…"))
        assertNotNull(verbose.detail)
        assertTrue(verbose.detail!!.contains("sends itself"))

        val longSingle = SettingsCopy.concise("A small cloud server that stays on, set up and managed by Backplane on your hosting account.")
        assertEquals("A small cloud server that stays on, set up and managed by Backplane on your hosting account.", longSingle.summary)
        assertNull(longSingle.detail)

        assertEquals(1.0f, AppSettings.textScaleFactor("system", 1.0f), 0.001f)
        assertEquals(1.5f, AppSettings.textScaleFactor("system", 1.5f), 0.001f)
        assertEquals(0.88f, AppSettings.textScaleFactor("s", 1.0f), 0.001f)
        assertEquals(1.0f, AppSettings.textScaleFactor("m", 1.5f), 0.001f)
        assertEquals(1.15f, AppSettings.textScaleFactor("l", 1.0f), 0.001f)
        assertEquals(1.32f, AppSettings.textScaleFactor("xl", 1.0f), 0.001f)

        assertEquals("Can't reach 10.0.2.2:3898: check network", SettingsCopy.cleanOfflineError("offline Can't reach 10.0.2.2:3898: check network"))
        assertEquals("Timed out", SettingsCopy.cleanOfflineError("offline: timed out"))
    }

    @Test
    fun visibilityHidesUnsupportedAndNeverShowsEmptyGroups() {
        val minimal = SettingsCapabilities()
        val vis = SettingsCatalog.visibleSections(minimal)
        assertEquals(
            listOf(SettingsSectionId.GENERAL, SettingsSectionId.ENTERPRISE, SettingsSectionId.NOTIFICATIONS, SettingsSectionId.ABOUT),
            vis,
        )
        assertFalse(SettingsSectionId.EDITORS in vis)
        assertTrue(SettingsCatalog.groupedSections(minimal).all { it.isNotEmpty() })

        val full = SettingsCapabilities(
            accounts = true, mcpsettings = true, approvalcards = true, cats = true,
            hasDeletableBots = true, voice = true, ring = true, machines = true,
            devices = true, hasHome = true, browserstart = true, notifysettings = true,
            push = true, editors = false,
        )
        assertEquals(
            listOf(
                SettingsSectionId.GENERAL, SettingsSectionId.ACCOUNTS, SettingsSectionId.ENTERPRISE,
                SettingsSectionId.NOTIFICATIONS, SettingsSectionId.AGENTS, SettingsSectionId.VOICE,
                SettingsSectionId.MACHINES, SettingsSectionId.ABOUT,
            ),
            SettingsCatalog.visibleSections(full),
        )
    }

    @Test
    fun searchRankingAndSynonymMatching() {
        val cap = SettingsCapabilities(
            accounts = true, mcpsettings = true, approvalcards = true, cats = true,
            voice = true, ring = true, machines = true, devices = true, hasHome = true,
            browserstart = true, notifysettings = true,
        )
        val entries = SettingsCatalog.searchEntries(cap)

        // Exact title prefix ranks first
        val appHits = SettingsCatalog.search("appear", entries)
        assertEquals("theme", appHits.first().entry.rowId)
        assertEquals(0, appHits.first().rank)
        assertNull(appHits.first().matchedKeyword)

        // Synonym match surfaces matched keyword
        val dndHits = SettingsCatalog.search("dnd", entries)
        val quietHit = dndHits.firstOrNull { it.entry.section == SettingsSectionId.NOTIFICATIONS && it.entry.rowId == "quiet" }
        assertNotNull(quietHit)
        assertEquals(2, quietHit!!.rank)
        assertNotNull(quietHit.matchedKeyword)

        // Legacy jargon "uberbot" finds plain "Assistant"
        val assistantHits = SettingsCatalog.search("uberbot", entries)
        assertEquals(SettingsSectionId.AGENTS, assistantHits.first().entry.section)
        assertEquals("Assistant", assistantHits.first().entry.title)

        // "pebble" finds plain "Ring & recordings"
        val ringHits = SettingsCatalog.search("pebble", entries)
        assertEquals(SettingsSectionId.VOICE, ringHits.first().entry.section)
        assertEquals("Ring & recordings", ringHits.first().entry.title)

        // Advanced row is flagged inAdvanced
        val diagHits = SettingsCatalog.search("diagnostics", entries)
        assertTrue(diagHits.any { it.entry.inAdvanced })

        // Empty query returns empty
        assertTrue(SettingsCatalog.search("   ", entries).isEmpty())
    }

    @Test
    fun zeroBoatBrandingInSearchEntries() {
        val cap = SettingsCapabilities(
            accounts = true, mcpsettings = true, approvalcards = true, cats = true,
            hasDeletableBots = true, voice = true, ring = true, machines = true,
            devices = true, hasHome = true, browserstart = true, notifysettings = true,
            push = true, editors = true,
        )
        for (entry in SettingsCatalog.searchEntries(cap)) {
            assertFalse("Boat found in title: ${entry.title}", entry.title.contains("boat", ignoreCase = true))
            assertFalse("Boat found in subtitle: ${entry.subtitle}", entry.subtitle.contains("boat", ignoreCase = true))
        }
    }
}
