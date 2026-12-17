package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

// A mailroom push card's buttons (docs/PHONE-DATA.md, Entry `push`): which the system's browser opens and which the hub resolves, and the
// buttons a card shows from what the hub sent.
class DPushLinkTest {
    @Test fun a_web_address_opens_outside_and_the_hubs_own_addresses_go_to_the_hub() {
        assertTrue("a pull request", pushLinkIsWeb("https://github.com/BackplaneWorks/Backplane/pull/2019"))
        assertTrue("http, spaces around it or not", pushLinkIsWeb(" http://example.com/a "))
        assertTrue("an email address", pushLinkIsWeb("mailto:person@example.com"))
        assertFalse("a thread", pushLinkIsWeb("backplane://thread/t9"))
        assertFalse("a room", pushLinkIsWeb("backplane://room/r1"))
        assertFalse("a file", pushLinkIsWeb("file:///home/user/p/a.md"))
        assertFalse("a path", pushLinkIsWeb("/home/user/p/a.md"))
    }

    @Test fun a_cards_buttons_are_the_hubs_links_or_an_older_hubs_one_ref() {
        val p = parsePush(JSONObject("""{"urgent":false,"acked":false,"summary":"s","items":[
            {"kind":"landed","project":{"id":"p","title":"Board","icon":"cpu","css":"#5b9cf5"},"badge":"LANDED","tone":"ok","title":"Fixed on main","titleMd":"Fixed on `main`","refLabel":"PR #2019","refUrl":"https://github.com/o/r/pull/2019",
             "links":[{"label":"PR #2019","url":"https://github.com/o/r/pull/2019"},{"label":"Open thread","url":"backplane://thread/t9"},{"label":"","url":"x"}]},
            {"kind":"completed","badge":"DONE","tone":"accent","title":"Older hub","refLabel":"Open thread","refUrl":"backplane://thread/t1"},
            {"kind":"notice","badge":"UPDATE","tone":"dim","title":"No link"}]}"""))
        assertEquals(listOf(DPushLink("PR #2019", "https://github.com/o/r/pull/2019"), DPushLink("Open thread", "backplane://thread/t9")), p.items[0].shownLinks)
        assertEquals("Board", p.items[0].project?.title)
        assertEquals("cpu", p.items[0].project?.icon)
        assertEquals(null, p.items[1].project)
        assertEquals("Fixed on `main`", p.items[0].titleText)
        assertEquals(listOf(DPushLink("Open thread", "backplane://thread/t1")), p.items[1].shownLinks)
        assertEquals("a hub that sends no Markdown: the plain words", "Older hub", p.items[1].titleText)
        assertTrue(p.items[2].shownLinks.isEmpty())
        // kept across a restart (the disk cache)
        assertEquals(p, parsePush(pushJson(p)))
    }
}
