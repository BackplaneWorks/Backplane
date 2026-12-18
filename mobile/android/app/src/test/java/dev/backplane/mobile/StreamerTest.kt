package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Test
import org.json.JSONArray
import java.io.File

class StreamerTest {
    @Test fun keyboardHistoryNeverReceivesOriginalWhileStreaming() {
        val mask = StreamerMask(listOf("Aurora" to "Project 1"))
        val message = "Check Aurora on lab.tail7.ts.net with alex@example.org"
        assertEquals("Check Project 1 on •••.ts.net with •••@•••", clipboardText(message, true, mask::shown))
        assertEquals(message, clipboardText(message, false, mask::shown))
    }

    @Test fun selectionReadsModeAtCopyTime() {
        val writes = mutableListOf<String>()
        val type = androidx.compose.ui.platform.ClipboardManager::class.java
        val delegate = java.lang.reflect.Proxy.newProxyInstance(type.classLoader, arrayOf(type)) { _, method, args ->
            check(method.name == "setText")
            writes += "normal:" + args[0]
            null
        } as androidx.compose.ui.platform.ClipboardManager
        var active = false
        val clipboard = StreamerClipboard(delegate, { active }) { writes += "private:$it" }
        val text = androidx.compose.ui.text.AnnotatedString("person@example.com")
        clipboard.setText(text)
        active = true
        clipboard.setText(text)
        assertEquals(listOf("normal:person@example.com", "private:person@example.com"), writes)
    }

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
