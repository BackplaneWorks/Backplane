import Foundation

/// American Embedded Dark & Light KiCad color themes for iOS 2D viewers.
/// Exact RGB values derived from `assets/kicad/colors/american-embedded-{dark,light}.json`
/// and verified against the vendored JSONs by `bp_kicad_core::ae_theme::tests::cross_client_tables_match_vendored_jsons`.
enum AeTheme {
    static let darkBoardBg: UInt32 = 0x1e1e1e
    static let darkSchBg: UInt32 = 0x1e1e1e
    static let lightBoardBg: UInt32 = 0xf5f5f5
    static let lightSchBg: UInt32 = 0xf5f5f5

    /// Board layers 0..=24 (`board::LAYERS`) in American Embedded Dark.
    static let darkBoard: [UInt32] = [
        0x96a0aa, 0x8fbcbb, 0x8fbcbb, 0x8fbcbb, 0x7eb8da,
        0x7eb8da, 0xb48cb4, 0xc88cc8, 0x8cc8c8, 0xa0c8c8,
        0xd4a574, 0x8fbcbb, 0xe07a5f, 0x8fbcbb, 0xe07a5f,
        0xdca08c, 0xdcdcdc, 0xc8c8c8, 0xdcb4aa, 0xc8c8c8,
        0xd4a574, 0xe07a5f, 0xc9a57c, 0xc8c8c8, 0x1e1e1e,
    ]

    /// Board layers 0..=24 (`board::LAYERS`) in American Embedded Light.
    static let lightBoard: [UInt32] = [
        0x505a64, 0x3d7a7a, 0x3d7a7a, 0x002868, 0x002868,
        0x002868, 0x785078, 0x8c508c, 0x287878, 0x3c7878,
        0x8b6914, 0x3d7a7a, 0xbf0a30, 0x3d7a7a, 0xbf0a30,
        0xb45050, 0x282828, 0x3c3c3c, 0xa06464, 0x3c3c3c,
        0x8b6914, 0xbf0a30, 0x8b6914, 0x3c3c3c, 0xf5f5f5,
    ]

    /// Schematic layers 0..=23 (`schematic.rs`) in American Embedded Dark.
    static let darkSch: [UInt32] = [
        0xc9a57c, 0x3c4146, 0x323237, 0x8fbcbb, 0xd4a574,
        0xd4a574, 0xe07a5f, 0xe07a5f, 0xc8c8c8, 0xe07a5f,
        0xc8c8c8, 0x8fbcbb, 0x7eb8da, 0x7eb8da, 0x8fbcbb,
        0x99e1ff, 0x8fbcbb, 0xc8c8c8, 0x7eb8da, 0xd4a574,
        0x7eb8da, 0xd4a574, 0xd4a574, 0xdc090d,
    ]

    /// Schematic layers 0..=23 (`schematic.rs`) in American Embedded Light.
    static let lightSch: [UInt32] = [
        0x8b6914, 0xe1e4e8, 0xebebe6, 0x3d7a7a, 0x8b6914,
        0x8b6914, 0xbf0a30, 0xbf0a30, 0x282828, 0xbf0a30,
        0x282828, 0x3d7a7a, 0x002868, 0x002868, 0x3d7a7a,
        0xbf0a30, 0x3d7a7a, 0x282828, 0x002868, 0x8b6914,
        0x002868, 0x8b6914, 0x8b6914, 0xdc090d,
    ]

    static func background(light: Bool, open: String) -> UInt32 {
        let isSch = open == "schematic" || open == "sch"
        if light { return isSch ? lightSchBg : lightBoardBg }
        return isSch ? darkSchBg : darkBoardBg
    }

    static func look(light: Bool, open: String) -> [UInt32] {
        let isSch = open == "schematic" || open == "sch"
        if light { return isSch ? lightSch : lightBoard }
        return isSch ? darkSch : darkBoard
    }
}
