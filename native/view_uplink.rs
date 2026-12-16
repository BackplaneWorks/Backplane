//! Negotiated desktop-to-hub CBOR compression. A fresh compressor per socket,
//! raw DEFLATE, sync flush per request. The initial 0xff is never a CBOR map.
//! Small frames stay plain and do not advance either stream.
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
const MARK: u8 = 0xff;
const MAX: usize = 256 << 10; // Leave ample headroom under the 512 KiB socket cap.

pub struct Encoder {
    stream: Compress,
    next: u32,
}
impl Default for Encoder {
    fn default() -> Self {
        Self {
            stream: Compress::new(Compression::default(), false),
            next: 0,
        }
    }
}
impl Encoder {
    pub fn frame(&mut self, input: &[u8]) -> Option<Vec<u8>> {
        if !(128..=MAX).contains(&input.len()) {
            return Some(input.to_vec());
        }
        let mut out = Vec::with_capacity(input.len() + 1024);
        out.push(MARK);
        // Unsigned LEB128 sequence followed by a 3-byte little-endian length.
        let mut n = self.next;
        while n >= 128 {
            out.push((n as u8) | 128);
            n >>= 7;
        }
        out.push(n as u8);
        out.extend(&(input.len() as u32).to_le_bytes()[..3]);
        let start = self.stream.total_in();
        loop {
            let used = (self.stream.total_in() - start) as usize;
            out.reserve(1024);
            let before = out.len();
            let status = self
                .stream
                .compress_vec(&input[used..], &mut out, FlushCompress::Sync)
                .ok()?;
            let done = (self.stream.total_in() - start) as usize;
            if status == Status::StreamEnd || out.len() > 512 << 10 {
                return None;
            }
            if done == input.len() && out.len() < out.capacity() {
                break;
            }
            if used == done && out.len() == before {
                return None;
            }
        }
        if !out.ends_with(&[0, 0, 255, 255]) {
            return None;
        }
        self.next = self.next.wrapping_add(1);
        Some(out)
    }
}

pub struct Decoder {
    stream: Decompress,
    next: u32,
}
impl Default for Decoder {
    fn default() -> Self {
        Self {
            stream: Decompress::new(false),
            next: 0,
        }
    }
}
impl Decoder {
    /// Reject a missing, truncated or oversized request before dispatch.
    /// A failed stream must be discarded with the connection.
    pub fn frame(&mut self, b: &[u8]) -> Option<Vec<u8>> {
        if b.first() != Some(&MARK) {
            return Some(b.to_vec());
        }
        let mut seq = 0u32;
        let mut data = &b[1..];
        for shift in (0..32).step_by(7) {
            let x = *data.split_off_first()?;
            if shift == 28 && x > 15 {
                return None;
            }
            seq |= ((x & 127) as u32) << shift;
            if x < 128 {
                break;
            }
        }
        let len = data.split_off(..3)?;
        let n = u32::from_le_bytes([len[0], len[1], len[2], 0]) as usize;
        if seq != self.next || !(128..=MAX).contains(&n) || !data.ends_with(&[0, 0, 255, 255]) {
            return None;
        }
        let mut out = vec![0; n + 1];
        let (i, o) = (self.stream.total_in(), self.stream.total_out());
        if self
            .stream
            .decompress(data, &mut out, FlushDecompress::Sync)
            .ok()?
            == Status::StreamEnd
            || self.stream.total_in() - i != data.len() as u64
            || self.stream.total_out() - o != n as u64
        {
            return None;
        }
        out.pop();
        self.next = self.next.wrapping_add(1);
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
            assert_eq!(rx.frame(&frame).unwrap(), input);
        }
    }
}
