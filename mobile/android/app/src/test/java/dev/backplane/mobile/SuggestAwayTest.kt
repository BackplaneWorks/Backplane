package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class SuggestAwayTest {
    @Test fun aRowsPredictedPromptIsRead() {
        assertEquals("run the tests", parseThread(JSONObject("""{"id":"t1","suggest":"run the tests"}""")).suggest)
        assertEquals("", parseThread(JSONObject("""{"id":"t1"}""")).suggest)
    }
    @Test fun onePutAwayStaysAwayUntilTheHubSaysAnother() {
        var a = SuggestAway()
        assertEquals("run the tests", a.offer("t1", "run the tests", ""))
        assertEquals("", a.offer("t1", "run the tests", "x")) // a draft hides it
        a = a.put("t1", "run the tests").heard("t1", "run the tests", false)
        assertEquals("", a.offer("t1", "run the tests", ""))
        assertEquals("run the tests", a.offer("t2", "run the tests", ""))
        assertEquals("commit it", a.offer("t1", "commit it", ""))
        a = a.heard("t1", "", true) // the next turn began
        assertEquals("run the tests", a.offer("t1", "run the tests", ""))
    }
    @Test fun aMessageSentEndsItUntilItsTurnHasRun() {
        var a = SuggestAway().sent("t1").heard("t1", "about the turn before", false)
        assertEquals("", a.offer("t1", "about the turn before", ""))
        a = a.heard("t1", "", true).heard("t1", "commit it", false)
        assertEquals("commit it", a.offer("t1", "commit it", ""))
        assertEquals("", a.offer("t1", "commit it", "", running = true))
        // its turn ran while another thread was on show
        a = a.sent("t1", now = 100_000)
        assertEquals("", a.offer("t1", "commit it", "", now = 105_000)); assertEquals("commit it", a.offer("t1", "commit it", "", now = 111_000))
    }
}
