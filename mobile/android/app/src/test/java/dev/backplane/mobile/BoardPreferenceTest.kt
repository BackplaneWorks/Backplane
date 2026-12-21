package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class BoardPreferenceTest {
    private class MemoryStore : BoardPreferenceStore {
        private val map = mutableMapOf<String, String>()
        override fun get(key: String): String? = map[key]
        override fun put(key: String, value: String) {
            map[key] = value
        }
    }

    @Test
    fun persistsPerScopeAndResolvesPrecedence() {
        val store = MemoryStore()
        val root = "main.kicad_pcb"
        val alt = "boards/twin/main.kicad_pcb"
        val renamed = "boards/new/main.kicad_pcb"
        val boards = listOf(root, alt)
        val scope = BoardPreference(hub = "a", project = "b", thread = "c")

        scope.pick(alt, boards, store)
        val reopened = BoardPreference(hub = "a", project = "b", thread = "c")
        val selection = reopened.saved(boards.reversed(), store)
        assertEquals(alt, selection)

        for (other in listOf(
            BoardPreference("other", "b", "c"),
            BoardPreference("a", "other", "c"),
            BoardPreference("a", "b", "other"),
            BoardPreference("", "b", "c"),
            BoardPreference("a", "", "c"),
            BoardPreference("a", "b", ""),
        )) {
            assertEquals("", other.saved(boards, store))
        }

        // Precedence: explicit (file link) > saved (picker) > active (thread history) > default > first
        assertEquals(root, BoardPreference.resolve(boards, explicit = root, saved = selection, active = alt, projectDefault = alt))
        assertEquals(alt, BoardPreference.resolve(boards, explicit = "", saved = selection, active = root, projectDefault = root))
        assertEquals(renamed, BoardPreference.resolve(listOf(root, renamed), explicit = "", saved = selection, active = renamed, projectDefault = root))
        assertEquals(root, BoardPreference.resolve(listOf(renamed, root), explicit = "", saved = selection, active = alt, projectDefault = root))
        assertEquals(renamed, BoardPreference.resolve(listOf(renamed), explicit = "", saved = selection, active = alt, projectDefault = root))
        assertNull(BoardPreference.resolve(emptyList(), explicit = root, saved = selection, active = alt, projectDefault = root))
        assertEquals("", scope.saved(listOf(renamed, root), store))

        // Invalid pick does not overwrite saved value
        scope.pick(root, emptyList(), store)
        assertEquals(alt, scope.saved(boards, store))

        // Explicitly picking project default overrides activeBoard on relaunch
        scope.pick(root, boards, store)
        val savedDefault = reopened.saved(boards, store)
        assertEquals(root, savedDefault)
        assertEquals(root, BoardPreference.resolve(boards, explicit = "", saved = savedDefault, active = alt, projectDefault = root))
    }

    @Test
    fun normalizesRelativePaths() {
        assertEquals("boards/alt/alt.kicad_pcb", BoardPreference.relativePath("/proj/boards/alt/alt.kicad_pcb", "/proj"))
        assertEquals("boards/alt/alt.kicad_pcb", BoardPreference.relativePath("/proj/boards/alt/alt.kicad_pcb", "/proj/"))
        assertEquals("boards/alt/alt.kicad_pcb", BoardPreference.relativePath("C:\\proj\\boards\\alt\\alt.kicad_pcb", "C:\\proj"))
        assertEquals("boards/alt/alt.kicad_pcb", BoardPreference.relativePath("boards/alt/alt.kicad_pcb", "/proj"))
        assertEquals("", BoardPreference.relativePath("", "/proj"))
    }
}
