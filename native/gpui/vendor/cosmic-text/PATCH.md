# cosmic-text 0.14.2, patched

The crates.io source of cosmic-text 0.14.2 (MIT or Apache-2.0, https://github.com/pop-os/cosmic-text) without its tests, benches, fonts and
sample. `[patch.crates-io]` in `native/gpui/Cargo.toml` puts it under the vendored gpui, whose text system on Linux it is. macOS and Windows
do not build it.

- `src/shape_plan_cache.rs` (new), `src/shape.rs` `shape_fallback`: up to 1,024 shape plans are kept, all dropped when there are more. Upstream builds a
  `rustybuzz::ShapePlan` for every word, which was most of the cost of shaping. A plan is made from the font face, direction, script, language
  and features only, and all five are compared. Words, attributes, sizes and colours are not in it. A `FontSystem` never gives a font id to
  another face and sets no variations on a face, so a plan cannot go stale, also when fonts are added.
- `src/shaped_words.rs` (new), `ShapeWord::build`: a word shaped before is not shaped again. gpui shapes a whole line for each letter typed into it;
  in a line of 25,000 letters nearly all of a key's work was shaping the words that had not changed. A word is looked up by its characters,
  all its attributes and its direction; a word whose attributes change within it, and one longer than 256 bytes, is shaped as before. All are dropped
  by `FontSystem::db_mut` (fonts added or removed). At most 2 generations of 2 MB each are held. Nothing around a word goes into its shape, upstream too.
- `src/shape.rs` `ShapeWord::build`: no empty run is shaped before a word's first character. Upstream starts each word from the list's default
  attributes, so with any font set it first looked up the default font and shaped zero characters in it.
- `src/font/system.rs`: `shape_plans_built` and `set_shape_plan_limit` (0: a plan for every word, as upstream), `words_shaped` and `set_shaped_words_limit` (0: every word
  shaped, as upstream), for the tests.

Tests: `native/gpui/src/shape_plans.rs`.

History upstream: 0.11 kept plans in a map without features in the key; 0.13 dropped it because it never emptied
(pop-os/cosmic-text 1f4065c); 0.19 keeps the last 6 plans, features compared, and shapes plain ASCII words without the empty run.
Not used, `src/shaped_words.rs` is in its place: the feature `shape-run-cache`. Its key lacks the direction, so brackets shaped in English come back unmirrored in a Hebrew line; it
never empties by itself, and it keeps a word's old fallback font when fonts are added.

Dropping the patch: when gpui moves to a cosmic-text that keeps its plans, remove this folder and run those tests.
