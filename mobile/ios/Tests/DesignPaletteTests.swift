import Foundation

var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") { if cond { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }

for dark in [false, true] {
    for strong in [false, true] {
        let look = (dark ? "dark" : "light") + (strong ? " strong" : ""), least = strong ? 7.0 : 4.5
        for (name, tone) in KitPalette.texts {
            for (i, surface) in KitPalette.surfaces.enumerated() {
                let c = KitPalette.contrast(tone.value(dark: dark, strong: strong), surface.value(dark: dark, strong: strong))
                check(c >= least, "\(name) on surface \(i), \(look)", c)
            }
        }
        let raised = KitPalette.raised.value(dark: dark, strong: strong), well = KitPalette.well.value(dark: dark, strong: strong)
        let onRaised = KitPalette.contrast(KitPalette.ink.value(dark: dark, strong: strong), raised)
        check(onRaised >= 7, "the chosen word on its pill, \(look)", onRaised)
        check(KitPalette.contrast(raised, 0) > KitPalette.contrast(well, 0), "the pill is lighter than what it stands on, \(look)")
        for (name, text, fill) in KitPalette.fills {
            let c = KitPalette.contrast(text.value(dark: dark, strong: strong), fill.value(dark: dark, strong: strong))
            check(c >= least, "text on the \(name) fill, \(look)", c)
        }
    }
}
check(abs(KitPalette.contrast(0x000000, 0xffffff) - 21) < 0.001, "black on white is 21")
check(KitPalette.contrast(0x72777f, 0xe8e7e2) < 4.5, "the old faint on the old raised colour fails, so this test can fail")

print("design palette: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
