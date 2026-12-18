package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class PhonePushTest {
    @Test fun backgroundApprovalKeepsExactRoute() {
        val o = JSONObject("""{"threadId":"t1","approvalId":"a2","kind":"needs_you","botId":"b3","room":"r4","subKey":"s5"}""")
        assertEquals(PushTarget(thread="t1", ask="a2", room="r4", sub="s5"), PhonePush.target(o))
        assertEquals("approval", PhonePush.channel(o, true))
        assertEquals(NotifySound.SILENT_CHANNEL_ID, PhonePush.channel(o, false))
        assertEquals(NotifySound.CHANNEL_ID, PhonePush.channel(JSONObject().put("kind", "done"), true))
    }
}
