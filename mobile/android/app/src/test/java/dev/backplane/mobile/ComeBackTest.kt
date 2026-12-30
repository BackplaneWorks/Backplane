package dev.backplane.mobile

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test

class ComeBackTest {
    /** The hub answers `at` ms after the app came back (null: never), the dictation goes on until `until`: was it an answer in time, and after how long. */
    private fun back(at: Long?, until: Long): Pair<Boolean, Long> = runBlocking {
        var now = 0L
        val ok = ComeBack.answers({ now = if (at != null && at in now..now + it) at else now + it }, { at != null && now >= at }, { now < until })
        ok to now
    }
    @Test fun withoutADictationTheWaitIsWhatItWas() {
        assertEquals(true to 100L, back(100, 0)); assertEquals(true to 2400L, back(2400, 0))
        assertEquals(false to 2500L, back(2600, 0)); assertEquals(false to 2500L, back(null, 0))
    }
    @Test fun aHubThatIsSilentForAMomentKeepsTheDictation() {
        for (at in listOf(1200L, 2600L, 4000L, 4900L)) assertEquals(true to at, back(at, 60_000))
    }
    @Test fun aHubThatIsGoneIsNoticedWhileDictating() { val (ok, after) = back(null, 60_000); assertEquals(false, ok); assertEquals(true, after in 5000L..5200L) }
    @Test fun theShortWaitCountsAgainOnceTheLastWordsAreGone() { val (ok, after) = back(null, 3000); assertEquals(false, ok); assertEquals(true, after in 3000L..3200L) }
    @Test fun onlyTheChecksPageMayTakeThreeMinutes() {
        assertEquals(180_000L, ComeBack.callWaitMs("review.page", "checks"))
        for ((m, page) in listOf("review.page" to "bom", "review.page" to "release", "review.tick" to "", "thread.open" to "", "viewer.watch" to "checks")) assertEquals("$m $page", 25_000L, ComeBack.callWaitMs(m, page))
    }
}
