//! Retain the viewer's delta-coded mesh after the in-memory LRU evicts it or the hub restarts.
//! 64 direct-mapped slots cap disk use at 1 GiB without an index or a sweep. Writers replace
//! one whole file. A collision, corrupt record or incompatible recipe is just a cache miss.
use super::super::plot::{Short, Solid};
use super::{solid, stepglb, Plot};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

const MAX_RECORD: usize = 16 << 20;

pub(super) struct Slot {
    pub(super) file: String,
    key: [u8; 32],
}

impl Slot {
    pub(super) fn new(out: &str, rev: &str, step: bool) -> Self {
        // Bump when plot_of's interpretation, thinning or wire representation changes.
        let mut hash = Sha256::new();
        hash.update(b"solid-plot-v1");
        hash.update([step as u8]);
        hash.update(out.as_bytes());
        hash.update([0]);
        hash.update(rev.as_bytes());
        let key: [u8; 32] = hash.finalize().into();
        let file = stepglb::cache_file(&format!("plot-{:02x}.bin", key[0] % 64));
        Self { file, key }
    }

    pub(super) fn load(&self) -> Option<Plot> {
        let mut f = std::fs::File::open(&self.file).ok()?;
        let len = usize::try_from(f.metadata().ok()?.len()).ok()?;
        if !(36..=MAX_RECORD).contains(&len) {
            return None;
        }
        let mut key = [0; 32];
        f.read_exact(&mut key).ok()?;
        if key != self.key {
            return None;
        }
        let mut data = vec![0; len - 32];
        f.read_exact(&mut data).ok()?;
        let (mut payload, crc) = data.split_at(data.len() - 4);
        if crc32fast::hash(payload).to_le_bytes() != crc {
            return None;
        }
        let n = word(&mut payload)?;
        if n == 0 || n as usize > solid::STEP_TRIS {
            return None;
        }
        let mut b = [0; 6];
        for x in &mut b {
            *x = word(&mut payload)?;
        }
        let d = field(&mut payload)?;
        let faces = field(&mut payload)?;
        let short = if payload.is_empty() {
            None
        } else {
            Some(Box::new(Short {
                n: word(&mut payload)?,
                d: field(&mut payload)?,
                faces: field(&mut payload)?,
                same: field(&mut payload)?,
            }))
        };
        if !payload.is_empty() || d.len() < n as usize * 10 {
            return None;
        }
        Some(solid::plot(Some(Solid {
            n,
            b,
            d,
            faces,
            short,
            without: "",
        })))
    }

    // Persistence is optional. Share the LRU entry and let a busy writer drop work
    // instead of holding up the first frame or retaining an unbounded backlog.
    pub(super) fn enqueue(self, plot: std::sync::Arc<Plot>) {
        use std::sync::{mpsc, Arc, OnceLock};
        type Job = (Slot, Arc<Plot>);
        static WRITER: OnceLock<mpsc::SyncSender<Job>> = OnceLock::new();
        if super::plot_approx_bytes(&plot) > MAX_RECORD { return }
        let writer = WRITER.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<Job>(1);
            let _ = std::thread::Builder::new().name("plot-cache".into()).spawn(move || {
                for (slot, plot) in rx { slot.store(&plot); }
            });
            tx
        });
        let _ = writer.try_send((self, plot));
    }

    pub(super) fn store(&self, plot: &Plot) {
        let Some(s) = &plot.solid else { return };
        let bytes = super::plot_approx_bytes(plot);
        if bytes > MAX_RECORD || !s.without.is_empty() {
            return;
        }
        let mut data = Vec::with_capacity(bytes);
        data.extend(self.key);
        data.extend(s.n.to_le_bytes());
        for x in s.b {
            data.extend(x.to_le_bytes());
        }
        append(&mut data, &s.d);
        append(&mut data, &s.faces);
        if let Some(sh) = &s.short {
            data.extend(sh.n.to_le_bytes());
            append(&mut data, &sh.d);
            append(&mut data, &sh.faces);
            append(&mut data, &sh.same);
        }
        data.extend(crc32fast::hash(&data[32..]).to_le_bytes());
        let Some(parent) = std::path::Path::new(&self.file).parent() else {
            return;
        };
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
        let Ok(dir) = stepglb::stage(&self.file, "plot-") else {
            return;
        };
        let tmp = dir.join("record");
        if std::fs::File::create(&tmp)
            .and_then(|mut f| f.write_all(&data))
            .is_ok()
        {
            let _ = crate::plat::fs::rename(&tmp, &self.file);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn append(data: &mut Vec<u8>, field: &[u8]) {
    data.extend((field.len() as u32).to_le_bytes());
    data.extend_from_slice(field);
}

fn word(data: &mut &[u8]) -> Option<u32> {
    let (bytes, rest) = data.split_at_checked(4)?;
    *data = rest;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn field(data: &mut &[u8]) -> Option<Vec<u8>> {
    let len = word(data)? as usize;
    let (bytes, rest) = data.split_at_checked(len)?;
    *data = rest;
    Some(bytes.to_vec())
}
