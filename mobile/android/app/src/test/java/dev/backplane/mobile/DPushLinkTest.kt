package dev.backplane.mobile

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
}
