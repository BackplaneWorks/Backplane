//! Message attachments and Claude stream-json input.
use serde_json::{json, Value};
#[path = "image_refs.rs"]
mod image_refs;

// ---- attachments ----
pub const INLINE_MAX: u64 = 3_932_160;
fn is_att(l: &str) -> bool { let t = l.trim(); t.starts_with("[attachment: ") && t.ends_with(']') }
fn att_path(l: &str) -> String { let t = l.trim(); t[13..t.len() - 1].trim().to_string() }
/// The attachment trailer is shared with the timeline. Only trailing lines
/// qualify, never examples in prose, quotes or earlier messages.
pub fn split_attachments(text: &str) -> (&str, Vec<String>) {
    if !text.contains("[attachment: ") { return (text, vec![]) }
    let mut paths = vec![];
    let mut end = text.len();
    for line in text.rsplit('\n') {
        if is_att(line) { paths.push(att_path(line)); }
        else if !line.trim().is_empty() { break }
        end = end.saturating_sub(line.len() + 1);
    }
    paths.reverse();
    (if paths.is_empty() { text } else { &text[..end] }, paths)
}
pub fn att_paths(text: &str) -> Vec<String> { split_attachments(text).1 }
pub fn mime(path: &str) -> &'static str { match path.rsplit('.').next().unwrap_or("").to_lowercase().as_str() { "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "webp" => "image/webp", _ => "" } }
pub fn b64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"; let mut o = String::with_capacity(bytes.len() / 3 * 4 + 4);
    for c in bytes.chunks(3) { let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        o.push(A[(n >> 18) as usize & 63] as char); o.push(A[(n >> 12) as usize & 63] as char); o.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' }); o.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' }) }
    o
}
/// Media.img: an attached image small enough to send inline (1 byte up to INLINE_MAX); bigger ones Claude reads by path.
pub fn read_images(text: &str) -> Vec<(String, String)> {
    att_paths(text).into_iter().filter(|p| !mime(p).is_empty()).filter_map(|p| { let n = std::fs::metadata(&p).ok()?.len(); if n == 0 || n > INLINE_MAX { return None } Some((mime(&p).to_string(), b64(&std::fs::read(&p).ok()?))) }).collect()
}
/// The CLI drivers take separate image arguments in attachment order or only text.
/// Label the existing path lines in the provider copy, never in the stored message.
pub fn driver_input(text: String) -> (String, Vec<String>) {
    let (body, paths) = split_attachments(&text);
    let images: Vec<_> = paths.iter().filter(|p| !mime(p).is_empty()).cloned().collect();
    if images.is_empty() || !text.contains("[Image ") { return (text, images) }
    (with_paths(body, &paths), images)
}

fn with_paths(text: &str, paths: &[String]) -> String {
    let mut body = text.to_owned();
    let mut n = 0;
    for path in paths {
        body.push('\n');
        if !mime(path).is_empty() {
            n += 1;
            body.push_str(&format!("[Image {n}] "));
        }
        body.push_str(&format!("[attachment: {path}]"));
    }
    body
}

fn picture(path: &str, n: usize, label: bool) -> Vec<Value> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let data = std::fs::metadata(path).ok().filter(|m| m.len() > 0 && m.len() <= INLINE_MAX).and_then(|_| std::fs::read(path).ok());
    let mut out = vec![];
    if let Some(b) = data {
        if label { out.push(json!({"type":"text","text":format!("Image {n} ({name}):")})) }
        out.push(json!({"type":"image","source":{"type":"base64","media_type":mime(path),"data":b64(&b)}}));
    } else if label {
        out.push(json!({"type":"text","text":format!("Image {n} ({name}): not included inline; read it from {path}")}));
    }
    out
}

/// Each image follows its first reference. Later mentions stay text. Ignore history,
/// quotes and path names. Legacy attachments without references keep their labels.
pub fn claude_content(text: &str) -> Vec<Value> {
    let (body, paths) = split_attachments(text);
    let pics: Vec<_> = paths.iter().filter(|p| !mime(p).is_empty()).collect();
    let mut placed = vec![false; pics.len()];
    let mut out = vec![];
    let mut start = 0;
    if !pics.is_empty() && text.contains("[Image ") {
        let mut offset = 0;
        for (own, piece) in crate::agents::skills::pieces(body) {
            if own {
                for (range, n) in image_refs::references(piece, pics.len()) {
                    if std::mem::replace(&mut placed[n - 1], true) { continue }
                    let end = offset + range.end;
                    out.push(json!({"type":"text","text":&text[start..end]}));
                    let blocks = picture(pics[n - 1], n, false);
                    if blocks.is_empty() {
                        out.push(json!({"type":"text","text":format!(" (read from {})", pics[n - 1])}));
                    } else { out.extend(blocks); }
                    start = end;
                }
            }
            offset += piece.len();
        }
    }
    if start > 0 {
        // Retain the original files for tools that need full resolution.
        out.push(json!({"type":"text","text":with_paths(&body[start..], &paths)}));
    }
    for (i, p) in pics.iter().enumerate() {
        if !placed[i] { out.extend(picture(p, i + 1, pics.len() > 1)); }
    }
    if start == 0 { out.push(json!({"type":"text","text":text})); }
    out
}

pub fn claude_line_blocks(text: &str, uuid: &str, now: bool) -> String {
    let content = claude_content(text);
    let mut o = serde_json::Map::new(); if !uuid.is_empty() { o.insert("uuid".into(), json!(uuid)); }
    if now { o.insert("priority".into(), json!("now")); }
    o.insert("type".into(), json!("user")); o.insert("message".into(), json!({"role":"user","content":content})); Value::Object(o).to_string()
}
/// Att.claude + Claude.tag: the stream-json user line, images first, then the text; the command's uuid first.
pub fn claude_line(text: &str, imgs: &[(String, String)], uuid: &str) -> String { claude_line_p(text, imgs, uuid, false) }
/// `now`: the CLI's `priority: "now"`: a person's message into a running turn interrupts it and is taken at once (a steer), instead of waiting for the turn's end.
pub fn claude_line_p(text: &str, imgs: &[(String, String)], uuid: &str, now: bool) -> String {
    let mut content: Vec<Value> = imgs.iter().map(|(m, d)| json!({"type":"image","source":{"type":"base64","media_type":m,"data":d}})).collect();
    content.push(json!({"type":"text","text":text}));
    let mut o = serde_json::Map::new(); if !uuid.is_empty() { o.insert("uuid".into(), json!(uuid)); }
    if now { o.insert("priority".into(), json!("now")); }
    o.insert("type".into(), json!("user")); o.insert("message".into(), json!({"role":"user","content":content})); Value::Object(o).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("in-{n}")) }
    #[test] fn a_steering_line_carries_priority_now_and_a_plain_one_does_not() {
        let l: Value = serde_json::from_str(&claude_line_p("x", &[], "U", true)).unwrap(); assert_eq!(l["priority"], "now");
        let l: Value = serde_json::from_str(&claude_line("x", &[], "U")).unwrap(); assert!(l.get("priority").is_none());
    }
    #[test] fn attachment_lines_at_the_end_are_the_attachments() {
        assert_eq!(att_paths("Look\n\n[attachment: /a/x.png]\n\n[attachment: /a/y.pdf]"), ["/a/x.png", "/a/y.pdf"]); assert!(att_paths("no\n[attachment: /a/x.png]\nmore").is_empty()); assert_eq!(mime("/a/X.JPEG"), "image/jpeg"); assert_eq!(mime("/a/x.pdf"), "");
    }
    #[test] fn base64_matches_the_standard() { assert_eq!(b64(b""), ""); assert_eq!(b64(b"f"), "Zg=="); assert_eq!(b64(b"fo"), "Zm8="); assert_eq!(b64(b"foo"), "Zm9v"); assert_eq!(b64(b"foobar"), "Zm9vYmFy"); }
    #[test] fn several_pictures_are_numbered_in_order_and_a_big_one_keeps_its_number() {
        let r = tmp("imgn"); let a = r.join("a.png"); std::fs::write(&a, [1u8, 2, 3]).unwrap(); let big = r.join("b.png"); std::fs::write(&big, vec![0u8; INLINE_MAX as usize + 1]).unwrap();
        let c = r.join("c.jpg"); std::fs::write(&c, [4u8]).unwrap(); let pdf = r.join("d.pdf"); std::fs::write(&pdf, [5u8]).unwrap();
        let text = format!("which is best?\n\n[attachment: {}]\n[attachment: {}]\n[attachment: {}]\n[attachment: {}]", a.display(), pdf.display(), big.display(), c.display());
        let mut b = claude_content(&text); b.pop(); let kinds: Vec<&str> = b.iter().map(|x| x["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["text", "image", "text", "text", "image"], "{b:?}");
        assert_eq!(b[0]["text"], "Image 1 (a.png):"); assert_eq!(b[1]["source"]["data"], "AQID");
        assert_eq!(b[2]["text"], format!("Image 2 (b.png): not included inline; read it from {}", big.display()), "a file that is not a picture is not counted");
        assert_eq!(b[3]["text"], "Image 3 (c.jpg):"); assert_eq!(b[4]["source"]["media_type"], "image/jpeg");
        let l: Value = serde_json::from_str(&claude_line_blocks(&text, "U", false)).unwrap(); assert_eq!(l["message"]["content"][5]["text"], text.as_str());
        let one = format!("look\n\n[attachment: {}]", a.display()); let mut b1 = claude_content(&one); b1.pop(); assert_eq!(b1.len(), 1, "one picture: no label"); assert_eq!(b1[0]["type"], "image");
        assert!(claude_content(&format!("x\n\n[attachment: {}]", big.display())).len() == 1, "one too big: read by path, as before");
    }
    #[test] fn images_go_first_in_the_line_and_big_ones_stay_paths() {
        let r = tmp("img"); let ok = r.join("a.png"); std::fs::write(&ok, [1u8, 2, 3]).unwrap(); let big = r.join("b.png"); std::fs::write(&big, vec![0u8; INLINE_MAX as usize + 1]).unwrap(); let empty = r.join("c.png"); std::fs::write(&empty, b"").unwrap();
        let text = format!("hi\n\n[attachment: {}]\n[attachment: {}]\n[attachment: {}]", ok.display(), big.display(), empty.display());
        let imgs = read_images(&text); assert_eq!(imgs, vec![("image/png".to_string(), "AQID".to_string())]);
        let l: Value = serde_json::from_str(&claude_line(&text, &imgs, "U")).unwrap(); assert_eq!(l["uuid"], "U"); assert_eq!(l["message"]["content"][0]["type"], "image"); assert_eq!(l["message"]["content"][1]["text"], text.as_str());
    }
    #[test] fn inline_images_follow_first_mentions_and_paths_keep_their_numbers() {
        let r = tmp("inline");
        let (a, b) = (r.join("a.png"), r.join("b.jpg"));
        std::fs::write(&a, [1]).unwrap(); std::fs::write(&b, [2]).unwrap();
        let quote = "old [Image 1]";
        let text = format!("<in_reply_to msg=m chars={}>\n{quote}\n</in_reply_to>\n\nCompare [Image 2] with [Image 1] — fix [Image 2]\n\n[attachment: {}]\n[attachment: x.pdf]\n[attachment: {}]",
            quote.chars().count(), a.display(), b.display());
        let line: Value = serde_json::from_str(&claude_line_blocks(&text, "U", true)).unwrap();
        assert_eq!(line["priority"], "now");
        let blocks = line["message"]["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 5);
        assert!(blocks[0]["text"].as_str().unwrap().ends_with("Compare [Image 2]"));
        assert_eq!(blocks[1]["source"]["data"], "Ag==");
        assert_eq!(blocks[2]["text"], " with [Image 1]");
        assert_eq!(blocks[3]["source"]["data"], "AQ==");
        assert_eq!(blocks[4]["text"], format!(" — fix [Image 2]\n[Image 1] [attachment: {}]\n[attachment: x.pdf]\n[Image 2] [attachment: {}]", a.display(), b.display()));
        let (prompt, images) = driver_input(text);
        assert_eq!(images, [a.to_string_lossy(), b.to_string_lossy()]);
        assert!(prompt.ends_with(&format!("[Image 1] [attachment: {}]\n[attachment: x.pdf]\n[Image 2] [attachment: {}]", a.display(), b.display())));
    }
    #[test] fn unavailable_inline_image_keeps_its_place() {
        let b = claude_content("See [Image 1] here\n\n[attachment: /missing/one.png]");
        assert_eq!(b[0]["text"], "See [Image 1]");
        assert_eq!(b[1]["text"], " (read from /missing/one.png)");
        assert_eq!(b[2]["text"], " here\n[Image 1] [attachment: /missing/one.png]");
    }
    #[test] fn video_attachments_stay_paths_and_are_never_inlined_as_images() {
        let r = tmp("vid");
        let paths: Vec<_> = ["clip.mp4", "demo.mov", "rec.webm", "short.m4v"].iter().map(|n| {
            let p = r.join(n); std::fs::write(&p, b"\x00\x00\x00\x18ftypmp42").unwrap(); p
        }).collect();
        let text = format!("watch these\n\n{}", paths.iter().map(|p| format!("[attachment: {}]", p.display())).collect::<Vec<_>>().join("\n"));
        assert_eq!(att_paths(&text).len(), 4);
        for p in &paths { assert_eq!(mime(&p.to_string_lossy()), ""); }
        assert!(read_images(&text).is_empty(), "videos must never be base64-inlined as images");
        assert!(claude_content(&text).len() == 1, "videos must never produce image content blocks");
    }
}
