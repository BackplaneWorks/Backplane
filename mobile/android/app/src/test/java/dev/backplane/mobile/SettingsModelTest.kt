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
}
