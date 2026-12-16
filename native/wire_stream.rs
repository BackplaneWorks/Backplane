//! One raw DEFLATE context per direction. A discarded trial resets the writer.
//! The following packet announces that reset in the low bit of its length.
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
const END: &[u8] = &[0, 0, 255, 255];
#[derive(Default)]
pub struct Writer(Option<Compress>);
#[derive(Default)]
pub struct Reader(Option<Decompress>);

impl Writer {
    pub fn trial(&mut self, input: &[u8], limit: usize) -> Option<(usize, Vec<u8>)> {
        let mut stream = self.0.take();
        let tag = input.len() * 2 + usize::from(stream.is_none());
        let z = stream.get_or_insert_with(|| Compress::new(Compression::default(), false));
        let start = z.total_in();
        let mut bytes = Vec::with_capacity(input.len() + input.len() / 8 + 1024);
        if z.compress_vec(input, &mut bytes, FlushCompress::Sync)
            .ok()?
            != Status::Ok
            || z.total_in() - start != input.len() as u64
            || bytes.len() == bytes.capacity()
            || !bytes.ends_with(END)
        {
            return None;
        }
        bytes.truncate(bytes.len() - END.len());
        if bytes.len() >= limit {
            return None;
        }
        self.0 = stream;
        Some((tag, bytes))
    }
}
impl Reader {
    pub fn read(&mut self, tag: usize, data: &[u8], cap: usize) -> Option<Vec<u8>> {
        let n = tag >> 1;
        if n == 0 || n > cap || data.is_empty() || data.len() >= n {
            return None;
        }
        if tag & 1 != 0 {
            self.0 = Some(Decompress::new(false));
        }
        let z = self.0.as_mut()?;
        let mut out = vec![0; n + 1];
        let (i, o) = (z.total_in(), z.total_out());
        let mut b = data.to_vec();
        b.extend_from_slice(END);
        if z.decompress(&b, &mut out, FlushDecompress::Sync).ok()? != Status::Ok
            || z.total_in() - i != b.len() as u64
            || z.total_out() - o != n as u64
        {
            return None;
        }
        out.pop();
        Some(out)
    }
}
