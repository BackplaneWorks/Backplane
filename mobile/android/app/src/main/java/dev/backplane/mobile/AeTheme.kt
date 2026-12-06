package dev.backplane.mobile

/**
 * American Embedded Dark & Light KiCad color themes for Android 2D viewers.
 * Exact RGB values derived from `assets/kicad/colors/american-embedded-{dark,light}.json`
 * and verified against the vendored JSONs by `bp_kicad_core::ae_theme::tests::cross_client_tables_match_vendored_jsons`.
 */
object AeTheme {
    const val DARK_BOARD_BG: Int = 0x1e1e1e
    const val DARK_SCH_BG: Int = 0x1e1e1e
    const val LIGHT_BOARD_BG: Int = 0xf5f5f5
    const val LIGHT_SCH_BG: Int = 0xf5f5f5

    /** Board layers 0..=24 (`board::LAYERS`) in American Embedded Dark. */
    val darkBoard: IntArray = intArrayOf(
        0x96a0aa, 0x8fbcbb, 0x8fbcbb, 0x8fbcbb, 0x7eb8da,
        0x7eb8da, 0xb48cb4, 0xc88cc8, 0x8cc8c8, 0xa0c8c8,
        0xd4a574, 0x8fbcbb, 0xe07a5f, 0x8fbcbb, 0xe07a5f,
        0xdca08c, 0xdcdcdc, 0xc8c8c8, 0xdcb4aa, 0xc8c8c8,
        0xd4a574, 0xe07a5f, 0xc9a57c, 0xc8c8c8, 0x1e1e1e,
    )

    /** Board layers 0..=24 (`board::LAYERS`) in American Embedded Light. */
    val lightBoard: IntArray = intArrayOf(
        0x505a64, 0x3d7a7a, 0x3d7a7a, 0x002868, 0x002868,
        0x002868, 0x785078, 0x8c508c, 0x287878, 0x3c7878,
        0x8b6914, 0x3d7a7a, 0xbf0a30, 0x3d7a7a, 0xbf0a30,
        0xb45050, 0x282828, 0x3c3c3c, 0xa06464, 0x3c3c3c,
        0x8b6914, 0xbf0a30, 0x8b6914, 0x3c3c3c, 0xf5f5f5,
    )

    /** Schematic layers 0..=23 (`schematic.rs`) in American Embedded Dark. */
    val darkSch: IntArray = intArrayOf(
        0xc9a57c, 0x3c4146, 0x323237, 0x8fbcbb, 0xd4a574,
        0xd4a574, 0xe07a5f, 0xe07a5f, 0xc8c8c8, 0xe07a5f,
        0xc8c8c8, 0x8fbcbb, 0x7eb8da, 0x7eb8da, 0x8fbcbb,
        0x99e1ff, 0x8fbcbb, 0xc8c8c8, 0x7eb8da, 0xd4a574,
        0x7eb8da, 0xd4a574, 0xd4a574, 0xdc090d,
    )

    /** Schematic layers 0..=23 (`schematic.rs`) in American Embedded Light. */
    val lightSch: IntArray = intArrayOf(
        0x8b6914, 0xe1e4e8, 0xebebe6, 0x3d7a7a, 0x8b6914,
        0x8b6914, 0xbf0a30, 0xbf0a30, 0x282828, 0xbf0a30,
        0x282828, 0x3d7a7a, 0x002868, 0x002868, 0x3d7a7a,
        0xbf0a30, 0x3d7a7a, 0x282828, 0x002868, 0x8b6914,
        0x002868, 0x8b6914, 0x8b6914, 0xdc090d,
    )

    fun isSchematic(frameKey: String): Boolean {
        val kind = frameKey.substringBefore('|').toIntOrNull() ?: 0
        return (kind and 7) == 1
    }

    fun background(light: Boolean, frameKey: String): Int {
        val sch = isSchematic(frameKey)
        return if (light) {
            if (sch) LIGHT_SCH_BG else LIGHT_BOARD_BG
        } else {
            if (sch) DARK_SCH_BG else DARK_BOARD_BG
        }
    }

    fun look(light: Boolean, frameKey: String): IntArray {
        val sch = isSchematic(frameKey)
        return if (light) {
            if (sch) lightSch else lightBoard
        } else {
            if (sch) darkSch else darkBoard
        }
    }
}
