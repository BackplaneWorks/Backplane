//! A text box's rows: each line of its text shaped and wrapped, with its place. Shaping is the cost of a box, so what was shaped is kept:
//! nothing is done while text, width, font and colours stay the same (a blink, the wheel, an arrow key), an edit shapes the lines it
//! changed and moves the others, and a new width or new colours keep the glyphs. The result is always what shaping it all again gives.
use super::composer::{chip_runs, line_pills, line_rooms, runs_for, Chips};
use crate::streamer::Masker;
use gpui::{px, Pixels, Point, SharedString, TextRun, WindowTextSystem, WrappedLine};
use std::{collections::HashMap, ops::Range, rc::Rc, sync::Arc};

/// One logical line, shaped on its own so an empty line (and a trailing newline) is a row too.
pub(super) struct Row { offsets: Vec<(usize, usize)>, pub start: usize, pub len: usize, pub top: Pixels, pub line: Option<Rc<WrappedLine>>,
    /** the pills beside which `line` keeps room, and the line as shaped, without it (`Chips::boxed`) */ rooms: Vec<(Range<usize>, Pixels, Pixels)>, tight: Option<Rc<WrappedLine>> }
// Shaping uses bullet glyphs. Keep the editor and all its ranges in source bytes.
pub(super) fn display_offset(offsets: &[(usize, usize)], byte: usize, reverse: bool) -> usize {
    if offsets.is_empty() { return byte }
    let n = offsets.partition_point(|&(src, dst)| if reverse { dst <= byte } else { src <= byte });
    let (src, dst) = offsets[n.saturating_sub(1)];
    if reverse { src } else { dst }
}

impl Row {
    pub fn height(&self, lh: Pixels) -> Pixels { self.line.as_ref().map_or(lh, |l| l.size(lh).height.max(lh)) }
    pub fn width(&self) -> Pixels { self.line.as_ref().map_or(px(0.), |l| l.width()) }
    pub fn pos(&self, off: usize, lh: Pixels) -> Point<Pixels> { self.line.as_ref().and_then(|l| l.position_for_index(display_offset(&self.offsets, off.min(self.len), false), lh)).unwrap_or_default() }
    /// The room between a pill that ends at `off` and what comes after it.
    pub fn room(&self, off: usize) -> Pixels { self.rooms.iter().map(|(r, a, b)| if r.end == off { *b } else if r.start == off { *a } else { px(0.) }).fold(px(0.), |x, y| x + y) }
    /// The line with its glyphs where the font puts them.
    fn shaped(&self) -> Option<&Rc<WrappedLine>> { self.tight.as_ref().or(self.line.as_ref()) }
    pub fn hit(&self, p: Point<Pixels>, lh: Pixels) -> usize {
        match &self.line { Some(l) => match l.closest_index_for_position(p, lh) { Ok(i) | Err(i) => display_offset(&self.offsets, i, true).min(self.len) }, None => 0 }
    }
}

/// Everything the rows of a text are made from.
#[derive(Clone)]
pub(super) struct Look { pub text: SharedString, pub base: TextRun, /** the input method's composition, underlined */ pub marked: Option<Range<usize>>, pub font_size: Pixels, pub width: Option<Pixels>, pub lh: Pixels, pub chips: Chips,
    /** streamer mode's masks in force */ pub masker: Option<Arc<Masker>> }

fn same_masker(a: &Option<Arc<Masker>>, b: &Option<Arc<Masker>>) -> bool { match (a, b) { (Some(a), Some(b)) => Arc::ptr_eq(a, b), (None, None) => true, _ => false } }

impl Look {
    /// The same glyphs for the same characters.
    fn same_font(&self, o: &Look) -> bool { self.base.font == o.base.font && self.font_size == o.font_size }
    /// The same row for the same line with the same pills.
    fn same_line_look(&self, o: &Look) -> bool {
        let TextRun { len: _, font, color, background_color, underline, strikethrough } = &self.base;
        (font, color, background_color, underline, strikethrough) == (&o.base.font, &o.base.color, &o.base.background_color, &o.base.underline, &o.base.strikethrough)
            && self.font_size == o.font_size && self.width == o.width && same_masker(&self.masker, &o.masker)
    }
    fn same(&self, o: &Look) -> bool {
        self.same_line_look(o) && self.lh == o.lh && self.marked == o.marked && self.chips == o.chips
            && ((self.text.as_ptr(), self.text.len()) == (o.text.as_ptr(), o.text.len()) || self.text == o.text)
    }
    /// The composition's part of the line at `start`.
    fn mark_in(&self, start: usize, len: usize) -> Option<Range<usize>> { let m = self.marked.as_ref()?; let (a, b) = (m.start.max(start), m.end.min(start + len)); (a < b).then(|| a - start..b - start) }
}

/// The rows of a text and what they were made from.
#[derive(Default)]
pub(super) struct Rows { look: Option<Look>, rows: Vec<Row> }
impl std::ops::Deref for Rows { type Target = [Row]; fn deref(&self) -> &[Row] { &self.rows } }

#[cfg(test)]
thread_local! { /// Lines given to the text system to shape.
    pub(super) static SHAPED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

impl Rows {
    /// The text's full height (one row at least).
    pub fn height(&self, lh: Pixels) -> Pixels { self.last().map_or(lh, |r| r.top + r.height(lh)) }

    /// The rows of `look`: `was` itself when they are the same, else each line taken from `was` where it did not change. `plain` is the same
    /// text measured without pills (the layout's rows): a line without any is taken from there.
    pub fn shape(was: &Rc<Rows>, plain: Option<&Rows>, look: Look, ts: &WindowTextSystem) -> Rc<Rows> {
        if was.look.as_ref().is_some_and(|w| w.same(&look)) { return was.clone() }
        let rows = shape(was, plain, &look, ts);
        Rc::new(Rows { look: Some(look), rows })
    }
}

fn shape(was: &Rows, plain: Option<&Rows>, look: &Look, ts: &WindowTextSystem) -> Vec<Row> {
    let lines: Vec<&str> = look.text.split('\n').collect();
    let old = was.look.as_ref().filter(|w| w.same_font(look));
    let old_rows: &[Row] = if old.is_some() { was } else { &[] };
    let old_text = |r: &Row| old.map_or("", |o| &o.text[r.start..r.start + r.len]);
    let plain = plain.filter(|p| p.look.as_ref().is_some_and(|p| p.same_font(look) && p.text == look.text));
    // the lines before and after the edit; between them a line is looked for by its text (many places replaced at once, lines moved)
    let head = lines.iter().zip(old_rows).take_while(|(l, r)| **l == old_text(r)).count();
    let tail = lines[head..].iter().rev().zip(old_rows[head..].iter().rev()).take_while(|(l, r)| **l == old_text(r)).count();
    let (tail_at, old_tail_at) = (lines.len() - tail, old_rows.len() - tail);
    let moved: HashMap<&str, usize> = if tail_at > head { (head..old_tail_at).map(|i| (old_text(&old_rows[i]), i)).collect() } else { HashMap::new() };
    let same_look = old.is_some_and(|o| o.same_line_look(look));
    let same_room = old.is_some_and(|o| o.chips.room == look.chips.room);
    let old_pills = old.map_or_else(Default::default, |o| o.chips.sorted());
    let pills = look.chips.sorted();
    let (mut rows, mut start, mut top, mut cursor, mut old_cursor) = (Vec::with_capacity(lines.len()), 0usize, px(0.), 0usize, 0usize);
    for (i, &l) in lines.iter().enumerate() {
        let in_place = if i < head { Some(i) } else if i >= tail_at { Some(i - tail_at + old_tail_at) } else { None };
        let from = in_place.or_else(|| moved.get(l).copied()).map(|i| &old_rows[i]);
        let marked = look.mark_in(start, l.len());
        let kept = from.filter(|r| same_look && same_room && in_place.is_some() && marked.is_none() && old.is_some_and(|o| o.mark_in(r.start, r.len).is_none())
            && line_pills(l.len(), start, &pills, &mut cursor).eq(line_pills(l.len(), r.start, &old_pills, &mut old_cursor)));
        let (offsets, line, rooms, tight) = if let Some(r) = kept { (r.offsets.clone(), r.line.clone(), r.rooms.clone(), r.tight.clone()) } else {
            let masked = look.masker.as_ref().map(|m| m.same_width(l, true)).filter(|t| t != l);
            let offsets: Vec<_> = masked.as_deref().map(|shown| {
                l.char_indices().map(|(i, _)| i).chain([l.len()])
                    .zip(shown.char_indices().map(|(i, _)| i).chain([shown.len()])).collect()
            }).unwrap_or_default();
            let line = if l.is_empty() { None } else {
                let mut runs = if marked.is_none() && !pills.is_empty() { chip_runs(l, start, &look.base, &pills, &mut cursor) } else { runs_for(l.len(), &look.base, marked.as_ref()) };
                if !offsets.is_empty() {
                    let mut at = 0;
                    for run in &mut runs {
                        let end = at + run.len;
                        run.len = display_offset(&offsets, end, false) - display_offset(&offsets, at, false);
                        at = end;
                    }
                }
                let shown = masked.as_deref().unwrap_or(l);
                [from, plain.map(|p| &p[i])].into_iter().flatten().filter_map(Row::shaped).filter(|w| w.text.as_ref() == shown)
                    .find_map(|w| w.restyled(&runs, look.width)).or_else(|| {
                        #[cfg(test)] SHAPED.with(|n| n.set(n.get() + 1));
                        ts.shape_text(SharedString::from(shown.to_string()), look.font_size, &runs, look.width, None).ok().and_then(|v| v.into_iter().next())
                    }).map(Rc::new)
            };
            let rooms = if marked.is_none() && line.is_some() { line_rooms(l, start, &look.chips, &pills) } else { vec![] };
            if rooms.is_empty() { (offsets, line, rooms, None) } else {
                let shown: Vec<_> = rooms.iter().map(|(r, a, b)| (display_offset(&offsets, r.start, false)..display_offset(&offsets, r.end, false), *a, *b)).collect();
                (offsets, line.as_ref().map(|w| Rc::new(w.spaced(&shown))), rooms, line)
            }
        };
        let row = Row { offsets, start, len: l.len(), top, line, rooms, tight };
        top += row.height(look.lh); start += l.len() + 1; rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    #![cfg(target_os = "linux")] // windows that draw nowhere are the Linux client's
    use super::*;
    use core::prelude::v1::test;
    use gpui::{AppContext as _, Application, Hsla, UnderlineStyle};

    /// How every box shaped its text before rows were kept: all of it, each time.
    fn all_again(look: &Look, ts: &WindowTextSystem) -> Vec<Row> {
        let mut pills = look.chips.sorted().to_vec();
        pills.sort_by_key(|p| p.0.start);
        let (mut rows, mut start, mut top) = (Vec::new(), 0usize, px(0.));
        for l in look.text.split('\n') {
            let masked = look.masker.as_ref().map(|m| m.same_width(l, true)).filter(|t| t != l);
            let offsets: Vec<_> = masked.as_deref().map(|shown| l.char_indices().map(|(i, _)| i).chain([l.len()]).zip(shown.char_indices().map(|(i, _)| i).chain([shown.len()])).collect()).unwrap_or_default();
            let line = if l.is_empty() { None } else {
                let m = look.marked.as_ref().and_then(|m| { let (a, b) = (m.start.max(start), m.end.min(start + l.len())); (a < b).then(|| a - start..b - start) });
                // a style for each byte, then runs of the same one
                let mut style: Vec<(Hsla, bool)> = vec![(look.base.color, false); l.len()];
                if let Some(m) = m { style[m].iter_mut().for_each(|s| s.1 = true); } else {
                    let mut at = 0;
                    for (r, mark, name) in &pills {
                        if r.start < start || r.end > start + l.len() || r.is_empty() || (r.len() == 1 && mark != name) { continue }
                        let (a, b) = (r.start - start, r.end - start);
                        if !l.is_char_boundary(a) || !l.is_char_boundary(b) { continue }
                        let cut = a + l[a..b].chars().next().unwrap().len_utf8();
                        for i in a.max(at)..b { style[i].0 = if i < cut { *mark } else { *name }; }
                        at = at.max(b);
                    }
                }
                let mut runs: Vec<TextRun> = vec![];
                for (i, (color, under)) in style.iter().enumerate() {
                    if i > 0 && style[i - 1] == (*color, *under) { runs.last_mut().unwrap().len += 1; continue }
                    runs.push(TextRun { len: 1, color: *color, underline: under.then(|| UnderlineStyle { color: Some(look.base.color), thickness: px(1.), wavy: false }), ..look.base.clone() });
                }
                let mut at = 0;
                if !offsets.is_empty() { for run in &mut runs { let end = at + run.len; run.len = display_offset(&offsets, end, false) - display_offset(&offsets, at, false); at = end; } }
                ts.shape_text(SharedString::from(masked.unwrap_or_else(|| l.to_string())), look.font_size, &runs, look.width, None).ok().and_then(|v| v.into_iter().next()).map(Rc::new)
            };
            let rooms = if look.marked.as_ref().is_none_or(|m| m.start.max(start) >= m.end.min(start + l.len())) && line.is_some() { line_rooms(l, start, &look.chips, &pills) } else { vec![] };
            let line = if rooms.is_empty() { line } else { let at = |i| display_offset(&offsets, i, false); line.map(|w| Rc::new(w.spaced(&rooms.iter().map(|(r, a, b)| (at(r.start)..at(r.end), *a, *b)).collect::<Vec<_>>()))) };
            let row = Row { offsets, start, len: l.len(), top, line, rooms, tight: None };
            top += row.height(look.lh); start += l.len() + 1; rows.push(row);
        }
        rows
    }
    /// Everything a row draws and answers: glyphs, places, wraps, colours, offsets.
    fn told(r: &Row) -> String { format!("{} {} {:?} {:?} {:?}", r.start, r.len, r.top, r.offsets, r.line) }

    struct Dice(u64);
    impl Dice {
        fn roll(&mut self, n: usize) -> usize { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 11) as usize % n.max(1) }
        fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T { &v[self.roll(v.len())] }
        /// A place between two characters.
        fn place(&mut self, s: &str) -> usize { let mut i = self.roll(s.len() + 1); while !s.is_char_boundary(i) { i -= 1 } i }
    }
    const BITS: &[&str] = &["\n", "\n", "\n\n", "x", " ", "\t", "fn a(b: &str) -> bool { b != \"x\" } // www ==> 0xFF", "/* ", " */", "office fi ffl AVATo e\u{301}", "שלום (12) <34> עולם", "السلام \"78\" عليكم",
        "日本語 (12) 「括弧」", "👩\u{200d}👩\u{200d}👧 🇩🇪 👍🏽 ❤\u{fe0f}", "person@example.com", "ssh h@deskbox", "@bot", "a_very_long_word_that_has_no_space_in_it_and_is_wider_than_the_narrow_box_is", "    }", "\r\n", "many short words that wrap over more than one row of a box, however wide the box may be made here"];

    #[test] fn a_caret_at_the_end_of_a_very_long_line_stands_after_its_last_letter() {
        let o = crate::screens::size_matrix::child("screens::rows::tests::long_line_ends", &crate::tmp::dir("rows-end-home")).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    #[test]
    #[ignore = "opens a window: a_caret_at_the_end_of_a_very_long_line_stands_after_its_last_letter runs it in a home of its own"]
    fn long_line_ends() {
        gpui::enable_headless_windows();
        Application::headless().with_assets(crate::art::Assets).run(|cx| {
            crate::art::load_fonts(cx);
            let window = cx.open_window(Default::default(), |_, cx| cx.new(|_| gpui::Empty)).unwrap();
            gpui::AnyWindowHandle::from(window).update(cx, |_, w, _| {
                for (part, n) in [("The regulator output rail stays inside its limit. ", 60), ("The regulator output rail stays inside its limit. ", 50_000), ("0123456789abcdef", 50_000), ("net_12 (R3) ", 200_000)] {
                    let mut text = part.repeat(n / part.len() + 1); text.truncate(n - 1); text.push('x');
                    let look = Look { base: TextRun { len: n, font: gpui::font("JetBrains Mono"), color: gpui::white(), background_color: None, underline: None, strikethrough: None }, text: text.into(), marked: None, font_size: px(13.), width: Some(px(700.)), lh: px(20.), chips: Chips::default(), masker: None };
                    let rows = Rows::shape(&Rc::default(), None, look, w.text_system()); let r = rows.last().unwrap();
                    let (end, last, letter) = (r.pos(n, px(20.)), r.pos(n - 1, px(20.)), r.pos(1, px(20.)).x);
                    // (a place in a line a million pixels long is right to an eighth of one)
                    assert!(end.y == last.y && (end.x - last.x - letter).abs() < px(0.3), "{n} letters: the last at {last:?}, {letter:?} wide, the caret at {end:?}");
                }
            }).unwrap();
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
    #[test] fn kept_rows_are_what_shaping_it_all_again_gives() {
        let o = crate::screens::size_matrix::child("screens::rows::tests::random_edits", &crate::tmp::dir("rows-home")).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    #[test]
    #[ignore = "opens a window: kept_rows_are_what_shaping_it_all_again_gives runs it in a home of its own"]
    fn random_edits() {
        gpui::enable_headless_windows();
        Application::headless().with_assets(crate::art::Assets).run(|cx| {
            crate::art::load_fonts(cx);
            let window = cx.open_window(Default::default(), |_, cx| cx.new(|_| gpui::Empty)).unwrap();
            const EDITS: usize = 5; // for each of the 8 seeds (480 edits held when this was written; a debug build takes a third of a second for one)
            let maskers = [None, Some(Arc::new(Masker::new(&crate::streamer::Ids { emails: vec!["person@example.com".into()], ..Default::default() }))), Some(Arc::new(Masker::new(&Default::default())))];
            let (mut asked, mut lines) = (0, 0);
            for seed in 1..=8u64 {
                let mut d = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
                let mut text: String = (0..40).map(|_| *d.pick(BITS)).collect();
                let color = |d: &mut Dice| *d.pick(&[gpui::red(), gpui::blue(), gpui::white()]);
                let mut look = Look { text: text.clone().into(), base: TextRun { len: text.len(), font: gpui::font("JetBrains Mono"), color: gpui::white(), background_color: None, underline: None, strikethrough: None },
                    marked: None, font_size: px(13.), width: Some(px(300.)), lh: px(20.), chips: Chips::default(), masker: None };
                let (mut kept, mut plain) = (Rc::new(Rows::default()), Rc::new(Rows::default()));
                for n in 0..EDITS {
                    for _ in 0..1 + d.roll(2) { match d.roll(24) {
                        0..=7 => { let (i, b) = (d.place(&text), *d.pick(BITS)); text.insert_str(i, b); }
                        8..=11 => { let (a, b) = (d.place(&text), d.place(&text)); let (a, b) = (a.min(b), a.max(b)); let mut b = b.min(a + 40); while !text.is_char_boundary(b) { b -= 1 } text.replace_range(a..b, ""); }
                        12 => text = text.replace(d.pick(&["a", "x", "fn", " "]), d.pick(&["b", "xy", "", "(מ)"])),
                        13 => { let mut l: Vec<&str> = text.split('\n').collect(); let (a, b) = (d.roll(l.len()), d.roll(l.len())); l.swap(a, b); text = l.join("\n"); }
                        14 => look.width = *d.pick(&[None, Some(px(300.)), Some(px(120.)), Some(px(301.5)), Some(px(900.))]),
                        15 => look.font_size = px(*d.pick(&[13., 16.25])),
                        16 => look.lh = px(*d.pick(&[20., 25.])),
                        17 => look.base.color = color(&mut d),
                        18 => look.base.font = gpui::font(*d.pick(&["JetBrains Mono", "Noto Sans CJK JP"])),
                        19 => look.masker = d.pick(&maskers).clone(),
                        20 => { let (a, b) = (d.place(&text), d.place(&text)); look.marked = d.pick(&[None, Some(a.min(b)..a.max(b).min(a.min(b) + 90))]).clone(); }
                        21 => look.chips = Chips::default(),
                        _ => {} // nothing changed: a blink
                    } }
                    // the colours of the text as it is now, or (as when the window has not caught up) of the text before; whole lines, comments over many lines, places inside a character
                    if d.roll(3) > 0 {
                        let mut at = 0; let mut v = vec![];
                        while at < text.len() { let len = 1 + d.roll(30) * if d.roll(20) == 0 { 10 } else { 1 }; let c = color(&mut d); if d.roll(3) > 0 { v.push((at..at + len, c, if d.roll(2) == 0 { c } else { color(&mut d) })); } at += len + d.roll(12); if d.roll(9) == 0 { at = at.saturating_sub(5); } }
                        if d.roll(4) == 0 { v.reverse(); }
                        if d.roll(2) == 0 { look.chips = Chips::new(v); if d.roll(2) == 0 { look.chips = look.chips.clone().boxed(*d.pick(&[1., 1.5])); } }
                    }
                    if text.len() > 1600 { text = text[..{ let mut i = 700; while !text.is_char_boundary(i) { i -= 1 } i }].into(); }
                    if text.is_empty() { text.push('a'); }
                    look.text = text.clone().into(); look.base.len = text.len();
                    // a composition is always whole characters
                    look.marked = look.marked.map(|m| { let snap = |i: usize| { let mut i = i.min(text.len()); while !text.is_char_boundary(i) { i -= 1 } i }; snap(m.start)..snap(m.end) }).filter(|m| !m.is_empty());
                    gpui::AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                        let ts = w.text_system().clone();
                        SHAPED.with(|n| n.set(0));
                        plain = Rows::shape(&plain, None, Look { chips: Chips::default(), marked: None, ..look.clone() }, &ts);
                        kept = Rows::shape(&kept, if d.roll(4) == 0 { None } else { Some(&plain) }, look.clone(), &ts);
                        asked += SHAPED.with(|n| n.get()); lines += 2 * kept.len();
                        for (rows, look) in [(&kept, look.clone()), (&plain, Look { chips: Chips::default(), marked: None, ..look.clone() })] {
                            let want = all_again(&look, &ts);
                            assert_eq!(rows.len(), want.len());
                            for (i, (a, b)) in rows.iter().zip(&want).enumerate() { assert_eq!(told(a), told(b), "seed {seed}, edit {n}, line {i}"); }
                        }
                        w.draw(cx).clear(); // a frame goes by: gpui's own cache forgets what was not asked for
                    }).unwrap();
                }
            }
            assert!(asked * 3 < lines, "most lines were kept: {asked} shaped of {lines}");
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
}
