//! Linux text: the shape plans kept from word to word, and the words kept from line to line (vendor/cosmic-text/PATCH.md), draw what a plan
//! built for each word and each word shaped anew drew.
#[cfg(test)]
mod tests {
    use cosmic_text::{Attrs, AttrsList, Family, FeatureTag, FontFeatures, FontSystem, ShapeLine, Shaping, Style, Weight, Wrap, fontdb};

    const FONTS: &[&[u8]] = &[
        include_bytes!("../../../assets/fonts/jetbrains-mono/JetBrainsMono-Regular.ttf"),
        include_bytes!("../../../assets/fonts/jetbrains-mono/JetBrainsMono-Bold.ttf"),
        include_bytes!("../../../assets/fonts/noto-sans-cjk-jp/NotoSansCJKjp-Regular.subset.otf"),
        include_bytes!("../../../test/fixtures/fonts/NotoSans-Italic.subset.ttf"),
        include_bytes!("../../../test/fixtures/fonts/NotoNaskhArabic-Regular.subset.ttf"),
        include_bytes!("../../../test/fixtures/fonts/NotoSansDevanagari-Regular.subset.ttf"),
        include_bytes!("../../../test/fixtures/fonts/NotoColorEmoji.subset.ttf"),
    ];
    /// Added after everything was drawn once: Hebrew has no font until then.
    const LATE: &[u8] = include_bytes!("../../../test/fixtures/fonts/NotoSansHebrew-Regular.subset.ttf");
    const TEXTS: &[&str] = &[
        "fn a(b: &str) -> bool { b != \"x\" && b <= \"y\" } // www ==> 0xFF",
        "\t(1)\t[2]\t<3>\t\"4\" 5-6 7/8",
        "office fi ffl AVATo e\u{301}a\u{308} na\u{ef}ve",
        "(12) <34> [56] \"78\"",
        "שלום (12) <34> [56] \"78\" עולם",
        "see (שלום) \"עולם\" 12:30 [ab] ok",
        "בְּרֵאשִׁית abc (x) 3-4",
        "السلام (12) <34> [56] \"78\" عليكم",
        "see (مرحبا) \"لا\" ١٢٣ مُحَمَّد [ab] ok",
        "शब्द क्षत्रिय (हिन्दी) र्क १२३",
        "日本語 (12) テスト「括弧」abc 漢字",
        "한국어 \u{1112}\u{119e}\u{11ab}",
        "👩\u{200d}👩\u{200d}👧 🇩🇪 👍🏽 ❤\u{fe0f} ❤\u{fe0e} 👍 ok",
        "none \u{10fffe} (x) \u{10fffd}",
    ];

    fn system(fonts: &[&'static [u8]], limit: Option<usize>) -> FontSystem {
        let mut db = fontdb::Database::new();
        for f in fonts { db.load_font_data(f.to_vec()); }
        let mut fs = FontSystem::new_with_locale_and_db("en-US".into(), db);
        if let Some(n) = limit { fs.set_shape_plan_limit(n); }
        fs.set_shaped_words_limit(0); // (these are about plans: every word is shaped)
        fs
    }
    /// Every text in every style the window asks for.
    fn cases() -> Vec<(&'static str, usize)> { TEXTS.iter().flat_map(|t| (0..5).map(move |s| (*t, s))).collect() }
    /// Font, glyph, place and index of each glyph.
    fn draw(fs: &mut FontSystem, (text, style): (&str, usize)) -> Vec<(fontdb::ID, u16, [u32; 5], usize, usize)> {
        let mut no_ligatures = FontFeatures::new();
        no_ligatures.disable(FeatureTag::CONTEXTUAL_ALTERNATES);
        let mono = Attrs::new().family(Family::Name("JetBrains Mono"));
        let attrs = match style {
            0 => mono,
            1 => mono.font_features(no_ligatures),
            2 => mono.weight(Weight::BOLD),
            3 => Attrs::new().family(Family::Name("Noto Sans")).style(Style::Italic),
            _ => Attrs::new().family(Family::Name("Noto Sans CJK JP")),
        };
        let line = ShapeLine::new(fs, text, &AttrsList::new(&attrs), Shaping::Advanced, 4);
        line.layout(14., None, Wrap::None, None, None).iter().flat_map(|l| &l.glyphs)
            .map(|g| (g.font_id, g.glyph_id, [g.x, g.y, g.w, g.x_offset, g.y_offset].map(f32::to_bits), g.start, g.end)).collect()
    }

    #[test]
    fn a_kept_plan_draws_what_a_new_one_draws() {
        let mut orders = [cases(), cases(), cases()];
        orders[1].reverse();
        orders[2].sort_by_key(|(t, s)| (*s, t.len() % 7));
        for order in orders {
            // 0: a plan for every word, as upstream; 2: plans come and go all the time
            let mut each = system(FONTS, Some(0));
            let (mut kept, mut few) = (system(FONTS, None), system(FONTS, Some(2)));
            for late in [false, true] {
                if late { for fs in [&mut each, &mut kept, &mut few] { fs.db_mut().load_font_data(LATE.to_vec()); } }
                for _ in 0..2 {
                    for c in &order {
                        let want = draw(&mut each, *c);
                        assert_eq!(draw(&mut kept, *c), want, "{c:?}, Hebrew font {late}");
                        assert_eq!(draw(&mut few, *c), want, "{c:?}, Hebrew font {late}, two plans kept");
                    }
                }
            }
        }
    }

    /// The texts above do tell directions, features and late fonts apart: the same characters come out as other glyphs.
    #[test]
    fn the_same_characters_differ_by_direction_feature_and_font() {
        let mut fs = system(FONTS, None);
        let glyph = |fs: &mut FontSystem, text: &str, style, c: char| {
            let at = text.find(c).unwrap();
            draw(fs, (text, style)).into_iter().find(|g| g.3 == at).map(|g| (g.0, g.1)).unwrap()
        };
        assert_ne!(glyph(&mut fs, "a (b) c", 0, '('), glyph(&mut fs, "عليكم (لا) عليكم", 0, '('));
        assert_ne!(glyph(&mut fs, "a == b", 0, '='), glyph(&mut fs, "a == b", 1, '='));
        let before = glyph(&mut fs, "שלום", 0, 'ל');
        fs.db_mut().load_font_data(LATE.to_vec());
        let after = glyph(&mut fs, "שלום", 0, 'ל');
        assert!(before.1 == 0 && after.1 != 0, "a font added later is used: {before:?} {after:?}");
    }

    #[test]
    fn a_text_drawn_again_builds_no_shape_plan() {
        let code = "fn check(v: u32, r: f64) -> f64 { (v as f64) / (r + 1.0) }";
        let built = |limit| {
            let mut fs = system(FONTS, limit);
            [code, code, "let other = words(not, seen, before);"].map(|t| { draw(&mut fs, (t, 1)); fs.shape_plans_built() })
        };
        // one font and one direction: a plan for words with letters, one for signs and spaces alone
        assert_eq!(built(None), [2, 2, 2]);
        // nothing kept, as upstream: a plan for every word and space, every time
        let each = built(Some(0));
        assert!(each[0] > 20 && each[1] == 2 * each[0], "{each:?}");
    }

    /// A line's words, in this many bytes a generation.
    fn words(bytes: usize) -> FontSystem { let mut fs = system(FONTS, None); fs.set_shaped_words_limit(bytes); fs }
    struct Dice(u64);
    impl Dice {
        fn roll(&mut self, n: usize) -> usize { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 11) as usize % n.max(1) }
        fn place(&mut self, s: &str) -> usize { let mut i = self.roll(s.len() + 1); while !s.is_char_boundary(i) { i -= 1 } i }
    }
    /// A line as gpui asks for it (one style, or a second one over a part), and all there is to know of it: every glyph with its font, place, size and
    /// style, before and after the layout, and where a caret stands at every character.
    fn all_of(fs: &mut FontSystem, line: &str, font: usize, part: Option<(std::ops::Range<usize>, usize)>) -> (String, String, Vec<u32>) {
        let mut no_ligatures = FontFeatures::new(); no_ligatures.disable(FeatureTag::CONTEXTUAL_ALTERNATES);
        let attrs = |f: usize| match f { 0 => Attrs::new().family(Family::Name("JetBrains Mono")).metadata(1), 1 => Attrs::new().family(Family::Name("JetBrains Mono")).metadata(2).font_features(no_ligatures.clone()),
            2 => Attrs::new().family(Family::Name("JetBrains Mono")).metadata(3).weight(Weight::BOLD), 3 => Attrs::new().family(Family::Name("JetBrains Mono")).metadata(4), _ => Attrs::new().family(Family::Name("Noto Sans CJK JP")).metadata(5) };
        let mut list = AttrsList::new(&Attrs::new()); list.add_span(0..line.len(), &attrs(font));
        if let Some((r, f)) = part { list.add_span(r, &attrs(f)); }
        let shaped = ShapeLine::new(fs, line, &list, Shaping::Advanced, 4); let laid = shaped.layout(13., None, Wrap::None, None, None);
        let glyphs: Vec<_> = laid.iter().flat_map(|l| &l.glyphs).collect(); let end = glyphs.iter().map(|g| g.x + g.w).fold(0f32, f32::max);
        let carets = line.char_indices().map(|(i, _)| i).chain([line.len()]).map(|i| glyphs.iter().find(|g| g.start >= i).map_or(end, |g| g.x).to_bits()).collect();
        (format!("{shaped:?}"), format!("{laid:?}"), carets)
    }
    const TYPED: &[&str] = &["x", "e", " ", " ", ".", "\t", "->", "!=", "(", "\u{301}", "ש", "לום ", "لا", "日", "本語 ", "👍", "🏽", "\u{200d}", "👩", "🇩🇪", "१", "\u{a0}", "R12/3-4 ", "net_7 ", "\n"];

    /// Typing, deleting, pasting, undo, redo, a selection replaced and an input method's composition, over every script: a word kept from before
    /// is the word shaped anew, to the last bit of every place.
    #[test]
    fn a_kept_word_is_the_word_shaped_again() {
        let (mut anew, mut kept, mut few) = (words(0), words(2 << 20), words(3000));
        for seed in 1..=6u64 {
            let mut d = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut ed = crate::screens::edit::Editor::new(&(0..3).map(|_| TEXTS[d.roll(TEXTS.len())].repeat(1 + d.roll(4))).collect::<Vec<_>>().join("\n"));
            for step in 0..60 {
                match d.roll(16) {
                    0..=5 => ed.insert(TYPED[d.roll(TYPED.len())]),
                    6 => { let at = d.place(ed.text()); ed.place(at, false); }
                    7 => { let (a, b) = (d.place(ed.text()), d.place(ed.text())); ed.set_selection(a..b); }
                    8 => ed.backspace(d.roll(2) == 0),
                    9 => ed.delete(d.roll(2) == 0),
                    10 | 11 => { ed.undo(); }
                    12 => { ed.redo(); }
                    13 => ed.ime(None, ["に", "にほ", "日本", "e\u{301}"][d.roll(4)], d.roll(3) > 0, None),
                    14 => ed.insert(TEXTS[d.roll(TEXTS.len())]),
                    _ => ed.insert(&"a_word_without_any_space/".repeat(1 + d.roll(20))), // also longer than a word that is kept
                }
                if seed == 4 && step == 30 { for fs in [&mut anew, &mut kept, &mut few] { fs.db_mut().load_font_data(LATE.to_vec()); } }
                let font = if d.roll(4) == 0 { d.roll(5) } else { 0 };
                for line in ed.text().split('\n').filter(|l| !l.is_empty()) {
                    let part = (d.roll(3) == 0).then(|| { let (a, b) = (d.place(line), d.place(line)); (a.min(b)..a.max(b), d.roll(5)) });
                    let want = all_of(&mut anew, line, font, part.clone());
                    assert_eq!(all_of(&mut kept, line, font, part.clone()), want, "seed {seed}, step {step}: {line:?} {part:?}");
                    assert_eq!(all_of(&mut few, line, font, part.clone()), want, "seed {seed}, step {step}, few kept: {line:?} {part:?}");
                }
            }
        }
        let (all, new) = (anew.words_shaped(), kept.words_shaped());
        assert!(new * 5 < all, "most words were found again: {new} shaped of {all}");
    }

    #[test]
    fn a_letter_in_a_long_line_shapes_one_word() {
        // no two words the same, as in a pasted netlist
        let line = |n: usize| (0..n).map(|i| format!("net_{i:05} ")).collect::<String>();
        let mut fs = words(2 << 20); let mut text = line(4000);
        let mut drawn = |fs: &mut FontSystem, t: &str| { let was = fs.words_shaped(); all_of(fs, t, 0, None); fs.words_shaped() - was };
        assert!(drawn(&mut fs, &text) > 4000);
        for _ in 0..3 { text.push('x'); assert_eq!(drawn(&mut fs, &text), 1); }
        text.insert_str(20_004, "y"); assert_eq!(drawn(&mut fs, &text), 1);
        fs.db_mut(); assert!(drawn(&mut fs, &text) > 4000, "other fonts: every word again");
        // much more than is kept: what is held stays bounded, and every word is shaped each time as before
        let mut small = words(3000); drawn(&mut small, &text); assert!(drawn(&mut small, &text) > 4000);
    }
}
