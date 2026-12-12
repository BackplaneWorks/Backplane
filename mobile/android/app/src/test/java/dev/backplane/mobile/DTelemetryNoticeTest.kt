package dev.backplane.mobile

import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

// The one-time telemetry notice (feature "telemetryNotice", docs/PHONE-DATA.md): the app shows the hub's words and buttons as they are.
class DTelemetryNoticeTest {
    @Test fun a_notice_carries_its_token_words_and_labels() {
        val n = DTelemetryNotice.of(JSONObject("""{"token":"t1","text":"Backplane sends anonymous usage counts.","off":"Turn off","settings":"Settings"}"""))!!
        assertEquals(DTelemetryNotice("t1", "Backplane sends anonymous usage counts.", "Turn off", "Settings"), n)
    }
    @Test fun null_or_empty_is_no_notice() {
        assertNull(DTelemetryNotice.of(null))
        assertNull("telemetry.notice's null", JSONObject("""{"notice":null}""").optJSONObject("notice").let(DTelemetryNotice::of))
        assertNull("a frame's null", JSONObject("""{"t":"telemetry.notice","notice":null}""").optJSONObject("notice").let(DTelemetryNotice::of))
        assertNull("no token", DTelemetryNotice.of(JSONObject("""{"token":"","text":"x","off":"Turn off","settings":"Settings"}""")))
        assertNull("no text", DTelemetryNotice.of(JSONObject("""{"token":"t","text":"","off":"Turn off","settings":"Settings"}""")))
    }
    @Test fun the_act_carries_token_and_action() {
        for (a in listOf("shown", "close", "off")) {
            val p = DTelemetryNotice.act("t1", a)
            assertEquals("t1", p.getString("token")); assertEquals(a, p.getString("action")); assertEquals(2, p.length())
        }
    }

    @Test fun retries_a_timeout_but_stops_at_any_successful_reply() = runBlocking {
        for (offered in listOf(true, false)) {
            var attempts = 0
            val waits = mutableListOf<Long>()
            val accepted = mutableListOf<DTelemetryNotice?>()
            DTelemetryNotice.refresh(
                current = { true },
                request = {
                    if (++attempts == 1) throw Exception("timeout")
                    if (offered) JSONObject("""{"notice":{"token":"t","text":"words"}}""")
                    else JSONObject("""{"notice":null}""")
                },
                accept = { accepted.add(it) },
                pause = { waits.add(it) },
            )
            assertEquals(2, attempts)
            assertEquals(listOf(1_000L), waits)
            assertEquals(1, accepted.size)
            assertEquals(if (offered) "t" else null, accepted.single()?.token)
        }
    }

    @Test fun bounded_reads_stop_when_superseded_during_wait_or_reply() = runBlocking {
        for ((stop, expected) in listOf("wait" to 1, "reply" to 2, "never" to 3)) {
            var current = true
            var attempts = 0
            DTelemetryNotice.refresh(
                current = { current },
                request = {
                    if (++attempts != 2 || stop != "reply") throw Exception("timeout")
                    current = false
                    JSONObject("""{"notice":{"token":"old","text":"words"}}""")
                },
                accept = { error("stale result") },
                pause = { if (stop == "wait") current = false },
            )
            assertEquals(expected, attempts)
        }
    }
}
