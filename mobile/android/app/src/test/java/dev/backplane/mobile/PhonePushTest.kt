package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class PhonePushTest {
    @Test fun reconnectSkipsInvalidRowsAndKeepsTheOriginalApprovalRoute() {
        val result = JSONObject("""{"pending":[null,{},{"key":"old"},{"key":"new","thread":"t","ask":"q","subKey":"s"}]}""")
        var seen = setOf("old")
        val shown = mutableListOf<PushTarget>()
        repeat(2) {
            PhonePush.replay(result) { row ->
                seen = PhonePush.remember(seen, row.getString("key")) ?: return@replay
                shown += PhonePush.target(row)
            }
        }
        assertEquals(listOf(PushTarget(thread = "t", ask = "q", sub = "s")), shown)
    }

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

    @Test fun backgroundApprovalKeepsExactRoute() {
        val o = JSONObject("""{"threadId":"t1","approvalId":"a2","kind":"needs_you","botId":"b3","room":"r4","subKey":"s5"}""")
        assertEquals(PushTarget(thread="t1", ask="a2", room="r4", sub="s5", botId="b3"), PhonePush.target(o))
        assertEquals("approval", PhonePush.channel(o, true))
        assertEquals(NotifySound.SILENT_CHANNEL_ID, PhonePush.channel(o, false))
        assertEquals(NotifySound.CHANNEL_ID, PhonePush.channel(JSONObject().put("kind", "done"), true))
    }
    @Test fun aQuestionNeverPopsUpOverTheOpenApp() {
        val ask = JSONObject("""{"thread":"t1","ask":"a2"}""")
        assertEquals(NotifySound.SILENT_CHANNEL_ID, PhonePush.channel(ask, true, front = true))
        assertEquals("approval", PhonePush.channel(ask, true, front = false))
        assertEquals(NotifySound.CHANNEL_ID, PhonePush.channel(JSONObject().put("kind", "done"), true, front = true))
    }
    @Test fun aDismissedQuestionSaysSoAndOnlyAQuestionCanBeDismissed() {
        val q = parseAsk(JSONObject("""{"id":"q","state":"open","kind":"input","question":"Which?","options":[{"id":"1","label":"USB-C"}]}"""))
        assertEquals(listOf(true, false, false, false), listOf(q, q.copy(state = "answered"), q.copy(kind = "approval"), q.copy(authServer = "s")).map { it.dismissable })
        assertEquals(Msg.ask_dismissed, answeredLine(q, ""))
        assertEquals(Msg.android_ask_answered("USB-C"), answeredLine(q, "1"))
    }
}
