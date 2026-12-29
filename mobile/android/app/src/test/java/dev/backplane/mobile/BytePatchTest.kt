package dev.backplane.mobile

import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.io.File

// test/mobile/byte_patch_cases.json is written by the hub's own test (native/host/src/wire/bytepatch.rs): this, the iPhone's and the hub's sides agree on it.
class BytePatchTest {
    private val cases: JSONArray by lazy {
        var f = File("").absoluteFile
        while (!File(f, "test/mobile/byte_patch_cases.json").exists()) f = f.parentFile
        JSONArray(File(f, "test/mobile/byte_patch_cases.json").readText())
    }
    private fun ops(r: JSONObject) = r.getJSONArray("patch").let { a -> List(a.length()) { a.get(it) } }
    private fun name(s: String) = BytePatch.id(s.toByteArray())

    @Test fun theHubsPatchesGiveTheWholeText() {
        assertTrue(cases.length() >= 6)
        for (i in 0 until cases.length()) {
            val c = cases.getJSONObject(i); val r = c.getJSONObject("reply"); val held = c.getString("held")
            assertEquals(c.getString("name"), name(held), r.getString("from"))
            assertEquals(c.getString("name"), c.getString("whole"), BytePatch.apply(held.toByteArray(), ops(r), r.getString("hash"))?.toString(Charsets.UTF_8))
        }
    }

    @Test fun bytesCutAnywhereAndTheEnds() {
        val held = "näher 漢".toByteArray()
        fun whole(vararg ops: Any?, of: ByteArray) = BytePatch.apply(held, ops.toList(), BytePatch.id(of))?.toList()
        // the hub cuts no character of a text; bytes (a model's) may be cut anywhere
        val new = held.copyOfRange(0, 2) + byteArrayOf(0x62) + held.copyOfRange(3, held.size)
        assertEquals(new.toList(), whole(0, 2, byteArrayOf(0x62), 3, held.size - 3, of = new))
        assertEquals(held.toList(), whole(0L, held.size.toLong(), of = held))
        assertEquals(emptyList<Byte>(), whole(of = ByteArray(0)))
        assertEquals("a".toByteArray().toList() + held.toList(), whole("a", 0, held.size, of = "a".toByteArray() + held))
    }

    @Test fun whatIsNoPatchOfTheseBytesIsRefused() {
        val held = "0123456789".toByteArray(); val h = BytePatch.id(held)
        for (bad in listOf(listOf(0, 11), listOf(-1, 5), listOf(0, -1), listOf(11, 0), listOf(3), listOf(3, "x"), listOf(null), listOf(true), listOf(Long.MAX_VALUE, Long.MAX_VALUE)))
            assertNull("$bad", BytePatch.apply(held, bad, h))
        assertNull("another hash", BytePatch.apply(held, listOf(0, 9), h))
    }

    /** The hub's own model frames and patches (test/mobile/model_patch_cases.json), through the reader every frame goes through. */
    @Suppress("UNCHECKED_CAST")
    private fun HeldModel.take(b: ByteArray) = take(b, Cbor.decode(b) as Map<String, Any?>)
    private class Model(val name: String, val held: ByteArray, val patch: ByteArray, val whole: ByteArray)
    private val models: List<Model> by lazy {
        var f = File("").absoluteFile
        while (!File(f, "test/mobile/model_patch_cases.json").exists()) f = f.parentFile
        val a = JSONArray(File(f, "test/mobile/model_patch_cases.json").readText())
        fun bytes(s: String) = java.util.Base64.getDecoder().decode(s)
        List(a.length()) { i ->
            val o = a.getJSONObject(i)
            Model(o.getString("name"), bytes(o.getString("held")), bytes(o.getString("patch")), bytes(o.getString("whole")))
        }
    }
    @Test fun aChangedModelIsPutTogetherFromTheOneHeld() {
        assertTrue(models.size >= 3)
        var refused = 0
        for (m in models) {
            val h = HeldModel()
            assertTrue(PlotStore.isPlot(m.patch))
            assertNull("nothing held", h.take(m.patch))
            assertSame(m.held, h.take(m.held))
            assertArrayEquals(m.name, m.whole, h.take(m.patch))
            // not of the one held now: refused, and nothing is held after it; or (a change in place) the same model again
            val again = h.take(m.patch)
            if (again != null) assertArrayEquals(m.name, m.whole, again)
            else { refused++; assertNull("nothing is held after it", h.take(m.patch)) }
            assertSame(m.whole, h.take(m.whole))
        }
        assertTrue(refused > 0)
    }
    @Test fun aPartOrAnotherSourcesModelIsNotTheOneHeld() {
        val m = models[0]; val h = HeldModel()
        h.take(m.held)
        h.take(byteArrayOf(1), mapOf("key" to "2|/p|b", "part" to "R1", "mesh" to ByteArray(4)))
        assertArrayEquals(m.whole, h.take(m.patch))
        h.take(m.held, mapOf("key" to "2|/p|other", "mesh" to ByteArray(4)))
        assertNull(h.take(m.patch))
        h.take(m.held); h.clear()
        assertNull(h.take(m.patch))
    }

    /** A hub that answers from a list, and what it was asked. */
    private class Hub(vararg val says: String) {
        val asked = mutableListOf<String>()
        val ask: suspend (String) -> Pair<JSONObject, String?> = { have ->
            val t = says[asked.size]; asked += have
            val frame = """{"t":"reply","id":${asked.size},"ok":true,"result":$t}"""
            JSONObject(frame).getJSONObject("result") to BytePatch.result(frame, asked.size)
        }
    }
    private val one = """{"sections":[{"id":"needs","title":"Näher dran"}],"tabs":[]}"""
    private val two = """{"sections":[{"id":"needs","title":"Weiter weg"}],"tabs":[]}"""
    private fun patch(hash: String = name(two)): String {
        val at = one.toByteArray().size - "Näher dran\"}],\"tabs\":[]}".toByteArray().size
        val end = "\"}],\"tabs\":[]}".length
        return """{"from":"${name(one)}","hash":"$hash","patch":[0,$at,"Weiter weg",${one.toByteArray().size - end},$end]}"""
    }

    @Test fun theSecondReadIsAPatchOfTheFirst() = runBlocking {
        val hub = Hub(one, patch(), two); val h = HeldReply()
        assertEquals(JSONObject(one).toString(), h.read(hub.ask).toString())
        assertEquals(JSONObject(two).toString(), h.read(hub.ask).toString())
        h.read(hub.ask)
        assertEquals(listOf("", name(one), name(two)), hub.asked)
    }

    @Test fun aPatchThatDoesNotFitAsksForTheWholeOnce() = runBlocking {
        val hub = Hub(one, patch(hash = "0123456789abcdef"), two, two); val h = HeldReply()
        h.read(hub.ask)
        assertEquals(JSONObject(two).toString(), h.read(hub.ask).toString())
        h.read(hub.ask)
        assertEquals(listOf("", name(one), "", name(two)), hub.asked)
    }

    @Test fun aHubThatOnlySendsPatchesIsNotAskedForEver() = runBlocking {
        val hub = Hub(patch(), patch()); val h = HeldReply()
        assertTrue(runCatching { h.read(hub.ask) }.isFailure)
        assertEquals(listOf("", ""), hub.asked)
    }

    /** An older hub knows no `have`: the whole each time, as ever. */
    @Test fun anOlderHubsWholeRepliesAreTakenAsTheyAre() = runBlocking {
        val hub = Hub(one, two); val h = HeldReply()
        h.read(hub.ask)
        assertEquals(JSONObject(two).toString(), h.read(hub.ask).toString())
        assertEquals(listOf("", name(one)), hub.asked)
    }

    @Test fun aFrameOfAnotherFormHoldsNothing() = runBlocking {
        assertNull(BytePatch.result("""{"id":1,"t":"reply","ok":true,"result":{}}""", 1))
        assertNull(BytePatch.result("""{"t":"reply","id":2,"ok":true,"result":{}}""", 1))
        assertEquals("{}", BytePatch.result("""{"t":"reply","id":2,"ok":true,"result":{}}""", 2))
        val asked = mutableListOf<String>(); val h = HeldReply()
        repeat(2) { h.read { have -> asked += have; JSONObject(one) to null } }
        assertEquals(listOf("", ""), asked)
    }
}
