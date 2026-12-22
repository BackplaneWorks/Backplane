# taffy 0.9.0, patched

The crates.io source of taffy 0.9.0 (MIT, https://github.com/DioxusLabs/taffy) without its examples. `[patch.crates-io]` in
`native/gpui/Cargo.toml` puts it under the vendored gpui, which pins this version.

- `src/tree/cache.rs`, `Cache::get` (`width_matches`): a stored size no longer answers a question it was not measured for. Upstream takes an
  entry when the width asked for equals the width the entry *came out* at, whatever room it was measured in. Text and wrapping rows measured
  for their least or their natural width (min-content, max-content) often come out at the very width the box is then given, by another
  child's width or a cap, and with another height: each button of a wrapping row on a line of its own, a paragraph on one line. So:
  - a measured size answers a width equal to its own result only when it was measured in a definite room;
  - a final layout answers only the known width it was made with. Block layout runs one at no known width, with percentages unresolved, to
    find its content's width.

  Seen as a short reply in a bubble several times its height: the quote over it is wider than the bubble's cap, so the bubble's least width
  and its final one are both 640 px, and the height came from the measure at the least width, where the footer's four actions are on four
  rows. Tests: `src/ui.rs` `text_bounds::a_short_reply_hugs_its_content_at_every_text_size_and_width` (the final layout) and
  `a_paragraph_in_a_capped_column_is_as_tall_as_its_lines` (the measured size), and the `void` rule of `src/screens/size_matrix.rs`.

  Of 60,000 random trees of capped, wrapping and column boxes, upstream lays out 9,773 otherwise than with no cache at all, the first rule
  alone 2,752, the second alone 6,497, both 269.
  Fewer reused answers means more measuring: drawing every screen of size_matrix.rs takes some 6% more CPU than with upstream's cache.

Dropping the patch: when upstream's cache keeps the two apart, bump gpui's taffy, remove this folder and run those two tests.
