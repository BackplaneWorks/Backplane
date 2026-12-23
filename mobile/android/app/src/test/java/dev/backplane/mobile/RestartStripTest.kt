package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

// The hub's restart in the connection strip (feature "restarting", docs/PHONE-DATA.md, Restarts).
class RestartStripTest {
    private val going = RestartNote("Restarting Backplane… (new build 2c25023cc9)", 1_000)
    private val back = RestartNote("Backplane is back after it stopped unexpectedly", 1_000)

    @Test fun the_restart_shows_in_place_of_the_reconnecting_look_while_the_hub_is_away() {
        assertEquals(going.text, RestartStrip.text(going, null, online = false, now = 1_000))
        assertEquals(going.text, RestartStrip.text(going, null, online = false, now = 1_000 + RestartStrip.AWAY_MS - 1))
    }
    @Test fun after_five_minutes_without_a_hub_the_usual_look_comes_back() {
        assertNull(RestartStrip.text(going, null, online = false, now = 1_000 + RestartStrip.AWAY_MS))
        assertNull(RestartStrip.next(going, null, online = false, now = 1_000 + RestartStrip.AWAY_MS))
        assertEquals(1_000 + RestartStrip.AWAY_MS, RestartStrip.next(going, null, online = false, now = 2_000))
    }
}
