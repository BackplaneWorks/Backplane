package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Test
import org.json.JSONArray
import java.io.File

class StreamerTest {
    @Test fun truncatedSearchPhone() {
        assertEquals("Call •••…", StreamerMask().shown("Call +1 415 55…"))
        assertEquals("Call •••...", StreamerMask().shown("Call +1 415 55..."))
    }

    @Test fun offlineChoiceSurvivesStaleUpdates() {
        val on = StreamerChoice().choose(true)
        assertEquals(on, on.receive(false))
        val off = on.choose(false)
        assertEquals(off, off.acknowledged(true))
        assertEquals(StreamerChoice(true), off.acknowledged(false).receive(true))
    }

    @Test fun slotsAndInvitations() {
        val mask = StreamerMask(listOf("Studio" to "account 1"), mapOf("docs" to "Project 1", "test" to "Group 1"), setOf("Studio"))
        assertEquals("Project 1", mask.shown("Docs"))
        assertEquals("Group 1", mask.shown("test"))
        assertEquals("studio account 1", mask.shown("studio Studio"))
        assertEquals("https://•••.ts.net:8443/x", mask.shown("https://lab.tail7.ts.net:8443/x"))
        assertEquals("bp1:http://hub:1:•••", mask.shown("bp1:http://hub:1:peer:abc"))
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
