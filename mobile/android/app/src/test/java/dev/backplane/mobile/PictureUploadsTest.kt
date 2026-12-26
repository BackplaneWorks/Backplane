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
        val held = HashMap<String, ByteArrayOutputStream>(); val drops = mutableListOf<String>(); var posts = 0; var sent = 0; var pauses = 0; var biggest = 0; private var clock = 0L
        var trouble: (post: Int, size: Int) -> String = { _, _ -> "" }
        override suspend fun post(u: PictureUpload, at: Int, piece: ByteArray, drop: Boolean): PictureUploads.Answer {
            check(posts < 1000) { "requests without end" }
            yield(); if (drop) { drops += u.key; held.remove(u.key); return PictureUploads.Answer(200, null) }
            val t = trouble(posts++, piece.size); sent += piece.size; biggest = maxOf(biggest, piece.size); clock += 30 + piece.size * 1000L / rate
            when (t) { "cut" -> throw IOException(); "old" -> return PictureUploads.Answer(200, null); "413", "503" -> return PictureUploads.Answer(t.toInt(), null) }
            val b = held.getOrPut(u.key) { ByteArrayOutputStream() }; val skip = b.size() - at
            if (skip in 0 until piece.size) b.write(piece, skip, piece.size - skip)
            if (t == "lost") throw IOException()
            return PictureUploads.Answer(200, b.size())
        }
        override suspend fun pause(ms: Long) { pauses++; clock += ms; yield() }
        override fun now() = clock
    }
    private fun picture(n: Int, seed: Int = 1) = ByteArray(n).also { java.util.Random(seed.toLong()).nextBytes(it) }
    private fun run(h: Hub, body: suspend (PictureUploads) -> Unit) = runBlocking { withTimeout(20_000) { var n = 0; body(PictureUploads(this, h, { "hub" }, { "k${n++}" })) } }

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
}
