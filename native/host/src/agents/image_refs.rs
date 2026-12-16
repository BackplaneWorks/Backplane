//! Plain-text image references. Numbers are one-based positions among pictures only.
//! Shared with the desktop editor. Offsets are UTF-8 byte positions.
use std::ops::Range;

pub fn references(text: &str, count: usize) -> impl Iterator<Item = (Range<usize>, usize)> + '_ {
    text.match_indices("[Image ").filter_map(move |(start, prefix)| {
        let digits = &text[start + prefix.len()..];
        let len = digits.bytes().take_while(u8::is_ascii_digit).count();
        if digits.starts_with('0') || digits.as_bytes().get(len) != Some(&b']') { return None }
        let n = digits[..len].parse::<usize>().ok()?;
        (n <= count).then_some((start..start + prefix.len() + len + 1, n))
    })
}

#[test]
fn only_exact_in_range_image_tokens() {
    let text = "日[Image 2][Image 0] [Image 01] [Image 3] [Image x] [Image 1]";
    let got: Vec<_> = references(text, 2).map(|(r, n)| (&text[r], n)).collect();
    assert_eq!(got, [("[Image 2]", 2), ("[Image 1]", 1)]);
}
