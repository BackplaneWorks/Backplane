package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

// test/mobile/favorite_models_cases.json holds this, iOS's FavoriteModels.swift and the web's favorite-models.ts to the same answers.
class FavoriteModelsTest {
    private val cases: JSONObject by lazy {
        var f = File("").absoluteFile
        while (!File(f, "test/mobile/favorite_models_cases.json").exists()) f = f.parentFile
        JSONObject(File(f, "test/mobile/favorite_models_cases.json").readText())
    }
    private fun each(kind: String, check: (JSONObject) -> Unit) { val a = cases.getJSONArray(kind); assertTrue(a.length() > 0); for (i in 0 until a.length()) check(a.getJSONObject(i)) }
    private fun box(a: JSONArray) = FavoriteBox(a.getDouble(0).toFloat(), a.getDouble(1).toFloat(), a.getDouble(2).toFloat(), a.getDouble(3).toFloat())
    private val duo = FavoriteBox(0f, 50f, 466f, 594f)

    @Test fun rows() = each("rows") { c ->
        val f = c.getJSONArray("favorites")
        val got = FavoriteRow.list((0 until f.length()).map { parseFavorite(f.getJSONObject(it)) }, c.getString("provider"), c.getString("model"))
        val w = c.getJSONArray("want")
        assertEquals(c.getString("name"), (0 until w.length()).map { i -> w.getJSONArray(i).let { listOf(it.getString(0), it.getString(1), it.getBoolean(2), it.getBoolean(3)) } }, got.map { listOf(it.name, it.sub, it.on, it.ok) })
    }
    @Test fun places() = each("places") { c ->
        val got = FavoritePlace.of(box(c.getJSONArray("box")), box(c.getJSONArray("anchor")), c.getInt("rows"), c.getDouble("row").toFloat()); val w = c.getJSONObject("want")
        assertEquals(c.getString("name"), box(w.getJSONArray("frame")), got.frame)
        assertEquals(c.getString("name"), w.getBoolean("above") to w.getDouble("scroll").toFloat(), got.above to got.scroll)
    }
    @Test fun touches() = each("touches") { c ->
        val name = c.getString("name")
        val ok = if (c.isNull("ok")) null else c.getJSONArray("ok").let { a -> (0 until a.length()).map { a.getBoolean(it) } }
        val place = FavoritePlace.of(duo, FavoriteBox(56f, 600f, 40f, 40f), ok?.size ?: 1, 44f)
        val path = c.getJSONArray("touch").let { a -> (0 until a.length()).map { a.getJSONArray(it).let { p -> p.getDouble(0).toFloat() to p.getDouble(1).toFloat() } } }
        val t = FavoriteTouch(path[0].first, path[0].second); var ticks = 0
        path.forEachIndexed { i, (x, y) ->
            if (t.move(x, y, place, ok, place.start)) ticks++
            assertEquals("$name: lit at $x, $y", if (c.getJSONArray("hover").isNull(i)) null else c.getJSONArray("hover").getInt(i), t.hover)
        }
        assertEquals("$name: ticks", c.getInt("ticks"), ticks)
        assertEquals("$name: let go", c.getString("end"), when (val e = t.end(ok)) { is FavoriteTouch.End.Pick -> "pick:${e.row}"; FavoriteTouch.End.Full -> "full"; FavoriteTouch.End.Cancel -> "cancel"; FavoriteTouch.End.Stay -> "stay" })
    }
    @Test fun aLongListScrollsUnderAHeldFinger() {
        val p = FavoritePlace.of(duo, FavoriteBox(56f, 320f, 40f, 40f), 12, 44f); val low = p.frame.bottom - 10; val high = p.frame.y + 10
        assertEquals("the first one is the lowest", 0, p.rowAt(80f, low, p.start)); assertEquals("nothing is below it", 0f, p.scrolls(80f, low, p.start))
        assertTrue("held at the top: up", p.scrolls(80f, high, p.start) < 0); assertEquals("until the last one", 0f, p.scrolls(80f, high, 0f)); assertEquals(11, p.rowAt(80f, high, 0f))
        assertTrue("and back down", p.scrolls(80f, low, 0f) > 0); assertEquals("beside it: no", 0f, p.scrolls(400f, high, 100f))
        val t = FavoriteTouch(76f, 340f); val ok = List(12) { true }; t.move(80f, high, p, ok, p.start); val first = t.hover!!
        assertTrue("the list moved under it: another is lit", t.move(80f, high, p, ok, p.start - 44f)); assertEquals(FavoriteTouch.End.Pick(first + 1), t.end(ok))
        val early = FavoriteTouch(76f, 340f); early.move(80f, low, p, null, 0f); assertEquals("rows that came in under a still finger", FavoriteTouch.End.Cancel, early.end(ok))
    }
    @Test fun theHubsPickerListsThem() {
        val p = parsePicker(JSONObject("""{"chip":"c","sections":[],"favorites":[{"key":"claude/opus","provider":"claude","model":"opus","label":"opus","note":"Opus 5.5 · x","on":true,"ok":true,"why":""}]}"""))
        assertEquals(listOf("claude/opus"), p.favorites?.map { it.key }); assertEquals("an older hub keeps none", null, parsePicker(JSONObject("""{"chip":"","sections":[]}""")).favorites)
    }
}
