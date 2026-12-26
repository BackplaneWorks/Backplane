// SPDX-License-Identifier: MIT OR Apache-2.0
// Backplane's patch, see PATCH.md.

#[cfg(not(feature = "std"))]
use alloc::{boxed::Box, vec::Vec};
use core::{mem, ops::Range};

use crate::{Attrs, AttrsList, AttrsOwned, HashMap, ShapeGlyph};

/// Bytes the words of one generation may take. There are two, so at most twice this is held: enough for a line of 50 KB in which no two words are the same.
const BYTES: usize = 2 << 20;
/// A longer word (a line without a space) is not kept: a letter typed into it makes it another word.
const LONGEST: usize = 256;

/// What differs between the glyphs of a word in one style; the rest is the style's or the font's.
struct Glyph {
    advance: [f32; 2],
    offset: [f32; 2],
    start: u16,
    end: u16,
    glyph_id: u16,
    font: u16,
}

struct Font {
    id: fontdb::ID,
    ascent: f32,
    descent: f32,
    monospace_em_width: Option<f32>,
}

/// The words shaped with the same attributes in the same direction.
struct Style {
    attrs: AttrsOwned,
    rtl: bool,
    fonts: Vec<Font>,
    words: HashMap<Box<str>, Box<[Glyph]>>,
}

/// Words as they were shaped. A word's glyphs come from its characters, its attributes, its direction and the installed fonts, and from nothing
/// around it: the first three are compared, and all words are dropped when the fonts may change ([`crate::FontSystem::db_mut`]).
pub(crate) struct ShapedWords {
    new: Vec<Style>,
    new_bytes: usize,
    /// The generation before: a word found here moves to `new`, the others go when `new` is full.
    old: Vec<Style>,
    limit: usize,
    pub(crate) shaped: usize,
}

impl Default for ShapedWords {
    fn default() -> Self {
        Self {
            new: Vec::new(),
            new_bytes: 0,
            old: Vec::new(),
            limit: BYTES,
            shaped: 0,
        }
    }
}

/// The attributes of all of `range`, None when they change within it.
fn attrs_of<'a>(list: &'a AttrsList, range: &Range<usize>) -> Option<Attrs<'a>> {
    match list.spans.get_key_value(&range.start) {
        Some((span, attrs)) => (span.end >= range.end).then(|| attrs.as_attrs()),
        None => (!list.spans.overlaps(range)).then(|| list.defaults()),
    }
}

fn style_at(styles: &[Style], attrs: &Attrs, rtl: bool) -> Option<usize> {
    styles
        .iter()
        .position(|s| s.rtl == rtl && s.attrs.as_attrs() == *attrs)
}

impl ShapedWords {
    pub(crate) fn clear(&mut self) {
        self.new.clear();
        self.new_bytes = 0;
        self.old.clear();
    }

    pub(crate) fn set_limit(&mut self, bytes: usize) {
        self.clear();
        self.limit = bytes;
    }

    /// Append the glyphs of the word at `range` if it was shaped before.
    pub(crate) fn get(
        &mut self,
        line: &str,
        list: &AttrsList,
        range: &Range<usize>,
        rtl: bool,
        glyphs: &mut Vec<ShapeGlyph>,
    ) -> bool {
        if range.len() > LONGEST {
            return false;
        }
        let Some(attrs) = attrs_of(list, range) else {
            return false;
        };
        let word = &line[range.clone()];
        if let Some(style) = style_at(&self.new, &attrs, rtl).map(|i| &self.new[i]) {
            if let Some(kept) = style.words.get(word) {
                style.write(kept, range.start, glyphs);
                return true;
            }
        }
        let Some(style) = style_at(&self.old, &attrs, rtl).map(|i| &self.old[i]) else {
            return false;
        };
        let Some(kept) = style.words.get(word) else {
            return false;
        };
        let at = glyphs.len();
        style.write(kept, range.start, glyphs);
        self.insert(word, &attrs, rtl, range.start, &glyphs[at..]);
        true
    }

    /// Keep the glyphs just shaped for the word at `range`.
    pub(crate) fn put(
        &mut self,
        line: &str,
        list: &AttrsList,
        range: &Range<usize>,
        rtl: bool,
        glyphs: &[ShapeGlyph],
    ) {
        self.shaped += 1;
        if range.len() > LONGEST || self.limit == 0 {
            return;
        }
        if let Some(attrs) = attrs_of(list, range) {
            self.insert(&line[range.clone()], &attrs, rtl, range.start, glyphs);
        }
    }

    fn insert(&mut self, word: &str, attrs: &Attrs, rtl: bool, start: usize, glyphs: &[ShapeGlyph]) {
        // (with the map's own room for the two boxes)
        let bytes = word.len() + mem::size_of_val(glyphs) / 4 + 96;
        if self.new_bytes + bytes > self.limit {
            self.old = mem::take(&mut self.new);
            self.new_bytes = 0;
        }
        let at = style_at(&self.new, attrs, rtl).unwrap_or_else(|| {
            self.new.push(Style {
                attrs: AttrsOwned::new(attrs),
                rtl,
                fonts: Vec::new(),
                words: HashMap::default(),
            });
            self.new.len() - 1
        });
        let style = &mut self.new[at];
        let mut kept = Vec::with_capacity(glyphs.len());
        for g in glyphs {
            let font = style.fonts.iter().position(|f| f.id == g.font_id).unwrap_or_else(|| {
                style.fonts.push(Font {
                    id: g.font_id,
                    ascent: g.ascent,
                    descent: g.descent,
                    monospace_em_width: g.font_monospace_em_width,
                });
                style.fonts.len() - 1
            });
            kept.push(Glyph {
                advance: [g.x_advance, g.y_advance],
                offset: [g.x_offset, g.y_offset],
                // (a word is no longer than LONGEST)
                start: (g.start - start) as u16,
                end: (g.end - start) as u16,
                glyph_id: g.glyph_id,
                font: font as u16,
            });
        }
        style.words.insert(word.into(), kept.into_boxed_slice());
        self.new_bytes += bytes;
    }
}

impl Style {
    fn write(&self, word: &[Glyph], start: usize, glyphs: &mut Vec<ShapeGlyph>) {
        let metrics_opt = self.attrs.metrics_opt.map(|x| x.into());
        glyphs.extend(word.iter().map(|g| {
            let font = &self.fonts[g.font as usize];
            ShapeGlyph {
                start: start + g.start as usize,
                end: start + g.end as usize,
                x_advance: g.advance[0],
                y_advance: g.advance[1],
                x_offset: g.offset[0],
                y_offset: g.offset[1],
                ascent: font.ascent,
                descent: font.descent,
                font_monospace_em_width: font.monospace_em_width,
                font_id: font.id,
                glyph_id: g.glyph_id,
                color_opt: self.attrs.color_opt,
                metadata: self.attrs.metadata,
                cache_key_flags: self.attrs.cache_key_flags,
                metrics_opt,
            }
        }));
    }
}
