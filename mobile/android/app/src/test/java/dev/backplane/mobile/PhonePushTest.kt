package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class PhonePushTest {
    @Test fun clearedKeysRejectLateDeliveries() {
        val keys = PhonePush.cleared(JSONObject("""{"clear":["old","","other"]}"""))!!
        assertEquals(listOf("old", "other"), keys)
        assertEquals(null, PhonePush.remember(keys.toSet(), "old"))
        assertEquals(3, PhonePush.remember(keys.toSet(), "new")?.size)
    }
    @Test fun distributorEndpoint() {
        val url = "https://push.example.com/up/opaque?topic=id"
        assertEquals(url, UnifiedPushReceiver.endpoint(url))
        for (bad in listOf("https://user@host/path", "http://host/id", "https://host/", "https://host/id#frag"))
            assertEquals(null, UnifiedPushReceiver.endpoint(bad))
    }
    @Test fun botOnlyRoute() {
        val route = PhonePush.target(JSONObject().put("botId", "b"))
        assertEquals(false, route.isEmpty)
        assertEquals("b", route.botId)
    }

    @Test fun backgroundApprovalKeepsExactRoute() {
        val o = JSONObject("""{"threadId":"t1","approvalId":"a2","kind":"needs_you","botId":"b3","room":"r4","subKey":"s5"}""")
        assertEquals(PushTarget(thread="t1", ask="a2", room="r4", sub="s5", botId="b3"), PhonePush.target(o))
        assertEquals("approval", PhonePush.channel(o, true))
        assertEquals(NotifySound.SILENT_CHANNEL_ID, PhonePush.channel(o, false))
        assertEquals(NotifySound.CHANNEL_ID, PhonePush.channel(JSONObject().put("kind", "done"), true))
    }
}
