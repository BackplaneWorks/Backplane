//! Copy aligned runs from a staged file on the same link. Offsets refer only
//! to the immutable, hash-checked base. Insertions need no realignment.
use super::peerpack::{put, size};
use std::collections::HashMap;
const BLOCK: usize = 64;
const MAX: usize = super::farblob::MAX_RAW_PIECE;
pub(super) fn diff(base: &[u8], new: &[u8]) -> Option<Vec<u8>> {
    if base.len() > MAX
        || new.len() > MAX
        || new.len() <= 32768
        || base.len().abs_diff(new.len()) > new.len() / 4
    {
        return None;
    }
    let mut blocks = HashMap::new();
    for (i, block) in base.chunks_exact(BLOCK).enumerate() {
        blocks.entry(block).or_insert(i * BLOCK);
    }
    let mut out = vec![];
    let literal = |out: &mut Vec<u8>, b: &[u8]| {
        if !b.is_empty() {
            put(out, (b.len() * 2) as u64);
            out.extend_from_slice(b)
        }
    };
    let (mut start, mut i) = (0, 0);
    while i + BLOCK <= new.len() {
        if i - start + out.len() > new.len() / 10 {
            return None;
        }
        if let Some(&offset) = blocks.get(&new[i..i + BLOCK]) {
            literal(&mut out, &new[start..i]);
            let n = BLOCK
                + base[offset + BLOCK..]
                    .iter()
                    .zip(&new[i + BLOCK..])
                    .take_while(|(a, b)| a == b)
                    .count();
            put(&mut out, (n * 2 + 1) as u64);
            put(&mut out, offset as u64);
            i += n;
            start = i;
        } else {
            i += 1
        }
    }
    literal(&mut out, &new[start..]);
    (out.len() < new.len() / 10).then_some(out)
}
pub(super) fn apply(base: &[u8], mut patch: &[u8], len: usize) -> Option<Vec<u8>> {
    if len > MAX || base.len() > MAX || patch.len() > MAX {
        return None;
    }
    let mut out = Vec::with_capacity(len);
    while !patch.is_empty() {
        let tag = size(&mut patch)?;
        let n = tag >> 1;
        if n == 0 || n > len - out.len() {
            return None;
        }
        let data = if tag & 1 == 1 {
            let offset = size(&mut patch)?;
            base.get(offset..offset.checked_add(n)?)?
        } else {
            patch.split_off(..n)?
        };
        out.extend_from_slice(data);
    }
    (out.len() == len).then_some(out)
}
#[cfg(test)]
pub(super) const BOARD: &[u8] =
    include_bytes!("../../../../test/files/fixtures/plot/ecc83-pp.kicad_pcb");
#[cfg(test)]
pub(super) fn edited() -> Vec<u8> {
    // Library metadata refresh on the fixture in memory. Preserve geometry.
    let mut changed = 0;
    let mut out = String::new();
    for line in std::str::from_utf8(BOARD).unwrap().split_inclusive('\n') {
        if changed < 20
            && (line.trim_start().starts_with("(descr ") || line.trim_start().starts_with("(tags "))
        {
            if let Some(prefix) = line.strip_suffix("\")\n") {
                let tag = super::farblob::sha256_hex(prefix.as_bytes());
                out += &format!(
                    "{prefix} through-hole assembly library reference {} revision B\")\n",
                    &tag[..16]
                );
                changed += 1;
                continue;
            }
        }
        out.push_str(line);
    }
    assert_eq!(changed, 20);
    assert!((1024..=2048).contains(&(out.len() - BOARD.len())));
    out.into_bytes()
}
#[test]
fn bounded_copy_and_insert() {
    let edit = edited();
    let patch = diff(BOARD, &edit).unwrap();
    assert_eq!(apply(BOARD, &patch, edit.len()).unwrap(), edit);
    assert!(apply(BOARD, &patch[..patch.len() - 1], edit.len()).is_none());
    assert!(apply(BOARD, &patch, MAX + 1).is_none());
    assert!(
        apply(
            BOARD,
            &[3, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1],
            1
        )
        .is_none()
    );
    assert!(apply(BOARD, &[0], 0).is_none());
}
