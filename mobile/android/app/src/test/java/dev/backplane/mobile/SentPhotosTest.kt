package dev.backplane.mobile

import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/** Sent messages with pictures on disk. iOS: SentPhotosTests.swift, the same cases. */
class SentPhotosTest {
    private val dir = File(System.getProperty("java.io.tmpdir"), "sent-photos-" + java.util.UUID.randomUUID())
    @After fun clean() { dir.deleteRecursively() }
    private fun message(id: String, at: Long = 1, hub: String = "h", size: Int = 1000, key: String? = "k$id") =
        SentPhotos.Message(hub, "t1", id, "words $id", "words $id\n\n[attachment: /a b]", at, listOf(SentPhotos.Picture(key, "photo-1.jpg", "image/jpeg", ByteArray(size) { it.toByte() })),
            mapOf("id" to "m1", "text" to "quoted"), "{\"stt\":\"x\"}", listOf(DAttachedFile("a b", "/a b")), listOf("o1", "o2"))

    @Test fun comesBackAsItWas() {
        assertTrue(SentPhotos(dir).keep(message("a"))); val m = SentPhotos(dir).of("h").single(); val o = message("a")
        assertEquals(listOf(o.hub, o.thread, o.clientId, o.words, o.text, o.at, o.replyTo, o.voice, o.files, o.older), listOf(m.hub, m.thread, m.clientId, m.words, m.text, m.at, m.replyTo, m.voice, m.files, m.older))
        val p = m.pictures.single(); assertEquals(listOf("ka", "photo-1.jpg", "image/jpeg"), listOf(p.key, p.name, p.mime)); assertArrayEquals(o.pictures[0].bytes, p.bytes)
        SentPhotos(dir).keep(message("b", key = null)); assertNull(SentPhotos(dir).one("b")!!.pictures[0].key); assertNull(SentPhotos(dir).one("c"))
    }
    @Test fun inTheOrderSentAndOnlyThisHubs() {
        val s = SentPhotos(dir); s.keep(message("z", 1)); s.keep(message("a", 3)); s.keep(message("m", 2)); s.keep(message("x", 0, "other"))
        assertEquals(listOf("z", "m", "a"), s.of("h").map { it.clientId }); s.drop("m"); assertEquals(listOf("z", "a"), s.of("h").map { it.clientId })
        s.forget("h"); assertTrue(s.of("h").isEmpty()); assertEquals(1, s.of("other").size); s.forget(null); assertFalse(dir.exists())
    }
    /** "Not sent" outlives the app and waits for the person; Retry takes the mark away; Remove leaves nothing. */
    @Test fun notSentWaitsForThePerson() {
        val s = SentPhotos(dir); s.keep(message("a")); s.keep(message("b", 2)); s.notSent("a", true); s.notSent("gone", true)
        assertEquals(listOf(true, false), SentPhotos(dir).of("h").map { it.notSent }); assertTrue(s.one("a")!!.notSent); assertEquals(setOf("a", "b"), dir.list()!!.toSet())
        s.notSent("a", false); assertFalse(SentPhotos(dir).one("a")!!.notSent); s.notSent("a", true); s.drop("a"); s.drop("b"); assertEquals(0, dir.list()!!.size)
    }
    @Test fun notOverTheCap() {
        val s = SentPhotos(dir, 5_000); assertTrue(s.keep(message("a", size = 2_000))); assertFalse(s.keep(message("b", size = 3_000)))
        assertEquals(listOf("a"), s.of("h").map { it.clientId }); s.drop("a"); assertTrue(s.keep(message("b", size = 3_000)))
    }
    /** A disk that takes nothing: it says so, throws nothing, and leaves nothing half. */
    @Test fun aFailedWriteOnlyMeansNotKept() {
        dir.writeText("a file where the folder should be"); val s = SentPhotos(dir)
        assertFalse(s.keep(message("a"))); assertTrue(s.of("h").isEmpty()); assertNull(s.one("a")); s.drop("a"); s.forget("h")
        dir.delete(); File(dir, "b.tmp/0").mkdirs(); File(dir, "b.tmp/0/x").writeText("x"); dir.setWritable(false); val ok = s.keep(message("b")); dir.setWritable(true)
        assertEquals(if (ok) listOf("b") else emptyList<String>(), s.of("h").map { it.clientId })
    }
    @Test fun aReadFailureLeavesTheMessageForLater() {
        val s = SentPhotos(dir); s.keep(message("a")); s.keep(message("b"))
        for ((name, hub) in listOf("a/message.json" to "other", "b/0" to "h")) {
            val file = File(dir, name); val held = File(dir, "held")
            assertTrue(file.renameTo(held))
            assertFalse(s.of(hub).any { it.clientId == name.take(1) })
            assertTrue(held.renameTo(file))
            assertTrue(s.one(name.take(1))!!.pictures.first().bytes.contentEquals(message("x").pictures.first().bytes))
        }
    }
    @Test fun oldStagingGoesButAnUnreadableMessageCanComeBack() {
        val day = 86_400_000L
        var clock = System.currentTimeMillis()
        val s = SentPhotos(dir, 5_000) { clock }
        assertTrue(s.keep(message("a", size = 3_000)))
        val old = File(dir, "a"); val tmp = File(dir, "x.tmp")
        assertTrue(tmp.mkdir()); File(tmp, "0").writeBytes(ByteArray(5000))
        File(old, "0").writeBytes(ByteArray(2_900))
        clock = maxOf(tmp.lastModified(), old.lastModified()) + day / 2
        assertTrue(s.of("h").isEmpty()); assertTrue(tmp.exists())
        clock += day
        assertFalse(s.keep(message("b", size = 3_000))); assertFalse(tmp.exists())
        clock += 14 * day
        assertTrue(s.keep(message("b", size = 3_000)))
        File(old, "0").writeBytes(ByteArray(3_000)); assertTrue(s.one("a") != null)
        assertFalse(s.keep(message("c", size = 3_000)))
    }
    @Test fun aHalfWrittenOneStaysHidden() {
        val s = SentPhotos(dir); s.keep(message("a")); s.keep(message("b")); s.keep(message("c")); s.keep(message("d", 9))
        File(dir, "a").renameTo(File(dir, "a.tmp")); File(dir, "b/0").delete(); File(dir, "c/0").writeBytes(ByteArray(10))
        assertEquals(listOf("d"), s.of("h").map { it.clientId })
    }
}
