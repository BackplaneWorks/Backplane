package dev.backplane.mobile

import org.json.JSONObject

/** What a paired hub is called on this phone. A hub is paired by its address (`host:port`), and until it has answered that is all the phone
 *  knows of it; its hello carries the machine's own name (docs/PHONE-DATA.md, First frame: `name`), which the phone keeps by the hub's key
 *  and says from then on: in the top bar, in the menu of its other hubs and in Settings. A Cloud Hub's name comes from the organization's
 *  list and wins. Pure: HubNamesTest. */
object HubNames {
    /** A hub's name as it may be drawn: one line, no control characters, at most 80; "" for none. */
    fun clean(name: String?): String = (name ?: "").filter { !it.isISOControl() && it != ' ' && it != ' ' }.trim().take(80)
    /** The title of the hub [key]: the organization's name for it, else the name its hello gave, else its address. */
    fun title(key: String, enterprise: String?, names: Map<String, String>): String =
        enterprise?.takeIf { it.isNotBlank() } ?: names[key]?.takeIf { it.isNotBlank() } ?: key
    /** [names] after hub [key] said its [name] in its hello: kept under the key; a hello with no name leaves what was known. */
    fun heard(names: Map<String, String>, key: String?, name: String?): Map<String, String> {
        val n = clean(name); if (key.isNullOrEmpty() || n.isEmpty() || names[key] == n) return names
        return names + (key to n)
    }
    /** [names] without the hubs that are no longer paired. */
    fun kept(names: Map<String, String>, keys: Collection<String>): Map<String, String> = names.filterKeys { it in keys }
    fun encode(names: Map<String, String>): String = JSONObject(names as Map<*, *>).toString()
    fun decode(text: String?): Map<String, String> {
        val o = text?.let { runCatching { JSONObject(it) }.getOrNull() } ?: return emptyMap()
        val out = LinkedHashMap<String, String>()
        o.keys().forEach { k -> clean(o.optString(k)).takeIf { it.isNotEmpty() }?.let { out[k] = it } }
        return out
    }
}
