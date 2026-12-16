//! Browser JSON patch/1. Literal, sparse replacements, or sparse corrections
//! to linear byte prediction from the previous two messages. No JSON parsing
//! or number conversion in this layer. Plain text leaves the patch history alone.
const LIMIT: usize = 256 << 10;
#[derive(Default)]
pub(crate) struct History {
    last: Vec<u8>,
    older: Vec<u8>,
    seq: u8,
}
impl History {
    pub(crate) fn remember(&mut self, raw: &[u8]) {
        self.older = std::mem::take(&mut self.last);
        if raw.len() <= LIMIT {
            self.last = raw.to_vec()
        }
        self.seq = self.seq.wrapping_add(1)
    }
    fn predicted(&self, i: usize, linear: bool) -> u8 {
        let x = self.last[i];
        if linear {
            x.wrapping_add(x.wrapping_sub(self.older[i]))
        } else {
            x
        }
    }
    // For changed lengths, resynchronize on the next eight matching bytes.
    // The one-byte insert / delete / replace operations are then deflated.
    fn splice(&self, raw: &[u8]) -> Option<Vec<u8>> {
        let old = self.last.as_slice();
        if old.is_empty()
            || raw.len() > LIMIT
            || raw.len() < 128
            || old.len().abs_diff(raw.len()) > 128
        {
            return None;
        }
        let mut out = vec![3, self.seq];
        let (mut a, mut b) = (0, 0);
        while a < old.len() || b < raw.len() {
            let same = old[a..]
                .iter()
                .zip(&raw[b..])
                .take_while(|(x, y)| x == y)
                .count();
            a += same;
            b += same;
            if a == old.len() && b == raw.len() {
                break;
            }
            let aligns = |x: usize, y: usize| {
                old.get(x..x + 8)
                    .is_some_and(|r| Some(r) == raw.get(y..y + 8))
            };
            let op = if a == old.len() || aligns(a, b + 1) {
                1
            } else if b == raw.len() || aligns(a + 1, b) {
                2
            } else {
                0
            };
            let mut n = (same << 2) | op;
            while n >= 128 {
                out.push(n as u8 | 128);
                n >>= 7
            }
            out.push(n as u8);
            if op != 1 {
                a += 1
            }
            if op != 2 {
                out.push(raw[b]);
                b += 1
            }
            if out.len() >= 512.min(raw.len() / 2) {
                return None;
            }
        }
        Some(out)
    }
    pub fn patch(&mut self, raw: &[u8], reply: bool) -> Option<Vec<u8>> {
        let mut best = None;
        if raw.len() == self.last.len() && !raw.is_empty() {
            let mut limit = raw.len().min(512);
            for linear in [false, true] {
                if linear && self.older.len() != raw.len() {
                    continue;
                }
                let mut out = vec![1 + linear as u8, self.seq];
                let mut pos = 0;
                for (i, &x) in raw.iter().enumerate() {
                    if x != self.predicted(i, linear) {
                        let mut gap = i - pos;
                        while gap >= 128 {
                            out.push(gap as u8 | 128);
                            gap >>= 7
                        }
                        out.extend([gap as u8, x]);
                        pos = i + 1;
                        if out.len() >= limit {
                            break;
                        }
                    }
                }
                if out.len() < limit {
                    limit = out.len();
                    best = Some(out)
                }
            }
        }
        if reply && raw.len() != self.last.len() {
            best = self.splice(raw)
        }
        self.remember(raw);
        best
    }
    pub fn restore(&mut self, mut b: &[u8]) -> Option<Vec<u8>> {
        let mode = *b.split_off_first()?;
        if *b.split_off_first()? != self.seq || mode > 2 {
            return None;
        }
        let out = if mode == 0 {
            if b.len() > LIMIT {
                return None;
            }
            b.to_vec()
        } else {
            if self.last.is_empty() || mode == 2 && self.last.len() != self.older.len() {
                return None;
            }
            let mut out = (0..self.last.len())
                .map(|i| self.predicted(i, mode == 2))
                .collect::<Vec<_>>();
            let mut at = 0;
            while !b.is_empty() {
                let mut shift = 0;
                loop {
                    let x = *b.split_off_first()?;
                    at += usize::from(x & 127) << shift;
                    if x < 128 {
                        break;
                    }
                    shift += 7;
                    if shift > 14 {
                        return None;
                    }
                }
                *out.get_mut(at)? = *b.split_off_first()?;
                at += 1;
            }
            out
        };
        self.remember(&out);
        Some(out)
    }
    #[cfg(test)]
    pub fn delta(&mut self, mut b: &[u8]) -> Option<Vec<u8>> {
        if b.first() != Some(&3) {
            return self.restore(b);
        }
        b = &b[1..];
        if *b.split_off_first()? != self.seq {
            return None;
        }
        let mut base = self.last.as_slice();
        let mut out = Vec::new();
        while !b.is_empty() {
            let mut n = 0;
            for shift in [0, 7, 14] {
                let x = *b.split_off_first()?;
                n |= usize::from(x & 127) << shift;
                if x < 128 {
                    break;
                }
                if shift == 14 {
                    return None;
                }
            }
            out.extend_from_slice(base.split_off(..(n >> 2))?);
            if n & 3 == 3 {
                return None;
            }
            if n & 3 != 1 {
                base.split_off_first()?;
            }
            if n & 3 != 2 {
                out.push(*b.split_off_first()?)
            }
        }
        out.extend_from_slice(base);
        if out.len() > LIMIT {
            return None;
        }
        self.remember(&out);
        Some(out)
    }
    #[cfg(test)]
    pub fn request(&mut self, raw: &[u8]) -> Vec<u8> {
        let seq = self.seq;
        let mut out = vec![255];
        if let Some(delta) = self.patch(raw, false) {
            out.extend(delta)
        } else {
            out.extend([0, seq]);
            out.extend(raw)
        }
        out
    }
}
#[test]
fn byte_exact_with_wrapped_sequences_and_reordered_inputs() {
    let (mut tx, mut rx) = (History::default(), History::default());
    for i in 0..600 {
        let raw = format!(r#"{{"id":{i},"m":"thread.open","p":{{"thread":"λ"}}}}"#);
        let msg = tx.request(raw.as_bytes());
        assert_eq!(rx.restore(&msg[1..]).unwrap(), raw.as_bytes());
        assert!(rx.restore(&msg[1..]).is_none());
    }
    assert!(History::default().restore(&[1, 0]).is_none());
}

/// Shared Rust/TypeScript fixture. Compare production compressed bytes and
/// decode the exact requests sent by the browser, including a text request
/// that bypasses the 256 KiB dictionary and leaves its sequence unchanged.
#[test]
fn browser_patch_vectors() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("../../../../test/fixtures/json_patch.json")).unwrap();
    let mut z = super::z::Deflater::new();
    let mut replies = History::default();
    let mut requests = History::default();
    let mut client = History::default();
    let mut inflater = flate2::Decompress::new(false);
    let mut modes = Vec::new();
    for frame in vectors["frames"].as_array().unwrap() {
        let text = frame["text"]
            .as_str()
            .unwrap()
            .repeat(frame["repeat"].as_u64().unwrap() as usize);
        let raw = serde_json::json!({"text":text}).to_string().into_bytes();
        let bytes = hex::decode(frame["reply"].as_str().unwrap()).unwrap();
        assert_eq!(z.patched(&mut replies, &raw), bytes);
        assert_eq!(bytes[0], 7);
        let mut mode = (bytes[1], 0);
        let decoded = if matches!(bytes[1], 0 | 3) {
            let mut out = Vec::with_capacity(if bytes[1] == 0 { raw.len() + 1 } else { 513 });
            let start = inflater.total_in();
            inflater
                .decompress_vec(&bytes[2..], &mut out, flate2::FlushDecompress::Sync)
                .unwrap();
            assert_eq!(inflater.total_in() - start, bytes.len() as u64 - 2);
            if bytes[1] == 3 {
                assert!(out.len() <= 512);
                mode.1 = out[0];
                client.delta(&out).unwrap()
            } else {
                client.remember(&out);
                out
            }
        } else {
            client.restore(&bytes[1..]).unwrap()
        };
        assert_eq!(decoded, raw);
        modes.push(mode);
        if raw.len() > LIMIT {
            assert!(frame["request"].is_null());
        } else {
            let request = hex::decode(frame["request"].as_str().unwrap()).unwrap();
            assert_eq!(request[0], 255);
            assert_eq!(requests.restore(&request[1..]).unwrap(), raw);
        }
    }
    assert_eq!(
        modes,
        [
            (0, 0),
            (1, 0),
            (2, 0),
            (3, 1),
            (3, 2),
            (3, 3),
            (0, 0),
            (0, 0)
        ]
    );
    let overflow = super::z::Deflater::new().frame(&[0; 513]);
    assert_eq!(
        vectors["overflow"],
        format!("0703{}", hex::encode(overflow))
    );
}
