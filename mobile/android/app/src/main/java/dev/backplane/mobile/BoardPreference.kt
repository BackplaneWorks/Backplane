package dev.backplane.mobile

import android.content.SharedPreferences
import org.json.JSONArray
import java.nio.charset.StandardCharsets
import java.util.Base64

internal interface BoardPreferenceStore {
    fun get(key: String): String?
    fun put(key: String, value: String)
}

internal class SharedPrefsBoardStore(private val prefs: SharedPreferences) : BoardPreferenceStore {
    override fun get(key: String): String? = prefs.getString(key, null)
    override fun put(key: String, value: String) {
        prefs.edit().putString(key, value).apply()
    }
}

/** Only an explicit picker choice changes the preference. File links are temporary. */
internal data class BoardPreference(val hub: String, val project: String, val thread: String) {
    private val key: String? = run {
        if (hub.isEmpty() || project.isEmpty() || thread.isEmpty()) return@run null
        val json = JSONArray().put(hub).put(project).put(thread).toString()
        "viewer.board.v1." + Base64.getEncoder().encodeToString(json.toByteArray(StandardCharsets.UTF_8))
    }

    fun pick(value: String, available: List<String>, store: BoardPreferenceStore) {
        val k = key ?: return
        if (value.isEmpty() || value !in available) return
        store.put(k, value)
    }

    fun saved(available: List<String>, store: BoardPreferenceStore): String {
        val k = key ?: return ""
        val pick = store.get(k) ?: return ""
        return if (pick in available) pick else ""
    }

    companion object {
        fun resolve(
            choices: List<String>,
            explicit: String,
            saved: String,
            active: String,
            projectDefault: String,
        ): String? =
            listOf(explicit, saved, active, projectDefault).firstOrNull { it.isNotEmpty() && it in choices }
                ?: choices.firstOrNull()

        fun relativePath(file: String, root: String): String {
            if (file.isEmpty()) return ""
            val path = file.replace('\\', '/')
            val cleanRoot = root.replace('\\', '/').trimEnd('/')
            val prefix = if (cleanRoot.isEmpty()) "" else "$cleanRoot/"
            return if (prefix.isNotEmpty() && path.startsWith(prefix)) path.removePrefix(prefix) else path
        }
    }
}
