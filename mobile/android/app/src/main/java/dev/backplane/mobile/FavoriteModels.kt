package dev.backplane.mobile

import org.json.JSONObject
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

// The favorite models a long press on the composer's model shows: what the rows say, where the menu stands and what one touch does
// (slide onto a row and let go). The list is the hub's (`thread.picker`'s `favorites`, the setting `models.favorites`, the same on every machine).
// Nothing of Compose here: FavoriteModelsTest runs it on test/mobile/favorite_models_cases.json, which iOS (FavoriteModels.swift) and the web read too.
// Lengths are dp.

/** A starred model as the hub lists it for a thread. */
data class DFavorite(val provider: String, val model: String, val label: String, val note: String, val ok: Boolean, val why: String) {
    val key get() = "$provider/$model"
}
fun parseFavorite(o: JSONObject) = DFavorite(o.optString("provider"), o.optString("model"), o.optString("label"), o.optString("note"), o.optBoolean("ok", true), o.optString("why"))

/** [name]: "Opus 5.5", the first part of the hub's note, else the model's id. [sub]: why it cannot be picked, else its id when another row has the same name.
 *  [on]: the model the thread is on. */
data class FavoriteRow(val provider: String, val model: String, val name: String, val sub: String, val on: Boolean, val ok: Boolean) {
    val key get() = "$provider/$model"
    companion object {
        fun list(favorites: List<DFavorite>, provider: String, model: String): List<FavoriteRow> {
            val names = favorites.map { f -> f.note.split(" · ").first().trim().ifEmpty { f.label.ifEmpty { f.model } } }
            return favorites.mapIndexed { i, f ->
                val twin = names.withIndex().any { it.index != i && it.value == names[i] }
                FavoriteRow(f.provider, f.model, names[i], if (!f.ok) f.why else if (twin) f.model else "", f.provider == provider && f.model == model, f.ok)
            }
        }
    }
}

data class FavoriteBox(val x: Float, val y: Float, val w: Float, val h: Float) {
    val right get() = x + w
    val bottom get() = y + h
    fun has(px: Float, py: Float) = px >= x && px < right && py >= y && py < bottom
}

/** Where the menu stands: over the chip and clear of the finger, whole on the screen; longer than its room, it scrolls.
 *  [above] the chip its first row is the lowest, next to the finger. */
data class FavoritePlace(val frame: FavoriteBox, val above: Boolean, val rows: Int, val row: Float) {
    val scroll get() = max(0f, rows * row + 2 * PAD - frame.h)
    /** Where the scrolling starts: with the first row next to the finger. */
    val start get() = if (above) scroll else 0f
    /** A row's place from the top, and back. */
    fun slot(i: Int) = if (above) rows - 1 - i else i
    fun rowAt(x: Float, y: Float, offset: Float): Int? {
        if (!frame.has(x, y)) return null
        val at = y - frame.y - PAD + offset
        return if (at < 0 || at >= rows * row) null else slot((at / row).toInt())
    }
    /** How fast a finger held there scrolls, in dp a second: up is negative, 0 away from the edges and where nothing is left to show. */
    fun scrolls(x: Float, y: Float, offset: Float): Float {
        if (scroll <= 0 || !frame.has(x, y)) return 0f
        val top = y - frame.y; val low = frame.bottom - y
        return if (top < EDGE && offset > 0) -SPEED * (1 - top / EDGE) else if (low < EDGE && offset < scroll) SPEED * (1 - low / EDGE) else 0f
    }
    companion object {
        const val WIDTH = 260f; const val MARGIN = 8f; const val GAP = 10f; const val PAD = 4f
        /** The half row says that there is more. */
        const val MOST = 8.5f
        /** The strip at the top and bottom where a held finger scrolls. */
        const val EDGE = 26f; const val SPEED = 420f

        /** [box]: what of the window is free of bars; [rows]: how many lines, the empty and the loading one too. */
        fun of(box: FavoriteBox, anchor: FavoriteBox, rows: Int, row: Float): FavoritePlace {
            val n = max(1, rows); val want = min(n.toFloat(), MOST) * row + 2 * PAD
            val over = anchor.y - GAP - (box.y + MARGIN); val under = box.bottom - MARGIN - (anchor.bottom + GAP)
            val above = over >= min(want, 3 * row) || over >= under
            val h = max(row, min(want, if (above) over else under)); val w = min(WIDTH, box.w - 2 * MARGIN)
            val x = max(box.x + MARGIN, min(anchor.x, box.right - MARGIN - w))
            return FavoritePlace(FavoriteBox(x, if (above) anchor.y - GAP - h else anchor.bottom + GAP, w, h), above, n, row)
        }
    }
}

/** One touch: held on the chip until the menu came, then slid and let go. [ok] everywhere: which rows can be picked; empty: no favorites; null: not loaded yet. */
class FavoriteTouch(private val fromX: Float, private val fromY: Float) {
    sealed interface End { data class Pick(val row: Int) : End; data object Full : End; data object Cancel : End; data object Stay : End }
    var moved = false; private set
    var hover: Int? = null; private set
    private var over = false

    /** The finger is there, or the rows moved under it; true when another row is lit now (a tick). */
    fun move(x: Float, y: Float, place: FavoritePlace, ok: List<Boolean>?, offset: Float): Boolean {
        if (hypot(x - fromX, y - fromY) > SLOP) moved = true
        val was = hover
        over = place.frame.has(x, y)
        val at = if (moved) place.rowAt(x, y, offset) else null
        hover = when { ok == null -> null; ok.isEmpty() -> at; else -> at?.takeIf { ok.getOrNull(it) == true } }
        return hover != null && hover != was
    }
    /** What letting go does: always what is lit, never what came under the finger since. */
    fun end(ok: List<Boolean>?): End {
        hover?.let { return if (ok?.isEmpty() == true) End.Full else End.Pick(it) }
        return if (!moved || ok == null && over) End.Stay else End.Cancel
    }
    /** A finger that holds still still trembles this much. */
    companion object { const val SLOP = 10f }
}
