package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class LaunchedThreadTest {
    @Test fun parse_and_dedupe_launched_threads_preserves_order_and_fallbacks() {
        val raw = JSONObject(
            """
            {
              "id": "say1",
              "kind": "assistant",
              "text": "On it",
              "at": 1700000000000,
              "launched": [
                {"threadId": "t1", "title": "Fix rail", "projectName": "Board", "label": "%Board · Fix rail", "url": "backplane://thread/t1"},
                {"threadId": "t1", "title": "Dup", "label": "%Board · Dup", "url": "backplane://thread/t1"},
                {"threadId": "L1~t2", "title": "Remote build", "projectName": "Core", "machine": "bench"},
                {"threadId": ""}
              ]
            }
            """.trimIndent(),
        )
        val entry = parseEntry(raw)
        assertEquals(2, entry.launched.size)
        assertEquals("t1", entry.launched[0].threadId)
        assertEquals("%Board · Fix rail", entry.launched[0].displayLabel())
        assertEquals("backplane://thread/t1", entry.launched[0].openUrl())
        assertEquals("L1~t2", entry.launched[1].threadId)
        assertEquals("%Core · Remote build · ~bench", entry.launched[1].displayLabel())
        assertEquals("backplane://thread/L1~t2", entry.launched[1].openUrl())
    }

    @Test fun a_bots_message_says_what_it_answers() {
        val e = parseEntry(JSONObject("""{"id":"a1","kind":"assistant","text":"Ready","at":1,"replyTo":{"id":"m1","quote":"find me a stay"},"replyAlso":[{"id":"m2","quote":"and a flight"},{"id":""}]}"""))
        assertEquals(listOf(DReplyTo("m1", "find me a stay"), DReplyTo("m2", "and a flight")), e.answers)
        assertEquals(emptyList<DReplyTo>(), parseEntry(JSONObject("""{"id":"a2","kind":"assistant","text":"Hi","at":1}""")).answers)
    }

    @Test fun fallback_labels_handle_missing_project_or_title() {
        assertEquals("Only title", DLaunchedThread(threadId = "t9", title = "Only title").displayLabel())
        assertEquals("%Core · t9", DLaunchedThread(threadId = "t9", projectName = "Core").displayLabel())
        assertEquals("t9", DLaunchedThread(threadId = "t9").displayLabel())
        assertEquals(emptyList<DLaunchedThread>(), parseLaunchedThreads(JSONArray()))
    }
}
