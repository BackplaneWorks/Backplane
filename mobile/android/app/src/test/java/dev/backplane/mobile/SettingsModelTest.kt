package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SettingsModelTest {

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
    fun bloodActionResolvesInstallEngineAndMissingOffer() {
        assertNull(bloodAction(null))
        val ask = BloodOffer(
            label = "Backplane-eCAD (Experimental)",
            note = "An experimental version...",
            active = false,
            running = false,
            buttons = listOf(BloodButton("Install", "kicad-blood-ask", "")),
            confirmNote = "Downloads experimental Backplane-eCAD 10.99.0-bp.18.0...",
            confirmVersion = "10.99.0-bp.18.0",
            confirmLabel = "Install",
        )
        assertEquals(
            BloodAction.Install("Install", "10.99.0-bp.18.0", "Downloads experimental Backplane-eCAD 10.99.0-bp.18.0...", "Install"),
            bloodAction(ask),
        )
        assertNull(bloodAction(ask.copy(confirmVersion = "")))
        val back = BloodOffer(
            label = "Backplane-eCAD (Experimental)",
            note = "Using experimental Backplane-eCAD 10.99.0-bp.18.0.",
            active = true,
            running = false,
            buttons = listOf(BloodButton("Go back to 10.99.0-bp.17.3", "setting", "kicad.engine=legacy")),
        )
        assertEquals(BloodAction.Engine("Go back to 10.99.0-bp.17.3", "legacy"), bloodAction(back))
        val use = back.copy(active = false, buttons = listOf(BloodButton("Use Backplane-eCAD", "setting", "kicad.engine=auto")))
        assertEquals(BloodAction.Engine("Use Backplane-eCAD", "auto"), bloodAction(use))
        assertNull(bloodAction(back.copy(running = true, buttons = emptyList())))
    }

    @Test
    fun labsSearchFindsKicadBlood() {
        val entries = SettingsCatalog.searchEntries(SettingsCapabilities(editors = true))
        val hits = SettingsCatalog.search("Backplane-eCAD", entries)
        assertEquals("kicad-blood", hits.firstOrNull()?.entry?.rowId)
        assertEquals(SettingsSectionId.LABS, hits.firstOrNull()?.entry?.section)
    }

    @Test
    fun reconcileBloodOfferHandlesOlderHubSwitchAndInstallGaps() {
        val prevBlood = BloodOffer(
            label = "Backplane-eCAD (Experimental)",
            note = "Using experimental Backplane-eCAD 10.99.0-bp.18.0.",
            active = true,
            running = false,
            buttons = listOf(BloodButton("Go back to 10.99.0-bp.17.3", "setting", "kicad.engine=legacy")),
        )
        val legacyReady = prevBlood.copy(
            active = false,
            buttons = listOf(BloodButton("Use Backplane-eCAD", "setting", "kicad.engine=auto")),
        )
        val running = prevBlood.copy(active = false, running = true, buttons = emptyList())

        // 1. Nil from an older hub: shows nothing and never polls.
        assertEquals(
            BloodRowState(shown = null, keepPolling = false, settled = true, nextDelayMs = 0L),
            reconcileBloodOffer(previous = null, incoming = null, pending = BloodPending.NONE, elapsedMs = 0L),
        )

        // 2. Nil row after a switch ("Go back"): keeps previous at 400ms then 1500ms, drops at 60s, settles on Use Backplane-eCAD.
        assertEquals(
            BloodRowState(shown = prevBlood, keepPolling = true, settled = false, nextDelayMs = BLOOD_POLL_FAST_MS),
            reconcileBloodOffer(prevBlood, incoming = null, pending = BloodPending.SWITCH_TO_LEGACY, elapsedMs = 1_000L),
        )
        assertEquals(
            BloodRowState(shown = prevBlood, keepPolling = true, settled = false, nextDelayMs = BLOOD_POLL_SLOW_MS),
            reconcileBloodOffer(prevBlood, incoming = null, pending = BloodPending.SWITCH_TO_LEGACY, elapsedMs = 6_000L),
        )
        assertEquals(
            BloodRowState(shown = null, keepPolling = false, settled = true, nextDelayMs = 0L),
            reconcileBloodOffer(prevBlood, incoming = null, pending = BloodPending.SWITCH_TO_LEGACY, elapsedMs = BLOOD_WAIT_TIMEOUT_MS),
        )
        assertEquals(
            BloodRowState(shown = legacyReady, keepPolling = false, settled = true, nextDelayMs = 0L),
            reconcileBloodOffer(prevBlood, incoming = legacyReady, pending = BloodPending.SWITCH_TO_LEGACY, elapsedMs = 1_200L),
        )

        // 3. Nil row after an install: polls at 1500ms while running, keeps last row during post-install nil gap, drops at 60s, settles on active Blood.
        assertEquals(
            BloodRowState(shown = running, keepPolling = true, settled = false, nextDelayMs = BLOOD_POLL_SLOW_MS),
            reconcileBloodOffer(prevBlood, incoming = running, pending = BloodPending.INSTALL, elapsedMs = 90_000L),
        )
        assertEquals(
            BloodRowState(shown = running, keepPolling = true, settled = false, nextDelayMs = BLOOD_POLL_FAST_MS),
            reconcileBloodOffer(running, incoming = null, pending = BloodPending.INSTALL, elapsedMs = 800L),
        )
        assertEquals(
            BloodRowState(shown = null, keepPolling = false, settled = true, nextDelayMs = 0L),
            reconcileBloodOffer(running, incoming = null, pending = BloodPending.INSTALL, elapsedMs = BLOOD_WAIT_TIMEOUT_MS),
        )
        assertEquals(
            BloodRowState(shown = prevBlood, keepPolling = false, settled = true, nextDelayMs = 0L),
            reconcileBloodOffer(running, incoming = prevBlood, pending = BloodPending.INSTALL, elapsedMs = 1_600L),
        )

        // 4. Failed install settles immediately so "Try again" is enabled (both after a running row and on fast failure with changed note).
        val preInstall = prevBlood.copy(
            active = false,
            note = "An experimental version of KiCad.",
            buttons = listOf(BloodButton("Install", "kicad-blood-ask", "")),
        )
        val failedInstall = preInstall.copy(
            note = "Download failed: connection reset",
            buttons = listOf(BloodButton("Try again", "kicad-blood-ask", "")),
        )
        assertEquals(
            BloodRowState(shown = failedInstall, keepPolling = false, settled = true, nextDelayMs = 0L),
            reconcileBloodOffer(running, incoming = failedInstall, pending = BloodPending.INSTALL, elapsedMs = 400L),
        )
        assertEquals(
            BloodRowState(shown = failedInstall, keepPolling = false, settled = true, nextDelayMs = 0L),
            reconcileBloodOffer(preInstall, incoming = failedInstall, pending = BloodPending.INSTALL, elapsedMs = 400L),
        )
        assertEquals(
            BloodRowState(shown = preInstall, keepPolling = true, settled = false, nextDelayMs = BLOOD_POLL_FAST_MS),
            reconcileBloodOffer(preInstall, incoming = preInstall, pending = BloodPending.INSTALL, elapsedMs = 400L),
        )

        // 5. Labs opened mid-switch (pending == NONE): inactive row without buttons ("Switching to...") keeps polling up to 60s.
        val switching = prevBlood.copy(
            active = false,
            running = false,
            note = "Switching to Backplane KiCad 10.99.0-bp.17.3…",
            buttons = emptyList(),
        )
        assertEquals(true, bloodNeedsPoll(switching))
        assertEquals(false, bloodNeedsPoll(prevBlood.copy(active = true, buttons = emptyList())))
        assertEquals(false, bloodNeedsPoll(legacyReady))
        assertEquals(
            BloodRowState(shown = switching, keepPolling = true, settled = false, nextDelayMs = BLOOD_POLL_FAST_MS),
            reconcileBloodOffer(previous = null, incoming = switching, pending = BloodPending.NONE, elapsedMs = 0L),
        )
        assertEquals(
            BloodRowState(shown = switching, keepPolling = true, settled = false, nextDelayMs = BLOOD_POLL_SLOW_MS),
            reconcileBloodOffer(previous = switching, incoming = switching, pending = BloodPending.NONE, elapsedMs = 6_000L),
        )
        assertEquals(
            BloodRowState(shown = switching, keepPolling = false, settled = true, nextDelayMs = 0L),
            reconcileBloodOffer(previous = switching, incoming = switching, pending = BloodPending.NONE, elapsedMs = BLOOD_WAIT_TIMEOUT_MS),
        )
        assertEquals(
            BloodRowState(shown = legacyReady, keepPolling = false, settled = true, nextDelayMs = 0L),
            reconcileBloodOffer(previous = switching, incoming = legacyReady, pending = BloodPending.NONE, elapsedMs = 800L),
        )
        val activeNoButtons = prevBlood.copy(active = true, buttons = emptyList())
        assertEquals(
            BloodRowState(shown = activeNoButtons, keepPolling = false, settled = true, nextDelayMs = 0L),
            reconcileBloodOffer(previous = null, incoming = activeNoButtons, pending = BloodPending.NONE, elapsedMs = 0L),
        )
    }

    /** Notifications: the hub's rows without a control of the phone's own, and none that has one (no doubles). */
    @Test fun theHubsOtherNotificationRowsAreDrawn() {
        for ((a, v) in listOf("notify-quiet" to "on", "notify-quiet" to "save", "setting" to "notify.sound=on", "setting" to "notify.quiet.urgent=off")) assertEquals("$a $v", true, PushNotifyLogic.other(a, v))
        for ((a, v) in listOf("setting" to "notify.needs=on", "setting" to "notify.reminders=off", "notify-mute" to "ab=on", "notify-sound-test" to "", "setting" to "notify.desk.timeout.s=120")) assertEquals("$a $v", false, PushNotifyLogic.other(a, v))
    }
}
