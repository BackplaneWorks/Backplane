//! Linux text: the shape plans kept from word to word (vendor/cosmic-text/PATCH.md) draw what a plan built for each word drew.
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
}
