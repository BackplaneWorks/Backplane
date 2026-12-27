package dev.backplane.mobile

import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.yield
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.IOException

/** The uploader against a stand-in hub with a clock of its own: counts only, no waiting. iOS: PictureUploadsTests.swift, the same cases. */
class PictureUploadsTest {
    private class Hub(val rate: Int = 1_000_000) : PictureUploads.Line {
        val held = HashMap<String, ByteArrayOutputStream>(); val drops = mutableListOf<String>(); var posts = 0; var sent = 0; var pauses = 0; var biggest = 0; var name = "hub"; val order = mutableListOf<String>(); private var clock = 0L
        var trouble: (post: Int, size: Int) -> String = { _, _ -> "" }
        override suspend fun post(u: PictureUpload, at: Int, piece: ByteArray, drop: Boolean): PictureUploads.Answer {
            check(posts < 1000) { "requests without end" }
            yield(); if (u.hub != name) { posts++; throw IOException("another hub") }
            if (drop) { drops += u.key; held.remove(u.key); return PictureUploads.Answer(200, null) }
            val t = trouble(posts++, piece.size); sent += piece.size; biggest = maxOf(biggest, piece.size); clock += 30 + piece.size * 1000L / rate
            when (t) { "cut" -> throw IOException(); "old" -> return PictureUploads.Answer(200, null); "413", "503" -> return PictureUploads.Answer(t.toInt(), null) }
            val b = held.getOrPut(u.key) { ByteArrayOutputStream() }; val skip = b.size() - at
            if (skip in 0 until piece.size) b.write(piece, skip, piece.size - skip)
            if (t == "lost") throw IOException()
            if (b.size() >= u.bytes.size && u.key !in order) order += u.key
            return PictureUploads.Answer(200, b.size())
        }
        suspend fun begun(key: String) { while ((held[key]?.size() ?: 0) == 0) yield() }
        override suspend fun pause(ms: Long) { pauses++; clock += ms; yield() }
        override fun now() = clock
    }
    private fun picture(n: Int, seed: Int = 1) = ByteArray(n).also { java.util.Random(seed.toLong()).nextBytes(it) }
    private lateinit var scope: kotlinx.coroutines.CoroutineScope
    private fun run(h: Hub, body: suspend (PictureUploads) -> Unit) = runBlocking { withTimeout(20_000) { var n = 0; scope = this; body(PictureUploads(this, h, { h.name }, { "k${n++}" })) } }

    @Test fun wholeInPieces() { val h = Hub(100_000); run(h) { ups ->
        val b = picture(3_000_000); val (u) = ups.take("t", listOf(b)); u.settled()
        assertEquals(PictureUpload.State.THERE, u.state); assertArrayEquals(b, h.held["k0"]!!.toByteArray()); assertEquals(b.size, h.sent)
        assertTrue("a slow line gets pieces of about 4 s: ${h.biggest}", h.biggest <= 420_000); assertTrue("${h.posts}", h.posts <= 12)
    } }
    @Test fun aCutLineGoesOnFromWhatIsThere() { for (kind in listOf("cut", "lost", "503")) { val h = Hub(); h.trouble = { i, _ -> if (i in 3..5) kind else "" }; run(h) { ups ->
        val b = picture(4_000_000); val (u) = ups.take("t", listOf(b)); u.settled()
        assertEquals(kind, PictureUpload.State.THERE, u.state); assertArrayEquals(kind, b, h.held["k0"]!!.toByteArray()); assertEquals(3, h.pauses)
        assertTrue("$kind: no more than the broken piece twice, ${h.sent}", h.sent <= b.size + PictureUploads.MOST)
    } } }
    @Test fun refusedOrAnOlderHub() { for (kind in listOf("old", "413")) { val h = Hub(); h.trouble = { _, _ -> kind }; run(h) { ups ->
        val (u) = ups.take("t", listOf(picture(900_000))); u.settled(); assertEquals(PictureUpload.State.REFUSED, u.state); assertEquals(kind, 0, h.sent); assertEquals(1, h.posts)
    } } }
    @Test fun aLimitOfAProxyIsSeenAtTheFirstPiece() { val h = Hub(); h.trouble = { _, n -> if (n > 0) "413" else "" }; run(h) { ups ->
        val (u) = ups.take("t", listOf(picture(900_000))); u.settled(); assertEquals(PictureUpload.State.REFUSED, u.state); assertEquals(2, h.posts)
    } }
    @Test fun takenOutOfTheDraft() { val h = Hub(); run(h) { ups ->
        val a = picture(600_000, 1); val b = picture(600_000, 2)
        ups.draft("t", listOf(a, b)); ups.draft("other", listOf(a)); yield(); ups.draft("t", listOf(b))
        val (u) = ups.take("t", listOf(b)); u.settled(); assertEquals("k1", u.key); assertEquals(PictureUpload.State.THERE, u.state)
        val (o) = ups.take("other", listOf(a)); o.settled(); assertEquals("k2", o.key); assertEquals(listOf("k0"), h.drops); assertNull(h.held["k0"])
    } }
    @Test fun aMessageKeepsItsPicturesWhenTheDraftEmpties() { val h = Hub(); run(h) { ups ->
        val a = picture(600_000); ups.draft("t", listOf(a)); yield()
        val (u) = ups.take("t", listOf(a)); ups.draft("t", emptyList()); u.settled(); assertEquals("k0", u.key); assertEquals(PictureUpload.State.THERE, u.state); assertTrue(h.drops.isEmpty())
        ups.release(listOf(u)); assertEquals("the same photo again is a new one", "k1", ups.take("t", listOf(a))[0].also { it.settled() }.key)
    } }
    @Test fun theSamePictureTwiceIsTwo() { val h = Hub(); run(h) { ups ->
        val a = picture(70_000); val us = ups.take("t", listOf(a, a)); us.forEach { it.settled() }; assertEquals(listOf("k0", "k1"), us.map { it.key }); assertEquals(2, h.held.size)
    } }
    @Test fun upAgainWhenTheHubLostIt() { val h = Hub(); run(h) { ups ->
        val a = picture(600_000); val (u) = ups.take("t", listOf(a)); u.settled(); h.held.clear(); ups.again(u); u.settled()
        assertEquals(PictureUpload.State.THERE, u.state); assertArrayEquals(a, h.held["k0"]!!.toByteArray())
    } }
    /** A draft of another computer rests and goes on when that one is in use again; nothing waits for it. */
    @Test fun twoHubs() { val h = Hub(); run(h) { ups ->
        val a = picture(3_000_000, 1); val b = picture(600_000, 2)
        ups.draft("t", listOf(a)); h.begun("k0"); assertTrue("on its way", h.held["k0"]!!.size() < a.size)
        h.name = "other"; val (u) = ups.take("t", listOf(b)); u.settled(); assertEquals(PictureUpload.State.THERE, u.state); assertArrayEquals(b, h.held["k1"]!!.toByteArray())
        val posts = h.posts; repeat(50) { yield() }; assertEquals("nothing is asked for the one that rests", posts, h.posts); val had = h.held["k0"]!!.size(); assertTrue(had < a.size)
        h.name = "hub"; ups.wake(); val (o) = ups.take("t", listOf(a)); o.settled(); assertEquals("k0", o.key); assertArrayEquals(a, h.held["k0"]!!.toByteArray())
        assertTrue("it goes on from what is there: ${h.sent}", h.sent <= a.size + b.size + PictureUploads.MOST)
    } }
    @Test fun aSentMessageGoesBeforeDrafts() { val h = Hub(); run(h) { ups ->
        val big = picture(6_000_000, 1); val c = picture(600_000, 2); val b = picture(600_000, 3)
        ups.draft("one", listOf(big, c)); h.begun("k0"); val (u) = ups.take("two", listOf(b)); u.settled()
        ups.take("one", listOf(big, c)).forEach { it.settled() }; assertEquals("k2", h.order.first()); assertTrue("${h.sent}", h.sent <= 7_200_000)
    } }
    @Test fun oneThatFailsAndFailsDoesNotHoldTheOthers() { val h = object : PictureUploads.Line {
        var bad = 0; val good = Hub()
        override suspend fun post(u: PictureUpload, at: Int, piece: ByteArray, drop: Boolean) = if (u.key == "k0" && !drop) { yield(); check(bad++ < 100); PictureUploads.Answer(500, null) } else good.post(u, at, piece, drop)
        override suspend fun pause(ms: Long) = good.pause(ms)
        override fun now() = good.now()
    }; runBlocking { withTimeout(20_000) { var n = 0; val ups = PictureUploads(this, h, { "hub" }, { "k${n++}" })
        val (_, u) = ups.take("t", listOf(picture(70_000, 1), picture(600_000, 2))); u.settled(); assertEquals(PictureUpload.State.THERE, u.state); ups.forget("hub")
    } } }
    @Test fun aForgottenHubEndsItsUploads() { val h = Hub(); run(h) { ups ->
        val (u) = ups.take("t", listOf(picture(3_000_000))); yield(); h.name = "other"; ups.forget("hub"); u.settled(); assertEquals(PictureUpload.State.GONE, u.state)
        val posts = h.posts; repeat(20) { yield() }; assertTrue(h.posts <= posts + 1)
    } }
    /** After a start: nothing goes up before the hub has said that a picture is missing; then it goes on from what is there. */
    @Test fun aKeptMessageGoesOn() { val h = Hub(); run(h) { ups ->
        val a = picture(3_000_000, 1); val b = picture(600_000, 2); h.held["x1"] = ByteArrayOutputStream().also { it.write(a, 0, 2_000_000) }; h.held["x2"] = ByteArrayOutputStream().also { it.write(b) }
        val us = ups.restore(SentPhotos.Message("hub", "t", "c", "", "", 1, listOf(SentPhotos.Picture("x1", "photo-1.jpg", "image/jpeg", a), SentPhotos.Picture("x2", "photo-2.jpg", "image/jpeg", b))))
        us.forEach { it.settled() }; repeat(20) { yield() }; assertEquals(0, h.posts); assertTrue(us.all { it.state == PictureUpload.State.THERE })
        us.forEach(ups::again); us.forEach { it.settled() }
        assertEquals("only what was missing", 1_000_000, h.sent); assertArrayEquals(a, h.held["x1"]!!.toByteArray()); assertTrue(us.all { it.state == PictureUpload.State.THERE })
    } }
    /** Undo while the picture goes up: the upload ends, the hub drops what it has, and the message that waits hears it. */
    @Test fun aMessageTakenBack() { val h = Hub(); run(h) { ups ->
        val us = ups.take("t", listOf(picture(3_000_000))); h.begun("k0"); ups.stop(us); us[0].settled(); repeat(20) { yield() }
        assertEquals(PictureUpload.State.GONE, us[0].state); assertEquals(listOf("k0"), h.drops); val posts = h.posts; repeat(20) { yield() }; assertEquals(posts, h.posts)
    } }
    /** Two photo messages one behind the other: the second's upload, begun in the draft, goes on while the first is still being sent. */
    @Test fun aSecondPhotoMessageKeepsWhatIsUp() { val h = Hub(); run(h) { ups ->
        val a = picture(2_000_000, 1); val b = picture(2_000_000, 2); val first = kotlinx.coroutines.CompletableDeferred<Unit>(); val out = mutableListOf<String>(); var ended = 0
        val lanes = SendLanes(scope) { ended++ }
        fun send(pic: ByteArray, wait: Boolean) { ups.draft("t", listOf(pic)); lanes.add("t", { ups.take("t", listOf(pic)) }) { us -> us.forEach { it.settled() }; if (wait) first.await(); out += us[0].key; ups.release(us) }; ups.draft("t", emptyList()) }
        send(a, true); send(b, false); repeat(60) { yield() }; assertEquals(setOf("t"), lanes.busy); assertTrue(out.isEmpty())
        first.complete(Unit); while (lanes.busy.isNotEmpty()) yield()
        assertEquals(listOf("k0", "k1"), out); assertEquals("every byte once", a.size + b.size, h.sent); assertTrue(h.drops.isEmpty()); assertEquals(1, ended)
    } }
    @Test fun sendingAgainEnds() { val s = SendAgain(); val waits = generateSequence { s.next() }.take(100).toList(); assertEquals(SendAgain.TRIES - 1, waits.size); assertEquals(1_000L, waits.first()); assertEquals(15_000L, waits.max()) }
}
