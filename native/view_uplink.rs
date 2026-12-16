//! Negotiated desktop CBOR. The 0xff marker cannot start a CBOR map.
//! A plain frame never changes either dictionary.
#[path = "wire_stream.rs"]
mod stream;
use serde_json::Value;
const MARK: u8 = 255;
const MAX: usize = 256 << 10;
fn arg(out: &mut Vec<u8>, major: u8, n: u32) {
    let h = major << 5;
    match n {
        0..=23 => out.push(h | n as u8),
        24..=255 => out.extend([h | 24, n as u8]),
        256..=65535 => {
            out.push(h | 25);
            out.extend((n as u16).to_be_bytes());
        }
        _ => {
            out.push(h | 26);
            out.extend(n.to_be_bytes());
        }
    }
}
pub fn encode(value: &Value) -> Vec<u8> {
    fn text(s: &str, out: &mut Vec<u8>) {
        arg(out, 3, s.len() as u32);
        out.extend_from_slice(s.as_bytes());
    }
    fn go(v: &Value, out: &mut Vec<u8>) {
        match v {
            Value::Null => out.push(246),
            Value::Bool(b) => out.push(if *b { 245 } else { 244 }),
            Value::Number(n) => {
                if let Some(n) = n.as_u64().filter(|n| *n <= u32::MAX as u64) {
                    arg(out, 0, n as u32)
                } else {
                    out.push(199);
                    text(&n.to_string(), out);
                }
            }
            Value::String(s) => text(s, out),
            Value::Array(xs) => {
                arg(out, 4, xs.len() as u32);
                for x in xs {
                    go(x, out);
                }
            }
            Value::Object(xs) => {
                arg(out, 5, xs.len() as u32);
                for (k, v) in xs {
                    text(k, out);
                    go(v, out);
                }
            }
        }
    }
    let mut bytes = Vec::new();
    go(value, &mut bytes);
    bytes
}

fn put(mut n: usize, out: &mut Vec<u8>) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7
    }
    out.push(n as u8);
}
fn take(b: &mut &[u8]) -> Option<usize> {
    let mut n = 0;
    for shift in (0..32).step_by(7) {
        let v = *b.split_off_first()?;
        if shift == 28 && v > 15 {
            return None;
        }
        n |= usize::from(v & 127) << shift;
        if v < 128 {
            return Some(n);
        }
    }
    None
}
fn next(v: &mut Value) -> Option<()> {
    *v = if let Some(s) = v.as_str() {
        s.parse::<u64>().ok()?.checked_add(1)?.to_string().into()
    } else {
        v.as_u64()?.checked_add(1)?.into()
    };
    Some(())
}
fn prediction(last: &[u8]) -> Option<Value> {
    if last.first()? >> 5 != 5 {
        return None;
    }
    let mut v = super::uplink_value(last)?;
    if v["m"] != "view.update" || encode(&v) != last {
        return None;
    }
    next(v.get_mut("id")?)?;
    next(v.pointer_mut("/p/requestRevision")?)?;
    if let Some(t) = v.pointer_mut("/p/viewDelta/token") {
        next(t)?
    }
    Some(v)
}
fn draft(v: &mut Value) -> Option<&mut Value> {
    let session = v.pointer_mut("/p/session")?;
    let id = session["sel"].as_str()?.to_owned();
    session.get_mut("drafts")?.get_mut(id)
}
fn append(mut v: Value, bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.is_empty() {
        let d = draft(&mut v)?;
        *d = (d.as_str()?.to_owned() + std::str::from_utf8(bytes).ok()?).into();
    }
    let out = encode(&v);
    (out.len() <= MAX).then_some(out)
}
fn edit(last: &[u8], raw: &[u8]) -> Option<Vec<u8>> {
    let mut v = prediction(last)?;
    if encode(&v) == raw {
        return Some(vec![]);
    }
    let mut target = super::uplink_value(raw)?;
    let diff = draft(&mut target)?
        .as_str()?
        .strip_prefix(draft(&mut v)?.as_str()?)?
        .as_bytes();
    (append(v, diff)? == raw).then(|| diff.to_vec())
}
#[derive(Default)]
pub struct Encoder {
    stream: stream::Writer,
    next: u32,
    last: Vec<u8>,
}
impl Encoder {
    pub fn frame(&mut self, input: &[u8]) -> Option<Vec<u8>> {
        if !(128..=MAX).contains(&input.len()) {
            return Some(input.to_vec());
        }
        let mut out = vec![MARK];
        put(self.next as usize, &mut out);
        if let Some(change) = edit(&self.last, input).filter(|x| x.len() + 12 < input.len()) {
            put(change.len() * 2 + 1, &mut out);
            out.extend(change);
        } else if let Some((tag, data)) = self.stream.trial(input, input.len() - 12) {
            put(tag * 2, &mut out);
            out.extend(data);
        } else {
            return Some(input.to_vec());
        }
        self.last = input.to_vec();
        self.next = self.next.wrapping_add(1);
        Some(out)
    }
}
#[derive(Default)]
pub struct Decoder {
    stream: stream::Reader,
    next: u32,
    last: Vec<u8>,
}
impl Decoder {
    pub fn frame(&mut self, b: &[u8]) -> Option<Vec<u8>> {
        if b.first() != Some(&MARK) {
            return Some(b.to_vec());
        }
        let mut data = &b[1..];
        if take(&mut data)? != self.next as usize {
            return None;
        }
        let tag = take(&mut data)?;
        let out = if tag & 1 != 0 {
            if data.len() != tag >> 1 || data.len() > MAX {
                return None;
            }
            append(prediction(&self.last)?, data)?
        } else {
            self.stream.read(tag >> 1, data, MAX)?
        };
        if out.len() < 128 {
            return None;
        }
        self.next = self.next.wrapping_add(1);
        self.last = out.clone();
        Some(out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_sequence_is_scoped_to_one_socket() {
        let mut tx = Encoder::default();
        let mut rx = Decoder::default();
        let a = tx.frame(&[12; 2048]).unwrap();
        let b = tx.frame(&[42; 2048]).unwrap();
        assert!(rx.frame(&b).is_none());
        assert_eq!(rx.frame(&a).unwrap(), vec![12; 2048]);
        assert!(rx.frame(&a).is_none());
        assert_eq!(rx.frame(&b).unwrap(), vec![42; 2048]);
        assert!(Decoder::default().frame(&a[..a.len() - 1]).is_none());
        let mut bad = a;
        bad[2..5].fill(0xff);
        assert!(Decoder::default().frame(&bad).is_none());
        let mut seed = 1u32;
        for n in [2, 127, 128, 4096, MAX, MAX + 1] {
            let input = (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    (seed >> 24) as u8
                })
                .collect::<Vec<_>>();
            let frame = tx.frame(&input).unwrap();
            assert!(frame.len() <= n);
            assert_eq!(rx.frame(&frame).unwrap(), input);
        }
    }
}
