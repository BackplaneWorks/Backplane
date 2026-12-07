package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class DataNotifyTest {
    @Test
    fun categoryDefaultsAndAllOffMatchContract() {
        val empty = emptyMap<String, String>()
        for (cat in PushNotifyLogic.categories) {
            val expected = cat.key != "notify.turns"
            assertEquals("default mismatch for ${cat.key}", expected, PushNotifyLogic.isCategoryOn(empty, cat))
        }
        assertFalse(PushNotifyLogic.areAllOff(empty))
        val allOff = PushNotifyLogic.categories.associate { it.key to "off" }
        assertTrue(PushNotifyLogic.areAllOff(allOff))
    }

    @Test
    fun closedRawCodesMapToDistinctMessages() {
        val codes = listOf(
            "BadDeviceToken", "Unregistered", "DeviceTokenNotForTopic",
            "InvalidProviderToken", "ExpiredProviderToken", "TopicDisallowed",
            "BadTopic", "ApnsUnconfigured", "TooManyRequests", "BadCollapseId",
            "EnterpriseAuthExpired", "EnterpriseRateLimited", "EnterpriseDeliveryFailed",
            "NetworkError",
        )
        val unknown = PushNotifyLogic.errorMessageForRawCode("UnknownCode")
        for (c in codes) {
            val msg = PushNotifyLogic.errorMessageForRawCode(c)
            assertNotEquals("missing mapping for $c", unknown, msg)
            assertTrue("empty message for $c", msg.length > 10)
        }
    }

    @Test
    fun parseStatusAndTestPayloads() {
        val statusJson = JSONObject()
            .put("transport", "enterprise")
            .put("timeout_s", 120)
            .put("all_off", false)
            .put("deferred_count", 2)
            .put("next_deferred_in_s", 40)
            .put("any_active", true)
            .put("active_sessions", JSONArray().put(JSONObject().put("kind", "web").put("focused", true).put("active", true).put("idle_s", 5)))
            .put("settings", JSONObject().put("notify.needs", "on").put("notify.turns", "off"))
            .put(
                "devices",
                JSONArray().put(
                    JSONObject()
                        .put("handle", "a1b2c3d4e5f6")
                        .put("name", "Alex's Very Long iPhone 16 Pro Max Development Test Device Name")
                        .put("platform", "ios")
                        .put("env", "sandbox")
                        .put("mute", false)
                        .put("registered_at", 1000L)
                        .put("last_status", "error")
                        .put("last_raw_code", "BadDeviceToken")
                        .put("last_at", 1050L),
                ),
            )
        val snap = PushNotifyLogic.parseStatus(statusJson)
        assertEquals("enterprise", snap.transport)
        assertEquals(120, snap.timeoutS)
        assertEquals(2, snap.deferredCount)
        assertEquals(40, snap.nextDeferredInS)
        assertEquals(1, snap.devices.size)
        assertEquals("sandbox", snap.devices[0].env)
        assertEquals("0", PushNotifyLogic.normalizeTimeout(0))
        assertEquals("60", PushNotifyLogic.normalizeTimeout(60))
        assertNotNull(PushNotifyLogic.reasonMessage("suppressed_active_session"))
        assertNotNull(PushNotifyLogic.reasonMessage("suppressed_viewing_thread"))
        assertNotNull(PushNotifyLogic.reasonMessage("suppressed_category_off"))
        assertNotNull(PushNotifyLogic.reasonMessage("deferred_active_session"))
        assertEquals("Alex's Phone", PushNotifyLogic.displayDeviceName("Alex's Phone"))
        assertTrue(PushNotifyLogic.displayDeviceName("").isNotEmpty())

        val testOut = PushNotifyLogic.parseTest(
            JSONObject()
                .put("status", "suppressed")
                .put("suppressed", true)
                .put("reason_code", "suppressed_active_session")
                .put("sent", 0)
                .put("failed", 0),
        )
        assertTrue(testOut.suppressed)
        assertEquals("suppressed", testOut.status)
        assertEquals("suppressed_active_session", testOut.reasonCode)
    }
}
