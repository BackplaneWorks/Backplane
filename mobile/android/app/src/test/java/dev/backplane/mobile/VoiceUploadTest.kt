package dev.backplane.mobile

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** The real loop against a stand-in hub, ten times as fast as life (the line's delays, the sound and the hub's limits alike). The sound is numbers, never speech. */
class VoiceUploadTest {
    private val fast = 10.0
    private fun life(s: Double) = (s * 1000 / fast).toLong()
    private fun rest(s: Double) { val ms = life(s); if (ms > 0) Thread.sleep(ms) }
    private fun sound(s: Double) = ByteArray((s * 32_000).toInt()) { i -> val n = (i / 4) * -1640531535; (n ushr (8 * (i % 4))).toByte() }

    private enum class Trouble { NONE, /** from 5 s to 7 s every request breaks, the first half way */ CUT, /** the sound arrives and the answer does not: the 3rd request, and the last */ NO_ANSWER, /** the session is over after 3 s */ OVER }
    private inner class Hub(val rtt: Double = 0.0, val rate: Double = 1e9, val old: Boolean = false, val trouble: Trouble = Trouble.NONE) {
        val t0 = System.nanoTime(); val got = java.io.ByteArrayOutputStream(); var stopped = 0L; var ended = false; var broke = false; var requests = 0
        fun at() = (System.nanoTime() - t0) / 1e9 * fast
        /** One request: `old` as every hub before `at` was, else as voice/session.rs answers now. */
        fun answer(query: String, body: ByteArray, opened: () -> Unit): VoiceUpload.Answer {
            val i = requests++; assertTrue("requests without end", i < 1000)
            val cut = trouble == Trouble.CUT && at() > 5 && at() < 7
            if (cut && broke) return VoiceUpload.Answer.Broke(false)
            rest(2 * rtt); opened(); val end = query.contains("&end=1")
            // a stop closes the sound 3 s later; a request that began before is still taken
            val closed = ended || stopped != 0L && (System.nanoTime() - stopped) / 1e9 * fast > 3; val over = trouble == Trouble.OVER && at() > 3
            rest(rtt + body.size / rate); if (end) assertTrue("the end before the stop: always on would listen again", stopped != 0L)
            val from = Regex("&at=(\\d+)").find(query)!!.groupValues[1].toInt(); val b = if (cut) body.copyOf(body.size / 2) else body; var missed = false
            if (!over) { val skip = if (old) 0 else (got.size() - from).coerceIn(0, b.size); if (skip < b.size) { if (closed) missed = true else got.write(b, skip, b.size - skip) } }
            if (end && !cut) ended = true
            if (cut || trouble == Trouble.NO_ANSWER && (i == 2 || end && !broke)) { broke = true; return VoiceUpload.Answer.Broke(true) }
            return if (over) VoiceUpload.Answer.Got(404, null) else if (old) VoiceUpload.Answer.Got(200, null) else VoiceUpload.Answer.Got(if (missed) 409 else 200, got.size().toLong())
        }
    }
    private class Told(val got: ByteArray, val lost: Int, val over: Boolean, val tells: Int, val late: Double, val requests: Int)
    private fun dictate(secs: Double, h: Hub): Told {
        val done = CountDownLatch(1); var lost = -1; var over = false; var tells = 0
        val u = VoiceUpload(h::answer, { tells++; if (h.stopped == 0L) h.stopped = System.nanoTime(); if (lost >= 0) done.countDown() }, {}, { l, o -> lost = l; over = o; if (tells > 0) done.countDown() }, life(30.0), life(5.0), life(0.25))
        u.start(); u.address(); val all = sound(secs); var i = 0
        while (i < all.size) { val n = minOf(6400, all.size - i); val due = life((i + n) / 32_000.0) - (System.nanoTime() - h.t0) / 1_000_000; if (due > 0) Thread.sleep(due); u.add(all.copyOfRange(i, i + n)); i += n }
        val t = h.at(); u.end(); assertTrue("it never ends", done.await(20, TimeUnit.SECONDS)); return Told(h.got.toByteArray(), lost, over, tells, h.at() - t, h.requests)
    }
    /** The cases wait most of the time, so they run side by side; the first failure is the test's. */
    private fun together(vararg f: () -> Unit) {
        val failed = java.util.concurrent.ConcurrentLinkedQueue<Throwable>()
        f.map { Thread { try { it() } catch (e: Throwable) { failed.add(e) } }.also { t -> t.start() } }.forEach { it.join() }
        failed.firstOrNull()?.let { throw it }
    }
    private fun both(f: (Boolean) -> Unit) = together({ f(false) }, { f(true) })

    @Test fun aLineWithALongRoundTripLosesNothing() = both { old ->
        together(*listOf(0.12 to 15.0, 0.2 to 15.0, 0.2 to 60.0).map { (rtt, secs) -> {
            val t = dictate(secs, Hub(rtt, old = old)); assertArrayEquals("$rtt s, $secs s, old $old", sound(secs), t.got); assertEquals(0, t.lost); assertEquals(1, t.tells)
            assertTrue("$rtt s, $secs s, old $old: the last words ${t.late} s after the end", t.late < 6)
        } }.toTypedArray())
    }
    @Test fun aLineSlowerThanSpeechGetsItAllThereBeforeTheHubStopsListening() = both { old ->
        val t = dictate(15.0, Hub(0.1, 16_000.0, old)); assertArrayEquals("old $old", sound(15.0), t.got); assertEquals(0, t.lost); assertTrue("it did take longer than the speech", t.late > 10)
    }
    @Test fun aLineCutForTwoSecondsPutsNothingInTwice() = both { old ->
        val t = dictate(15.0, Hub(0.05, old = old, trouble = Trouble.CUT)); val all = sound(15.0)
        if (!old) { assertArrayEquals(all, t.got); assertEquals(0, t.lost); return@both }
        // an older hub cannot say what it heard of the request that broke: that one is not sent again, and the person is told
        val k = t.got.indices.firstOrNull { t.got[it] != all[it] } ?: t.got.size; val gap = all.size - t.got.size
        assertTrue("one gap, nothing twice", gap > 0 && t.got.copyOfRange(k, t.got.size).contentEquals(all.copyOfRange(k + gap, all.size))); assertTrue("${t.lost} $gap", t.lost >= gap && t.lost < all.size / 4)
    }
    @Test fun anAnswerThatNeverCamePutsNothingInTwice() = both { old ->
        val t = dictate(6.0, Hub(old = old, trouble = Trouble.NO_ANSWER)); assertArrayEquals("old $old", sound(6.0), t.got); assertEquals("an older hub: it may be missing, so it is said", old, t.lost > 0); assertEquals(1, t.tells)
    }
    @Test fun aQuickLineIsAsItWasARequestPer200MsAndTheEndAtOnce() = both { old ->
        val t = dictate(6.0, Hub(old = old)); assertArrayEquals(sound(6.0), t.got); assertTrue("${t.requests}", t.requests <= 31)
        // the end comes while the loop sleeps for want of sound. One that slept on would be late every time, a pause of the test only makes some late: the quickest of five
        val quickest = (1..5).minOf {
            val h = Hub(old = old); val sent = CountDownLatch(1); val done = CountDownLatch(1)
            val u = VoiceUpload({ q, b, o -> h.answer(q, b, o).also { sent.countDown() } }, { h.stopped = System.nanoTime() }, {}, { _, _ -> done.countDown() })
            u.add(sound(0.2)); u.address(); u.start(); assertTrue(sent.await(5, TimeUnit.SECONDS)); rest(0.2); val t = h.at(); u.end(); assertTrue(done.await(5, TimeUnit.SECONDS)); h.at() - t
        }
        assertTrue("$quickest", quickest < 1.5)
    }
    @Test fun soundThatNeverArrivesIsSaidAndTheHubIsToldAllTheSame() {
        val t = dictate(6.0, Hub(1.0, trouble = Trouble.OVER)); assertTrue(t.lost > 0); assertTrue(t.over); assertEquals(1, t.tells)
    }
    /** What was on its way as the hub ended it (dictation stopped elsewhere) is no loss to report, a second or more is. The hub's answer ends the session
     *  while exactly `waits` bytes are unsent or in flight: by amount, not by the clock, so a pause of the test changes nothing. */
    @Test fun whatWasOnItsWayAsTheHubEndedItIsNoLoss() {
        for ((waits, want) in listOf(6400 to 0, VoiceUpload.LAST - 2 to 0, VoiceUpload.LAST to VoiceUpload.LAST, 96_000 to 96_000)) {
            val done = CountDownLatch(1); var lost = -1; var over = false; var n = 0; lateinit var u: VoiceUpload
            u = VoiceUpload({ _, b, _ -> n++; u.add(ByteArray(if (n == 1) 6400 else waits - b.size)); if (n == 1) VoiceUpload.Answer.Got(200, b.size.toLong()) else VoiceUpload.Answer.Got(404, null) }, {}, {}, { l, o -> lost = l; over = o; done.countDown() })
            u.add(ByteArray(6400)); u.address(); u.start(); assertTrue(done.await(5, TimeUnit.SECONDS)); assertEquals("$waits", want, lost); assertTrue(over); assertEquals(2, n)
        }
    }
    @Test fun withNoWayThroughTheMicrophoneGoesOffBeforeTheLastTry() {
        val t0 = System.nanoTime(); var off = 0L; var lost = -1; val done = CountDownLatch(1)
        val u = VoiceUpload({ _, _, _ -> VoiceUpload.Answer.Broke(false) }, { done.countDown() }, { if (off == 0L) off = (System.nanoTime() - t0) / 1_000_000 }, { l, _ -> lost = l }, 1500, 300, 25)
        u.add(sound(2.0)); u.end(); u.address(); u.start(); assertTrue(done.await(5, TimeUnit.SECONDS)); assertEquals(64_000, lost); assertTrue("$off", off in 300..1000)
    }
    /** Half of a sample at the end must not turn into empty requests without a pause (an older hub answers each "ok"). */
    @Test fun halfASampleAtTheEndIsTheEnd() = both { old ->
        val h = Hub(old = old); val done = CountDownLatch(1); var lost = -1; val all = sound(1.0) + 7
        val u = VoiceUpload(h::answer, { h.stopped = System.nanoTime() }, {}, { l, _ -> lost = l; done.countDown() }); u.add(all); u.end(); u.address(); u.start()
        assertTrue(done.await(3, TimeUnit.SECONDS)); assertEquals(0, lost); assertArrayEquals(all, h.got.toByteArray()); assertEquals(1, h.requests)
    }
    /** The hub ended the session itself: what was just on its way is no loss, a queue is. */
    @Test fun theHubEndsTheSession() {
        for ((n, want) in listOf(6000 to 0, 64_000 to 64_000)) {
            val done = CountDownLatch(1); var lost = -1; val u = VoiceUpload({ _, _, _ -> Thread.sleep(50); VoiceUpload.Answer.Broke(false) }, {}, {}, { l, _ -> lost = l; done.countDown() }, again = 20)
            u.add(ByteArray(n)); u.address(); u.start(); Thread.sleep(100); u.close(); assertTrue(done.await(3, TimeUnit.SECONDS)); assertEquals(want, lost)
        }
    }
    /** The connection is gone: a request that a dead line swallowed comes back much later, and nobody hears of it. */
    @Test fun anUploadLetGoSaysNothingLater() = together(*listOf<Pair<Boolean, VoiceUpload.Answer>>(true to VoiceUpload.Answer.Broke(true), false to VoiceUpload.Answer.Broke(true), true to VoiceUpload.Answer.Got(404, null)).map { (ended, late) -> {
        var said = 0; var requests = 0; val sent = CountDownLatch(1); val line = CountDownLatch(1); val back = CountDownLatch(1)
        val u = VoiceUpload({ _, _, _ -> requests++; sent.countDown(); line.await(); back.countDown(); late }, { said++ }, { said++ }, { _, _ -> said++ }, deaf = 0, again = 20)
        u.add(sound(2.0)); u.address(); if (ended) u.end(); u.start(); assertTrue(sent.await(5, TimeUnit.SECONDS)); u.drop(); assertTrue(u.dropped); line.countDown()
        assertTrue(back.await(3, TimeUnit.SECONDS)); Thread.sleep(150); assertEquals(1, requests); assertEquals("ended $ended", 0, said)
    } }.toTypedArray())
    /** Always-on starts again when the hub has no session for this phone and no last words are on their way. */
    @Test fun alwaysOnWaitsForTheSessionBefore() {
        val s = HubSession(); assertTrue(s.free(false)); assertFalse("last words on their way", s.free(true))
        s.view("a", true); assertFalse(s.free(false)); s.view("b", false); assertFalse("another thread's view", s.free(false)); s.view("a", false); assertTrue(s.free(false))
        s.view("a", true); s.view("a", false); s.view("b", true); assertFalse("it went to another thread", s.free(false));
        assertNull(s.ask); s.gone(); assertFalse("the hub may still have it", s.free(false)); assertEquals("b", s.ask)
        s.asked("b", true); s.asked("a", false); assertFalse(s.free(false)); s.asked("b", false); assertTrue("the hub ended it", s.free(false)); assertNull(s.ask)
        s.gone(); assertTrue("there was none", s.free(false)); s.view("c", true); assertNull("a new one, on this connection", s.ask); s.asked("c", false); assertFalse(s.free(false))
    }
    /** Back after a lost connection: the phone stops its own old session, and nobody else's. */
    @Test fun onlyItsOwnOldSessionIsStopped() = kotlinx.coroutines.runBlocking {
        for ((there, want) in listOf(true to listOf("&at=4000000000", "stop", "&at=4000000000&end=1"), false to listOf("&at=4000000000"))) {
            val did = ArrayList<String>(); HubSession.endOld({ did.add(it); there }) { did.add("stop") }; assertEquals(want, did)
        }
    }
    /** The line fell and the button was pressed to stop: that press starts nothing, the next one does. */
    @Test fun aStopThatCameLateStartsNothing() {
        val l = LateStop(); assertFalse("nothing fell", l.takes("a", 500))
        l.off("a", 10_000); assertFalse("another thread", l.takes("b", 10_100)); assertTrue(l.takes("a", 10_900)); assertFalse("pressed again it starts", l.takes("a", 10_950))
        l.off("a", 20_000); assertFalse("a second later it starts", l.takes("a", 21_000))
    }
}
