//! Backplane (PATCH.md): path vertices that stay on the GPU between frames.
//!
//! A path that is painted again (`Window::paint_path_zoomed`) shares its vertices with the one of the frame before, so a
//! board of millions of vertices needs nothing sent but where it is now. Vertices are kept from the first frame on when
//! someone besides the frame's scene holds them, which nobody does for a path made anew each frame, and they go when
//! their owner has dropped them.

use crate::{Path, PathVertex, Pixels, ScaledPixels};
use blade_graphics as gpu;
use collections::FxHashMap;
use gpu::traits::{ResourceDevice as _, TransferEncoder as _};
use std::sync::{Arc, Weak};

type Vertices = Vec<PathVertex<Pixels>>;

const VERTEX: u64 = 16;
/// Vertices in a page. A path with more has a page to itself.
const PAGE: u32 = 1 << 20;
/// A frame with fewer is sent whole, as it always was.
const FEW: usize = 20_000;
/// Vertices sent in one frame at most: 64 MB. The rest follow with the next frames.
const SENT: u64 = 1 << 22;
/// Vertices held at most: 512 MB. What does not fit is sent every frame.
const HELD: u64 = crate::Window::KEPT_VERTICES as u64;
/// Buffers of a kind that wait to be used again, as each zoom replaces the whole picture: making one takes milliseconds.
const SPARE: usize = 4;

struct Kept {
    /// Never upgraded to be read, but while it lives nothing else can have the address that names it.
    owner: Weak<Vertices>,
    count: u32,
    at: Option<(usize, u32)>,
    seen: bool,
}

struct Page {
    buffer: gpu::Buffer,
    size: u32,
    used: u32,
    live: u32,
}

struct Old {
    buffer: gpu::Buffer,
    /// In vertices.
    size: u32,
    staging: bool,
    done: u64,
}

#[derive(Default)]
pub(super) struct KeptVertices {
    kept: FxHashMap<usize, Kept>,
    pages: Vec<Option<Page>>,
    /// The last page made.
    last: usize,
    /// Buffers no longer drawn from, and the frame from which on the GPU is done with them.
    old: Vec<Old>,
    frame: u64,
    /// Where the vertices of each path of the frame are.
    places: Vec<Option<(usize, u32)>>,
}

impl KeptVertices {
    /// The page and first vertex of the frame's path, when the GPU has them.
    pub(super) fn place(&self, path: usize) -> Option<(usize, u32)> {
        self.places.get(path).copied().flatten()
    }

    pub(super) fn page(&self, page: usize) -> Option<gpu::BufferPiece> {
        Some(self.pages.get(page)?.as_ref()?.buffer.into())
    }

    /// Once a frame, before its passes.
    pub(super) fn prepare(
        &mut self,
        gpu: &gpu::Context,
        encoder: &mut gpu::CommandEncoder,
        paths: &[Path<ScaledPixels>],
        ahead: &[Arc<Vertices>],
    ) {
        const { assert!(size_of::<PathVertex<Pixels>>() as u64 == VERTEX) };
        let start = std::time::Instant::now();
        self.frame += 1;
        self.forget();
        self.trim(gpu);
        self.places.clear();
        if ahead.is_empty() && paths.iter().map(|path| path.vertices.len()).sum::<usize>() < FEW {
            return;
        }
        let mut sent: Vec<(usize, u32, &Arc<Vertices>)> = Vec::new();
        let mut total = 0;
        // Those sent ahead come first: once their turn is over they are not offered again before they are drawn.
        for (vertices, drawn) in ahead.iter().map(|v| (v, false)).chain(paths.iter().map(|p| (&p.vertices, true))) {
            let count = vertices.len() as u32;
            let mut at = None;
            if count > 0 {
                let kept = self.kept.entry(Arc::as_ptr(vertices) as usize).or_insert_with(|| Kept {
                    owner: Arc::downgrade(vertices),
                    count,
                    at: None,
                    seen: false,
                });
                let lasting = kept.seen || Arc::strong_count(vertices) > 1;
                kept.seen = true;
                if lasting && kept.at.is_none() && total + count as u64 <= SENT.max(count as u64) {
                    kept.at = room(&mut self.pages, &mut self.last, &mut self.old, self.frame, gpu, count);
                    if let Some((page, start)) = kept.at {
                        sent.push((page, start, vertices));
                        total += count as u64;
                    }
                }
                at = kept.at;
            }
            if drawn {
                self.places.push(at);
            }
        }
        if sent.is_empty() {
            return;
        }
        let placed = start.elapsed();
        let (staging, size) = spare(&mut self.old, true, total as u32, self.frame).unwrap_or_else(|| {
            let size = (total as u32).next_power_of_two();
            let desc = gpu::BufferDesc { name: "path vertices to keep", size: size as u64 * VERTEX, memory: gpu::Memory::Upload };
            (gpu.create_buffer(desc), size)
        });
        let mut pass = encoder.transfer("keep path vertices");
        let mut copy = |page: usize, start: u32, from: u64, count: u64| {
            if let Some(page) = self.pages[page].as_ref() {
                pass.copy_buffer_to_buffer(staging.at(from * VERTEX), page.buffer.at(start as u64 * VERTEX), count * VERTEX);
            }
        };
        // (paths laid one after the other in a page go as one)
        let (mut run, mut from, mut length) = ((sent[0].0, sent[0].1), 0, 0);
        for (page, start, vertices) in sent {
            let count = vertices.len();
            // SAFETY: the buffer holds `total` vertices, `from + length + count` of them at most, and a vertex is
            // four `f32` in a `repr(C)` struct.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    vertices.as_ptr() as *const u8,
                    staging.data().add(((from + length) * VERTEX) as usize),
                    count * VERTEX as usize,
                );
            }
            if (page, start as u64) != (run.0, run.1 as u64 + length) {
                copy(run.0, run.1, from, length);
                run = (page, start);
                from += length;
                length = 0;
            }
            length += count as u64;
        }
        copy(run.0, run.1, from, length);
        drop(pass);
        gpu.sync_buffer(staging);
        static PROFILE: std::sync::LazyLock<bool> =
            std::sync::LazyLock::new(|| std::env::var_os("KB_PROFILE_GPU").is_some());
        if *PROFILE {
            let live: u64 = self.pages.iter().flatten().map(|page| page.live as u64).sum();
            eprintln!("kept vertices: {total} sent, {live} on the GPU in {} slots, {} paths, places {placed:?}, all {:?}", self.pages.len(), paths.len(), start.elapsed());
        }
        self.old.push(Old { buffer: staging, size, staging: true, done: self.frame + 2 });
    }

    /// Lets go of the vertices whose owners are gone, and of the pages with none left.
    fn forget(&mut self) {
        let pages = &mut self.pages;
        self.kept.retain(|_, kept| {
            if kept.owner.strong_count() > 0 {
                return true;
            }
            if let Some(page) = kept.at.and_then(|(page, _)| pages[page].as_mut()) {
                page.live -= kept.count;
            }
            false
        });
        // Mostly holes: start again, the next frame sends what is still drawn. A page with nothing left goes in any
        // case: the last picture's, when the next one has taken its place, say nothing of how the others are filled.
        let size: u64 = pages.iter().flatten().filter(|page| page.live > 0).map(|page| page.used as u64).sum();
        let live: u64 = pages.iter().flatten().map(|page| page.live as u64).sum();
        let again = size > 2 * live && size > 4 * PAGE as u64;
        if again {
            self.kept.values_mut().for_each(|kept| kept.at = None);
        }
        for slot in pages {
            if slot.as_ref().is_some_and(|page| again || page.live == 0) {
                // The last frame may be drawing from it still, and is done when this one has been submitted.
                self.old.extend(slot.take().map(|page| Old { buffer: page.buffer, size: page.size, staging: false, done: self.frame + 1 }));
            }
        }
        while self.pages.last().is_some_and(Option::is_none) {
            self.pages.pop();
        }
    }

    /// Destroys what nobody reads any more but for a few of the newest.
    fn trim(&mut self, gpu: &gpu::Context) {
        let mut spares = [0; 2];
        for i in (0..self.old.len()).rev() {
            let old = &self.old[i];
            let spares = &mut spares[old.staging as usize];
            *spares += 1;
            if old.done <= self.frame && (*spares > SPARE || old.size as u64 > SENT) {
                gpu.destroy_buffer(self.old.remove(i).buffer);
            }
        }
    }

    pub(super) fn destroy(&mut self, gpu: &gpu::Context) {
        for page in self.pages.drain(..).flatten() {
            gpu.destroy_buffer(page.buffer);
        }
        for old in self.old.drain(..) {
            gpu.destroy_buffer(old.buffer);
        }
        self.kept.clear();
        self.places.clear();
    }
}

/// A buffer to use again, with room for `count` vertices, and its size.
fn spare(old: &mut Vec<Old>, staging: bool, count: u32, frame: u64) -> Option<(gpu::Buffer, u32)> {
    let i = old.iter().position(|old| old.staging == staging && old.done <= frame && old.size >= count)?;
    let old = old.remove(i);
    Some((old.buffer, old.size))
}

/// Puts a page where one has gone, or behind the others. Each picture's pages are made before the last one's go, so
/// without this the list would only grow.
fn put(pages: &mut Vec<Option<Page>>, page: Page) -> usize {
    let i = pages.iter().position(Option::is_none).unwrap_or(pages.len());
    if i == pages.len() {
        pages.push(None);
    }
    pages[i] = Some(page);
    i
}

fn room(pages: &mut Vec<Option<Page>>, last: &mut usize, old: &mut Vec<Old>, frame: u64, gpu: &gpu::Context, count: u32) -> Option<(usize, u32)> {
    // The last page made has the room if any has: looking through them all costs more than the holes it would fill.
    if let Some(Some(page)) = pages.get_mut(*last) {
        if page.size - page.used >= count {
            page.used += count;
            page.live += count;
            return Some((*last, page.used - count));
        }
    }
    let size = count.max(PAGE);
    let held: u64 = pages.iter().flatten().map(|page| page.size as u64).sum();
    if held + size as u64 > HELD {
        return None;
    }
    let (buffer, size) = spare(old, false, size, frame).unwrap_or_else(|| {
        let desc = gpu::BufferDesc { name: "kept path vertices", size: size as u64 * VERTEX, memory: gpu::Memory::Device };
        (gpu.create_buffer(desc), size)
    });
    *last = put(pages, Page { buffer, size, used: count, live: count });
    Some((*last, 0))
}
