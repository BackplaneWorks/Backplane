package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Test
import org.json.JSONArray
import java.io.File

class StreamerTest {
    @Test fun offlineChoiceSurvivesStaleUpdates() {
        val on = StreamerChoice().choose(true)
        assertEquals(on, on.receive(false))
        val off = on.choose(false)
        assertEquals(off, off.acknowledged(true))
        assertEquals(StreamerChoice(true), off.acknowledged(false).receive(true))
    }

    @Test fun desktopCorpusAndNames() {
        val mask = StreamerMask(listOf("private-box" to "machine", "prototype" to "Project 1"))
        assertEquals("machine Project 1", mask.shown("private-box Prototype"))
        val cases = JSONArray(File("../../../test/streamer-parity.json").readText())
        for (index in 0 until cases.length()) {
            val pair = cases.getJSONArray(index)
            assertEquals(pair.getString(0), pair.getString(1), mask.shown(pair.getString(0)))
        }
    }
}
