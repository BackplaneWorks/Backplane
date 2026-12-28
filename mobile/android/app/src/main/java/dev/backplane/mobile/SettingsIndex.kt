package dev.backplane.mobile

import androidx.compose.runtime.Composable
import org.json.JSONObject

@Composable
internal fun SettingsSection(title: String, upper: Boolean = false) {
    DMono(if (upper) title.uppercase() else title, dfaint)
}

object SettingsNav {
    /** A page's rows split into the plain ones and the ones marked `adv` (or named in [extra]), each in page order. */
    fun split(rows: List<JSONObject>, extra: Set<String> = emptySet()): Pair<List<JSONObject>, List<JSONObject>> =
        rows.partition { !(it.optBoolean("adv") || it.optString("label") in extra) }

    /** Debug builds only: `adb shell setprop debug.bp.adv "Label|Label"` marks those rows as adv, to see the fold before the hub sends the mark. */
    val debugAdv: Set<String> by lazy {
        if (!BuildConfig.DEBUG) emptySet() else runCatching {
            Runtime.getRuntime().exec(arrayOf("getprop", "debug.bp.adv")).inputStream.bufferedReader().use { it.readText() }
        }.getOrDefault("").split('|').map { it.trim() }.filter { it.isNotEmpty() }.toSet()
    }
}
