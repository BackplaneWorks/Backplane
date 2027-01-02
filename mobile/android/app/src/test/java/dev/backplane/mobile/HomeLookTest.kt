package dev.backplane.mobile

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class HomeLookTest {
    private fun contrast(a: Color, b: Color): Float { val x = a.luminance(); val y = b.luminance(); return (maxOf(x, y) + .05f) / (minOf(x, y) + .05f) }

    /** Words on the ground, a card and a well, and the word on the filled button, can be read in both looks. */
    @Test fun wordsCanBeRead() {
        for ((name, t) in listOf("light" to bpLight, "dark" to bpDark)) {
            for ((on, surface) in listOf("bg" to t.bg, "panel" to t.panel, "raise" to t.raise)) {
                assertTrue("$name text on $on", contrast(t.text, surface) >= 7f)
                assertTrue("$name dim on $on ${contrast(t.dim, surface)}", contrast(t.dim, surface) >= 4.5f)
            }
            for ((word, c) in listOf("accent" to t.accent, "bad" to t.bad)) for (surface in listOf(t.bg, t.panel))
                assertTrue("$name $word ${contrast(c, surface)}", contrast(c, surface) >= 4.2f)
            assertTrue("$name on accent", contrast(t.onAccent, t.accent) >= 4.5f)
        }
    }

    /** One press allows only what the hub lets one press allow, and says the command it stands for. */
    @Test fun oneTapOnlyWhereTheHubSaysSo() {
        val a = HomeAsk.of(JSONObject("""{"asks":[
            {"id":"a","thread":"t1","kind":"approval","text":"Export","quick":"kicad-cli export","risk":"low"},
            {"id":"b","thread":"t2","kind":"approval","text":"Delete","quick":"rm -r out","risk":"high"},
            {"id":"c","thread":"t3","kind":"approval","text":"Edit","quick":null,"risk":"low"},
            {"id":"d","thread":"t4","kind":"question","text":"Which?","quick":"x","risk":"low"},
            {"id":"e","thread":"t5","kind":"approval","text":"Old hub","quick":"ls"},
            {"id":"f","thread":"t1","kind":"approval","text":"Later","quick":"ls","risk":"low"}]}"""))
        assertTrue(a.getValue("t1").oneTap); assertEquals("kicad-cli export", a.getValue("t1").words)
        for (t in listOf("t2", "t3", "t4", "t5")) assertFalse(t, a.getValue(t).oneTap)
        assertEquals("Edit", a.getValue("t3").words)
        assertEquals("the older request of a thread first", "a", a.getValue("t1").id)
        assertTrue(HomeAsk.of(JSONObject("{}")).isEmpty())
    }

    /** A page's place is found by its key: the title's "running" goes there. */
    @Test fun aFeedKnowsItsPlaces() {
        val f = KitFeed(); f.item("title") {}; f.group { row("a") {}; row("b") {} }; f.item("sec:running") {}
        assertEquals(listOf(0, 2, 3, -1), listOf("title", "b", "sec:running", "no").map { f.indexOf(it) })
    }
}
