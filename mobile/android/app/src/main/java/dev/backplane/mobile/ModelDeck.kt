package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject

// The full model picker's facts and rules: every agent with its models in one answer of the hub (`thread.picker`), what the thread is on now, and the draft
// a person puts together. A draft is the sheet's alone; Set sends it whole. Nothing of Compose here: ModelDeckTest runs it on
// test/mobile/model_deck_cases.json, which iOS (ModelDeck.swift) and the web (model-deck.ts) read too.

data class DeckOption(val value: String, val label: String, val note: String = "", val cost: String = "")

/** [name]: "Opus 5.5", "" for the agent's own default. [sub]: what its agent says beside the name, the exact id or a sentence. [efforts]: the levels it takes,
 *  "" (auto) first, none when it takes no effort. [speeds]: Normal first, none when it has only that. */
data class DeckModel(val provider: String, val value: String, val name: String, val sub: String, val ok: Boolean = true, val why: String = "",
                     val efforts: List<DeckOption> = emptyList(), val speeds: List<DeckOption> = emptyList()) {
    val key get() = "$provider/$value"
}
/** [listed]: false when the hub (an older one) lists another agent's models only when asked for that agent. */
data class DeckAgent(val id: String, val ok: Boolean = true, val why: String = "", val update: String = "", val models: List<DeckModel> = emptyList(), val listed: Boolean = true)
/** A model with its effort and speed, the approvals and the account. */
data class DeckPick(val provider: String = "", val model: String = "", val effort: String = "", val speed: String = "", val runtime: String = "", val account: String = "") {
    val key get() = "$provider/$model"
}
/** A row that is no model: an approval level, an account, a usage window to read. */
data class DeckRow(val label: String, val value: String, val note: String, val why: String, val on: Boolean, val ok: Boolean)

data class ModelDeck(val agents: List<DeckAgent>, val now: DeckPick, val stars: List<DeckModel>?, val approvals: List<DeckRow>, val accounts: List<DeckRow>, val usage: List<DeckRow>) {
    fun agent(id: String) = agents.firstOrNull { it.id == id }
    fun model(p: DeckPick) = agent(p.provider)?.models?.firstOrNull { it.value == p.model } ?: stars?.firstOrNull { it.key == p.key }
    fun starred(m: DeckModel) = stars?.any { it.key == m.key } == true

    /** A draft as it would be set: an effort or a speed its model does not take is the model's own, and the account is the one the thread's agent has.
     *  The draft keeps what was asked, so going through a model without "high" and back loses nothing. */
    fun settled(p: DeckPick): DeckPick {
        val m = model(p)
        return p.copy(effort = if (m != null && m.efforts.none { it.value == p.effort }) "" else p.effort, speed = if (m != null && m.speeds.none { it.value == p.speed }) "" else p.speed,
            account = if (p.provider != now.provider) "" else p.account)
    }
    fun changed(p: DeckPick) = settled(p) != settled(now)

    /** An older hub's answer for one agent, asked for by name, put into what is listed. */
    fun adding(id: String, other: ModelDeck): ModelDeck { val a = other.agent(id) ?: return this; return copy(agents = agents.map { if (it.id == id) it.copy(models = a.models, listed = true) else it }) }
    /** A star put on or taken off, before the hub's own list is back. */
    fun starring(m: DeckModel, on: Boolean) = copy(stars = stars?.filter { it.key != m.key }?.let { if (on) it + m else it })

    /** What the hub is asked for when it takes all of it at once. */
    fun request(to: DeckPick): Map<String, String> {
        val t = settled(to)
        return linkedMapOf("provider" to t.provider, "model" to t.model, "effort" to t.effort, "speed" to t.speed).also { if (t.runtime != now.runtime) it["runtime"] = t.runtime }
    }
    /** The same for an older hub, in the order that never leaves the thread on an agent with another one's model: agent and model in one, then the rest. */
    fun steps(to: DeckPick): List<Pair<String, String>> {
        val t = settled(to); val n = settled(now); val moved = t.provider != n.provider
        return buildList {
            if (t.key != n.key) add("switch" to t.model)
            if (t.effort != n.effort || moved) add("effort" to t.effort)
            if (t.speed != n.speed || moved) add("speed" to t.speed)
            if (t.runtime != n.runtime) add("runtime" to t.runtime)
        }
    }
    /** A new thread's choice with a draft set: what was not touched stays the hub's to settle. */
    fun choice(was: DNewThreadChoice, to: DeckPick): DNewThreadChoice {
        val n = settled(now); val t = settled(to); val other = t.key != n.key
        return was.copy(provider = if (other) t.provider else was.provider, model = if (other) t.model else was.model, effort = if (other || t.effort != n.effort) t.effort else was.effort,
            speed = if (other || t.speed != n.speed) t.speed else was.speed, runtime = if (t.runtime != n.runtime) t.runtime else was.runtime)
    }
}

private fun JSONArray?.objects(): List<JSONObject> = this?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) } } ?: emptyList()
private fun JSONObject.word(k: String) = if (isNull(k)) "" else optString(k)
private fun option(o: JSONObject) = DeckOption(o.word("value"), o.word("label").ifEmpty { o.word("value") }, o.word("note"), o.word("cost"))
private fun JSONArray?.options() = objects().map(::option)

/** "Opus 5.5 · claude-opus-5-5" is a name and what goes with it; a model without a name of its own goes by its id. */
private fun named(value: String, words: String): Pair<String, String> {
    if (value.isEmpty()) return "" to if (words == "default") "" else words
    val parts = words.split(" · ").map { it.trim() }.filter { it.isNotEmpty() }
    val first = parts.firstOrNull() ?: return value to ""
    val rest = if (parts.size > 1) parts.drop(1).joinToString(" · ") else value
    return first to if (rest == first) "" else rest
}

fun parseDeck(picker: JSONObject): ModelDeck {
    val sections = picker.optJSONArray("sections").objects()
    fun rows(action: String) = sections.firstOrNull { it.word("action") == action }?.optJSONArray("choices").objects()
    fun on(rows: List<JSONObject>) = rows.firstOrNull { it.optBoolean("on") }?.word("value") ?: ""
    fun read(action: String) = rows(action).map { DeckRow(it.word("label").ifEmpty { it.word("value") }, it.word("value"), it.word("note"), it.word("why"), it.optBoolean("on"), it.optBoolean("ok", true)) }
    val others = picker.optJSONObject("agents"); val providers = rows("provider"); val models = rows("model"); val efforts = rows("effort"); val speeds = rows("speed")
    val at = on(providers)
    val now = DeckPick(at, on(models), on(efforts), on(speeds), on(rows("runtime")), on(rows("account")))
    val ids = providers.map { it.word("value") }.let { p -> p + (others?.keys()?.asSequence()?.filter { it !in p }?.sorted()?.toList() ?: emptyList()) }
    val agents = ids.map { id ->
        val p = providers.firstOrNull { it.word("value") == id }; val a = others?.optJSONObject(id)
        val ok = a?.optBoolean("ok", true) ?: p?.optBoolean("ok", true) ?: true
        val base = a?.optJSONArray("efforts").options()
        fun levels(row: JSONObject?): List<DeckOption> {
            val own = row?.optJSONArray("efforts") ?: return base
            return (0 until own.length()).map { own.optString(it) }.map { v -> base.firstOrNull { it.value == v } ?: DeckOption(v, v) }
        }
        val listed = when {
            // the thread's own agent: the list of its own account, as the sections have it; another agent's as `agents` has it
            id == at && models.isNotEmpty() -> models.map { m ->
                val value = m.word("value"); val label = m.word("label"); val note = m.word("note"); val isOn = m.optBoolean("on")
                val twin = a?.optJSONArray("models").objects().firstOrNull { it.word("value") == value }
                val (name, sub) = named(value, if (value.isEmpty()) note.ifEmpty { twin?.word("note") ?: "" } else if (label != value || note.isEmpty()) label else note)
                DeckModel(id, value, name, sub, m.optBoolean("ok", true) && ok, m.word("why"), if (isOn || a == null) efforts.map(::option) else levels(twin), if (isOn) speeds.map(::option) else twin?.optJSONArray("speeds").options())
            }
            a != null -> a.optJSONArray("models").objects().map { m ->
                val (name, sub) = named(m.word("value"), m.word("note"))
                DeckModel(id, m.word("value"), name, sub, m.optBoolean("ok", true) && ok, m.word("why"), levels(m), m.optJSONArray("speeds").options())
            }
            else -> null
        }
        DeckAgent(id, ok, a?.word("why") ?: p?.word("why") ?: "", a?.word("update") ?: "", listed ?: emptyList(), listed != null || !ok)
    }.let { l -> l.filter { it.ok } + l.filter { !it.ok } }
    val stars = picker.optJSONArray("favorites")?.objects()?.map { s ->
        val ok = s.optBoolean("ok", true); val known = agents.firstOrNull { it.id == s.word("provider") }?.models?.firstOrNull { it.value == s.word("model") }
        if (known != null) { if (ok) known else known.copy(ok = false, why = s.word("why")) }
        else named(s.word("model"), s.word("note").ifEmpty { s.word("label") }).let { (name, sub) -> DeckModel(s.word("provider"), s.word("model"), name, sub, ok, s.word("why")) }
    }
    return ModelDeck(agents, now, stars, read("runtime"), read("account"), read("usage"))
}
