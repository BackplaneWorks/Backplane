package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/** A picture comes once: as a file when the hub serves files by address (`blobs`), else as text in the answer. */
class PictureAskTest {
    private fun asks() = listOf(JSONObject().put("id", "t1~a.png"), JSONObject().put("entry", "e1").put("path", "/p/a.png"))

    @Test fun `a hub with blobs is asked for the address only`() {
        for (p in asks()) {
            val keys = p.keySet().toSet()
            val sent = JSONObject(pictureAsk(p, setOf("images", "blobs")).toString())
            assertEquals(true, sent.get("metaOnly"))
            assertEquals(keys + "metaOnly", sent.keySet())
        }
    }

    @Test fun `a hub without blobs is asked as before`() {
        for (p in asks()) {
            val before = p.toString()
            assertFalse(JSONObject(pictureAsk(p, setOf("images")).toString()).has("metaOnly"))
            assertEquals(before, p.toString())
        }
    }

    // DataClient itself does not run in a unit test (it needs Android), so its two questions are read in the source. Inside
    // `JSONObject().apply { }` a bare `has("blobs")` is the JSON object's own `has`, which is how every picture once came twice.
    @Test fun `both questions go through it`() {
        val src = File("src/main/java/dev/backplane/mobile/DataClient.kt").readText()
        for (m in listOf("attachment.get", "message.image")) {
            val at = src.indexOf("call(\"$m\", params)")
            assertTrue("no question $m", at > 0)
            assertTrue("$m is asked without pictureAsk", src.substring(0, at).substringAfterLast("val params = ").startsWith("pictureAsk("))
        }
    }
}
