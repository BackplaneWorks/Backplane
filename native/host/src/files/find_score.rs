//! How well a typed text matches a project path, for the Files search. Shared by the hub (files/filelist.rs) and the desktop
//! (gpui screens/filesui.rs includes this file), so both rank alike.

/// How well `q` matches a project path, best first: None when it does not. The name containing the text beats the path containing it,
/// which beats the letters in order (a fuzzy match: "mtrrs" finds firmware/src/motor.rs); an earlier and tighter match ranks higher.
pub fn fuzzy_score(path: &str, q: &str) -> Option<i64> { 
    let (mut p, mut t) = (String::new(), String::new());
    fold(path, &mut p); fold(q.trim(), &mut t); score_lower(&p, &t)
}
/// `s` as names are compared, into `out` (emptied first): lower case and one spelling. "ü" is one character to a keyboard, and "u" with two dots
/// after it in a name a Mac wrote; Korean likewise.
pub fn fold(s: &str, out: &mut String) {
    use unicode_normalization::UnicodeNormalization;
    out.clear();
    if s.is_ascii() { out.push_str(s); out.make_ascii_lowercase() } else { out.extend(s.to_lowercase().nfc()) }
}
/// `fuzzy_score` of a path and a trimmed text that are both `fold`ed already.
pub fn score_lower(p: &str, q: &str) -> Option<i64> {
    if q.is_empty() { return Some(0) }
    let name = p.rsplit('/').next().unwrap_or(p);
    if let Some(i) = name.find(q) { return Some(3_000_000 - i as i64 * 100 - name.len() as i64) }
    if let Some(i) = p.find(q) { return Some(2_000_000 - i as i64 * 100 - p.len() as i64) }
    let (mut at, mut first, mut last) = (0usize, None, 0usize);
    for ch in q.chars() {
        let rest = &p[at..]; let j = rest.find(ch)?;
        let k = at + j; if first.is_none() { first = Some(k) } last = k; at = k + ch.len_utf8();
    }
    Some(1_000_000 - (last - first.unwrap_or(0)) as i64 * 50 - p.len() as i64)
}
