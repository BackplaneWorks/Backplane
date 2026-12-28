package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class LiveParasTest {
    private fun all(vararg rows: Pair<String, String>) = JSONArray().also { a -> rows.forEach { (id, t) -> a.put(JSONObject().put("id", id).put("text", t)) } }
    private fun paras(sub: Int = 7, thread: String = "t1", f: JSONObject.() -> Unit) = JSONObject().put("t", "d").put("k", "paras").put("sub", sub).put("thread", thread).apply(f)
    private fun entry(vararg still: String, sub: Int = 7) = JSONObject().put("k", "entry").put("sub", sub).put("thread", "t1").put("entry", JSONObject().put("id", "m9")).put("paras", JSONArray(still.toList()))
    private fun LiveParas.texts() = rows.map { it.id + ":" + it.pieces.joinToString("|") }
    private fun open(vararg rows: Pair<String, String>) = LiveParas().also { it.answer(it.ask("t1"), 7, all(*rows)) }

    @Test fun aReplyGrowsPieceByPieceAndGoesWithItsMessage() {
        val p = open()
        p.push(paras { put("id", "a").put("text", "One.").put("ids", JSONArray(listOf("a"))) })
        val first = p.rows[0].pieces[0]
        p.push(paras { put("id", "a").put("append", "Two.") })
        assertEquals(listOf("a:One.|Two."), p.texts())
        assertSame("what stands is not drawn again", first, p.rows[0].pieces[0])
        p.push(entry())
        assertTrue(p.rows.isEmpty())
    }

    @Test fun rowsAndTextOfOnePushAreOneChange() {
        val p = open("a" to "One.")
        p.push(paras { put("id", "b").put("text", "Next.").put("ids", JSONArray(listOf("b"))) })
        assertEquals(listOf("b:Next."), p.texts())
        p.push(paras { put("ids", JSONArray()) })
        assertTrue(p.rows.isEmpty())
    }

    @Test fun aMessageKeepsTheRowsItNamesAndOneWithoutTheWordKeepsAll() {
        val p = open("a" to "One.", "b" to "Two.")
        p.push(JSONObject().put("k", "entry").put("sub", 7).put("thread", "t1").put("id", "a"))
        assertEquals(2, p.rows.size)
        p.push(entry("b"))
        assertEquals(listOf("b:Two."), p.texts())
    }

    @Test fun anAppendWhoseStartNeverCameShowsNothing() {
        val p = open()
        p.push(paras { put("id", "a").put("append", "the second half") })
        assertTrue(p.rows.isEmpty())
    }

    @Test fun aPushHandledBeforeItsAnswerIsNotLostAndOneOfTheOldSubscriptionIsNotAddedTwice() {
        val p = open("a" to "One.")
        val ask = p.ask("t1") // open again: the old subscription still sends
        p.push(paras { put("id", "a").put("append", "Two.") })
        assertEquals(listOf("a:One.|Two."), p.texts())
        p.push(paras(sub = 8) { put("id", "a").put("append", "Three.") })
        p.answer(ask, 8, all("a" to "One.Two."))
        assertEquals(listOf("a:One.Two.|Three."), p.texts())
        p.push(paras(sub = 7) { put("id", "a").put("append", "Three.") })
        assertEquals(listOf("a:One.Two.|Three."), p.texts())
    }

    @Test fun onlyTheNewestAskCounts() {
        val p = LiveParas(); val old = p.ask("t1"); val new = p.ask("t1")
        p.answer(old, 7, all("a" to "One."))
        assertTrue(p.rows.isEmpty())
        p.answer(new, 8, all("a" to "One.Two."))
        assertEquals(listOf("a:One.Two."), p.texts())
    }

    @Test fun leavingTheThreadOrLosingTheSocketDropsEverything() {
        val p = open("a" to "One.")
        p.leave("t2"); assertEquals(1, p.rows.size)
        val late = p.ask("t1"); p.leave("t1"); assertTrue(p.rows.isEmpty())
        p.answer(late, 9, all("a" to "One.")); p.push(paras { put("id", "a").put("text", "One.") })
        assertTrue(p.rows.isEmpty())
        val q = open("a" to "One."); q.clear(); q.push(paras { put("id", "a").put("text", "One.") }); assertTrue(q.rows.isEmpty())
        val r = open("a" to "One."); r.ask("t2"); assertTrue("another thread", r.rows.isEmpty())
    }

    @Test fun aHubThatSendsNoneShowsNone() {
        val p = LiveParas(); p.answer(p.ask("t1"), 7, null); p.push(entry()); assertTrue(p.rows.isEmpty())
    }
}
