package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

// The full picker's rules on test/mobile/model_deck_cases.json, which iOS (ModelDeck.swift) and the web (model-deck.ts) read too.
class ModelDeckTest {
    private val cases: JSONObject by lazy {
        var f = File("").absoluteFile
        while (!File(f, "test/mobile/model_deck_cases.json").exists()) f = f.parentFile
        JSONObject(File(f, "test/mobile/model_deck_cases.json").readText())
    }
    private fun each(kind: String, check: (JSONObject) -> Unit) { val a = cases.getJSONArray(kind); assertTrue(a.length() > 0); for (i in 0 until a.length()) check(a.getJSONObject(i)) }
    private fun deck(name: String) = parseDeck(cases.getJSONObject("pickers").getJSONObject(name))
    private fun pick(o: JSONObject) = DeckPick(o.getString("provider"), o.getString("model"), o.getString("effort"), o.getString("speed"), o.getString("runtime"), o.getString("account"))
    private fun plain(v: Any?): Any? = when (v) { is JSONArray -> (0 until v.length()).map { plain(v.get(it)) }; JSONObject.NULL -> null; else -> v }

    @Test fun decks() = each("decks") { c ->
        val name = c.getString("picker"); val d = deck(name)
        assertEquals(name, pick(c.getJSONObject("now")), d.now)
        assertEquals(name, plain(c.getJSONArray("agents")), d.agents.map { listOf(it.id, it.ok, it.why, it.listed) })
        assertEquals(name, plain(c.getJSONArray("models")), d.agents.flatMap { it.models }.map { m -> listOf(m.provider, m.value, m.name, m.sub, m.ok, m.efforts.map { it.value }, m.speeds.map { it.value }) })
        assertEquals(name, plain(c.get("stars")), d.stars?.map { it.key })
    }
    @Test fun drafts() = each("drafts") { c ->
        val name = c.getString("name"); val d = deck("now"); val p = pick(c.getJSONObject("draft"))
        assertEquals(name, pick(c.getJSONObject("settled")), d.settled(p))
        assertEquals(name, c.getBoolean("changed"), d.changed(p))
        assertEquals(name, plain(c.getJSONArray("steps")), d.steps(p).map { listOf(it.first, it.second) })
        c.optJSONObject("request")?.let { r -> assertEquals(name, r.keys().asSequence().associateWith { r.getString(it) }, d.request(p).toMap()) }
    }
    @Test fun aStarMovesNothing() {
        val d = deck("now"); val haiku = d.agent("claude")!!.models[2]; val on = d.starring(haiku, true)
        assertEquals(listOf("codex/gpt-6.1-sol", "grok/grok-4.5", "claude/haiku"), on.stars!!.map { it.key }); assertEquals(d.now, on.now)
        assertFalse(on.starring(haiku, false).starred(haiku))
    }
    @Test fun anOlderHubListsAnAgentWhenAsked() {
        val old = deck("old"); assertFalse(old.agent("codex")!!.listed)
        val now = old.adding("codex", deck("now")); assertTrue(now.agent("codex")!!.listed); assertEquals(3, now.agent("codex")!!.models.size)
    }
    @Test fun aNewThreadsChoice() {
        val d = deck("now")
        assertEquals(DNewThreadChoice(), d.choice(DNewThreadChoice(), d.now))
        assertEquals(DNewThreadChoice(effort = "max"), d.choice(DNewThreadChoice(), d.now.copy(effort = "max")))
        assertEquals(DNewThreadChoice(provider = "codex", model = "", effort = "high", speed = ""), d.choice(DNewThreadChoice(), d.now.copy(provider = "codex", model = "")))
    }
}
