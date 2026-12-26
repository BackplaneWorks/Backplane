//! Backplane (PATCH.md): path vertices that stay on the GPU between frames, as `blade/kept_vertices.rs` does on Linux.
//!
//! Metal retains the buffers a command buffer draws from until it has run, and a place in a page is written once, so
//! neither a wait nor a copy pass is needed here.

use crate::{Path, PathVertex, Pixels, ScaledPixels};
use collections::FxHashMap;
use metal::MTLResourceOptions;
use std::sync::{Arc, Weak};

type Vertices = Vec<PathVertex<Pixels>>;

const VERTEX: u64 = 16;
/// Vertices in a page. A path with more has a page to itself.
const PAGE: u64 = 1 << 20;
/// A frame with fewer keeps none.
const FEW: usize = 20_000;
/// Vertices held at most: 512 MB. What does not fit is sent every frame.
const HELD: u64 = crate::Window::KEPT_VERTICES as u64;
/// Vertices in a buffer made for one frame: 256 MB, unless a single path has more.
const SENT: u64 = 1 << 24;

struct Kept {
    /// Never upgraded to be read, but while it lives nothing else can have the address that names it.
    owner: Weak<Vertices>,
    count: u64,
    at: Option<(usize, u64)>,
    seen: bool,
}

struct Page {
    buffer: metal::Buffer,
    size: u64,
    used: u64,
    live: u64,
}

#[derive(Default)]
pub(super) struct KeptVertices {
    kept: FxHashMap<usize, Kept>,
    pages: Vec<Option<Page>>,
    /// The last page made.
    last: usize,
    /// Where the vertices of each path of the frame are.
    places: Vec<Option<(usize, u64)>>,
}

impl KeptVertices {
    /// The page and first vertex of the frame's path, when it is kept.
    pub(super) fn place(&self, path: usize) -> Option<(usize, u64)> {
        self.places.get(path).copied().flatten()
    }

    pub(super) fn page(&self, page: usize) -> Option<&metal::BufferRef> {
        Some(&self.pages.get(page)?.as_ref()?.buffer)
    }

    /// Buffers with the vertices of those of `paths` that are not kept, and where each of these has its own. `first` is
    /// their place in the scene. A buffer ends between two paths, before it is larger than the device allows.
    pub(super) fn fresh(&self, device: &metal::Device, paths: &[Path<ScaledPixels>], first: usize) -> (Vec<metal::Buffer>, Vec<Option<(usize, u64)>>) {
        let most = (device.max_buffer_length() / VERTEX).min(SENT);
        let mut sizes: Vec<u64> = Vec::new();
        let places: Vec<_> = paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let count = path.vertices.len() as u64;
                if count == 0 || self.place(first + i).is_some() {
                    return None;
                }
                if count * VERTEX > device.max_buffer_length() {
                    log::error!("a path of {count} vertices is more than a buffer of this device holds");
                    return None;
                }
                if sizes.last().is_none_or(|size| size + count > most) {
                    sizes.push(0);
                }
                let start = *sizes.last()?;
                *sizes.last_mut()? += count;
                Some((sizes.len() - 1, start))
            })
            .collect();
        let buffers: Vec<_> = sizes
            .iter()
            .map(|size| device.new_buffer(size * VERTEX, MTLResourceOptions::StorageModeShared))
            .collect();
        for (path, place) in paths.iter().zip(&places) {
            if let Some((buffer, start)) = *place {
                write(&buffers[buffer], start, &path.vertices);
            }
        }
        static PROFILE: std::sync::LazyLock<bool> =
            std::sync::LazyLock::new(|| std::env::var_os("KB_PROFILE_GPU").is_some());
        if *PROFILE {
            let kept: u64 = self.pages.iter().flatten().map(|page| page.live).sum();
            let largest = paths.iter().map(|path| path.vertices.len()).max();
            eprintln!(
                "path vertices: {} sent for this batch in {} buffers, {kept} kept, {} paths, largest {largest:?}; a buffer holds {}",
                sizes.iter().sum::<u64>(),
                sizes.len(),
                paths.len(),
                device.max_buffer_length() / VERTEX,
            );
        }
        (buffers, places)
    }

    /// Once a frame, before its passes.
    pub(super) fn prepare(&mut self, device: &metal::Device, paths: &[Path<ScaledPixels>], ahead: &[Arc<Vertices>]) {
        const { assert!(size_of::<PathVertex<Pixels>>() as u64 == VERTEX) };
        self.forget();
        self.places.clear();
        if ahead.is_empty() && paths.iter().map(|path| path.vertices.len()).sum::<usize>() < FEW {
            return;
        }
        for (vertices, drawn) in ahead.iter().map(|v| (v, false)).chain(paths.iter().map(|p| (&p.vertices, true))) {
            let count = vertices.len() as u64;
            let mut at = None;
            if count > 0 {
                let kept = self.kept.entry(Arc::as_ptr(vertices) as usize).or_insert_with(|| Kept {
                    owner: Arc::downgrade(vertices),
                    count,
                    at: None,
                    seen: false,
                });
                // Nobody but the frame's scene holds the vertices of a path made anew each frame.
                let lasting = kept.seen || Arc::strong_count(vertices) > 1;
                kept.seen = true;
                if lasting && kept.at.is_none() {
                    kept.at = room(&mut self.pages, &mut self.last, device, count);
                    if let Some((page, start)) = kept.at
                        && let Some(page) = &self.pages[page]
                    {
                        write(&page.buffer, start, vertices);
                    }
                }
                at = kept.at;
            }
            if drawn {
                self.places.push(at);
            }
        }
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
        // Mostly holes: start again, this frame writes what is still drawn. Pages with nothing left go in any case, and
        // say nothing of how the others are filled.
        let used: u64 = pages.iter().flatten().filter(|page| page.live > 0).map(|page| page.used).sum();
        let live: u64 = pages.iter().flatten().map(|page| page.live).sum();
        let again = used > 2 * live && used > 4 * PAGE;
        if again {
            self.kept.values_mut().for_each(|kept| kept.at = None);
        }
        for slot in pages.iter_mut() {
            if slot.as_ref().is_some_and(|page| again || page.live == 0) {
                *slot = None;
            }
        }
        while pages.last().is_some_and(Option::is_none) {
            pages.pop();
        }
    }
}

/// Writes `vertices` into a shared buffer from its vertex `at` on.
fn write(buffer: &metal::BufferRef, at: u64, vertices: &Vertices) {
    assert!((at + vertices.len() as u64) * VERTEX <= buffer.length());
    // SAFETY: the place is within the buffer, no frame draws from it yet, and a vertex is four `f32` in a `repr(C)` struct.
    unsafe {
        std::ptr::copy_nonoverlapping(
            vertices.as_ptr() as *const u8,
            (buffer.contents() as *mut u8).add((at * VERTEX) as usize),
            vertices.len() * VERTEX as usize,
        );
    }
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

fn room(pages: &mut Vec<Option<Page>>, last: &mut usize, device: &metal::Device, count: u64) -> Option<(usize, u64)> {
    // The last page made has the room if any has.
    if let Some(Some(page)) = pages.get_mut(*last)
        && page.size - page.used >= count
    {
        page.used += count;
        page.live += count;
        return Some((*last, page.used - count));
    }
    let size = count.max(PAGE);
    let held: u64 = pages.iter().flatten().map(|page| page.size).sum();
    if held + size > HELD || size * VERTEX > device.max_buffer_length() {
        return None;
    }
    let buffer = device.new_buffer(size * VERTEX, MTLResourceOptions::StorageModeShared);
    *last = put(pages, Page { buffer, size, used: count, live: count });
    Some((*last, 0))
}
