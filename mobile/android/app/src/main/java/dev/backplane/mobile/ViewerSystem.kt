package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject

/** A board of a multi-board system. The hub decides what is missing, what lies outside the project's folder and what can be opened. */
data class SystemBoard(
    val title: String,
    val path: String,
    /** Its path from the project's folder; "" when it cannot be opened from here. */
    val rel: String = "",
    val placed: Int = 0,
    val missing: Boolean = false,
    val outside: Boolean = false,
) {
    val opens: Boolean get() = !missing && !outside && rel.isNotEmpty()
    /** Its row's test tag: two systems can have the same board. */
    fun rowTag(system: Int): String = "system.$system.board.$path"
    val name: String get() = if (placed > 1) "$title ×$placed" else title
}

/** A project's multi-board schematic with its 3D assembly, or one of the two alone (host kicad/system.rs, `viewer.files`' `systems`). */
data class BoardSystem(
    val title: String,
    val sch: String = "",
    val asm: String = "",
    val asmMissing: Boolean = false,
    /** The assembly's path from the project's folder; "" when it cannot be opened from here. */
    val asmRel: String = "",
    /** Files that could not be read, each with the hub's code for why. */
    val unread: List<Pair<String, String>> = emptyList(),
    val boards: List<SystemBoard> = emptyList(),
) {
    val paths: String get() = listOf(sch, asm).filter { it.isNotEmpty() }.joinToString(" · ")
}

/** The System tab's list (mirrors iOS `ViewerSystem.swift` and web `system-pane.ts`). */
object ViewerSystem {
    private fun rows(arr: JSONArray?): List<JSONObject> = if (arr == null) emptyList() else (0 until arr.length()).mapNotNull { arr.optJSONObject(it) }

    /** A hub from before the systems sends none. */
    fun parse(arr: JSONArray?): List<BoardSystem> = rows(arr).map { s ->
        BoardSystem(
            title = s.optString("title"),
            sch = s.optString("sch"),
            asm = s.optString("asm"),
            asmMissing = s.optBoolean("asm_missing", false),
            asmRel = s.optString("asm_rel"),
            unread = rows(s.optJSONArray("unread")).map { it.optString("file") to it.optString("why") },
            boards = rows(s.optJSONArray("boards")).map {
                SystemBoard(it.optString("title"), it.optString("path"), it.optString("rel"), it.optInt("placed", 0), it.optBoolean("missing", false), it.optBoolean("outside", false))
            },
        )
    }

    /** What is wrong with a system, a line each. The boards say it in their own rows. */
    fun troubles(s: BoardSystem): List<String> = s.unread.map { (file, why) ->
        Msg.gpui_c_system_unread(file, when (why) { "cut" -> Msg.gpui_c_system_cut; "other" -> Msg.gpui_c_system_other; else -> Msg.gpui_c_system_closed })
    } + if (s.asmMissing) listOf(Msg.gpui_c_system_asm_missing(s.asm)) else emptyList()

    /** What a board's row says at its end; "" for one that opens. */
    fun note(b: SystemBoard): String = if (b.missing) Msg.gpui_c_system_missing else if (b.outside) Msg.gpui_c_system_outside else ""
}
