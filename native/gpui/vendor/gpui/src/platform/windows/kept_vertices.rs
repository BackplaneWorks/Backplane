//! Backplane (PATCH.md): path vertices that stay on the GPU between frames, as `blade/kept_vertices.rs` does on Linux.
//!
//! Direct3D 11 orders its own copies against the draws before them, so a place in a page is written with no wait. What is
//! not kept goes through one buffer, a part at a time, so no count of vertices is too large for a frame.

use crate::{
    Path, PathVertex, Pixels, ScaledPixels,
    platform::windows::directx_renderer::shader_resources::{
        RawShaderBytes, ShaderModule, ShaderTarget,
    },
};
use anyhow::{Context, Result};
use collections::FxHashMap;
use std::sync::{Arc, Weak};
use windows::{
    Win32::Graphics::{Direct3D11::*, Dxgi::Common::*},
    core::s,
};

type Vertices = Vec<PathVertex<Pixels>>;

const VERTEX: u64 = 16;
/// Vertices in a page. A path with more has a page to itself.
const PAGE: u64 = 1 << 20;
/// Vertices in the buffer for those not kept: whole triangles.
const PART: usize = PAGE as usize / 3 * 3;
/// A frame with fewer keeps none.
const FEW: usize = 20_000;
/// Vertices held at most: 512 MB. What does not fit is sent every frame.
const HELD: u64 = crate::Window::KEPT_VERTICES as u64;

struct Kept {
    /// Never upgraded to be read, but while it lives nothing else can have the address that names it.
    owner: Weak<Vertices>,
    count: u64,
    at: Option<(usize, u64)>,
    seen: bool,
}

struct Page {
    buffer: ID3D11Buffer,
    size: u64,
    used: u64,
    live: u64,
}

pub(super) struct KeptVertices {
    layout: ID3D11InputLayout,
    kept: FxHashMap<usize, Kept>,
    pages: Vec<Option<Page>>,
    /// The last page made.
    last: usize,
    /// Where the vertices of each path of the frame are.
    places: Vec<Option<(usize, u64)>>,
    /// The numbers from 0 on: a draw's first instance names its path.
    numbers: Option<(ID3D11Buffer, usize)>,
    /// The vertices that are not kept, a part at a time, and how many it has had since it was last emptied.
    part: Option<ID3D11Buffer>,
    filled: usize,
}

impl KeptVertices {
    pub(super) fn new(device: &ID3D11Device) -> Result<Self> {
        let element = |name, format, slot, offset, class, step| D3D11_INPUT_ELEMENT_DESC {
            SemanticName: name,
            SemanticIndex: 0,
            Format: format,
            InputSlot: slot,
            AlignedByteOffset: offset,
            InputSlotClass: class,
            InstanceDataStepRate: step,
        };
        let vertex = D3D11_INPUT_PER_VERTEX_DATA;
        let elements = [
            element(s!("POSITION"), DXGI_FORMAT_R32G32_FLOAT, 0, 0, vertex, 0),
            element(s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, 0, 8, vertex, 0),
            element(s!("PATH"), DXGI_FORMAT_R32_UINT, 1, 0, D3D11_INPUT_PER_INSTANCE_DATA, 1),
        ];
        let shader = RawShaderBytes::new(ShaderModule::PathRasterization, ShaderTarget::Vertex)?;
        let mut layout = None;
        unsafe { device.CreateInputLayout(&elements, shader.as_bytes(), Some(&mut layout)) }?;
        Ok(Self {
            layout: layout.context("no input layout")?,
            kept: Default::default(),
            pages: Vec::new(),
            last: 0,
            places: Vec::new(),
            numbers: None,
            part: None,
            filled: 0,
        })
    }

    /// Draws `paths` in order, each by draws of its own whose instance is its index. `first` is their place in the scene.
    /// The caller has set the rest of the pipeline.
    pub(super) fn draw(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        paths: &[Path<ScaledPixels>],
        first: usize,
    ) -> Result<()> {
        if self.numbers.as_ref().is_none_or(|(_, count)| *count < paths.len()) {
            let numbers: Vec<u32> = (0..paths.len().next_power_of_two() as u32).collect();
            let buffer = vertex_buffer(device, size_of_val(&numbers[..]) as u64, Some(&numbers))?;
            self.numbers = Some((buffer, numbers.len()));
        }
        let numbers = self.numbers.as_ref().map(|(buffer, _)| buffer.clone());
        let bind = |vertices: &ID3D11Buffer| unsafe {
            context.IASetVertexBuffers(
                0,
                2,
                Some([Some(vertices.clone()), numbers.clone()].as_ptr()),
                Some([VERTEX as u32, size_of::<u32>() as u32].as_ptr()),
                Some([0, 0].as_ptr()),
            )
        };
        unsafe { context.IASetInputLayout(&self.layout) };
        // (the page bound now, `PART` for the buffer of those not kept)
        let mut bound = None;
        let (mut sent, mut emptied) = (0, 0);
        for (i, path) in paths.iter().enumerate() {
            if let Some((page, start)) = self.places.get(first + i).copied().flatten()
                && let Some(kept) = &self.pages[page]
            {
                if bound != Some(page) {
                    bind(&kept.buffer);
                    bound = Some(page);
                }
                let count = path.vertices.len() as u32;
                unsafe { context.DrawInstanced(count, 1, start as u32, i as u32) };
                continue;
            }
            for vertices in path.vertices.chunks(PART) {
                if self.part.is_none() {
                    self.part = Some(vertex_buffer::<u32>(device, PART as u64 * VERTEX, None)?);
                }
                let Some(part) = &self.part else { continue };
                // Behind what earlier draws read. A new buffer has to be emptied before that is allowed.
                let empty = self.filled == 0 || self.filled + vertices.len() > PART;
                let start = if empty { 0 } else { self.filled };
                let how = if empty { D3D11_MAP_WRITE_DISCARD } else { D3D11_MAP_WRITE_NO_OVERWRITE };
                // SAFETY: the buffer has room for `PART` vertices, and a vertex is four `f32` in a `repr(C)` struct.
                unsafe {
                    let mut to = D3D11_MAPPED_SUBRESOURCE::default();
                    context.Map(part, 0, how, 0, Some(&mut to))?;
                    let to = (to.pData as *mut PathVertex<Pixels>).add(start);
                    std::ptr::copy_nonoverlapping(vertices.as_ptr(), to, vertices.len());
                    context.Unmap(part, 0);
                }
                self.filled = start + vertices.len();
                if bound != Some(PART) {
                    bind(part);
                    bound = Some(PART);
                }
                sent += vertices.len();
                emptied += empty as usize;
                unsafe { context.DrawInstanced(vertices.len() as u32, 1, start as u32, i as u32) };
            }
        }
        unsafe { context.IASetInputLayout(None) };
        static PROFILE: std::sync::LazyLock<bool> =
            std::sync::LazyLock::new(|| std::env::var_os("KB_PROFILE_GPU").is_some());
        if *PROFILE {
            let kept: u64 = self.pages.iter().flatten().map(|page| page.live).sum();
            eprintln!(
                "path vertices: {sent} sent for this batch, the buffer emptied {emptied} times, {kept} kept, {} paths",
                paths.len()
            );
        }
        Ok(())
    }

    /// Once a frame, before its draws.
    pub(super) fn prepare(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        paths: &[Path<ScaledPixels>],
        ahead: &[Arc<Vertices>],
    ) {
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
                let kept = self
                    .kept
                    .entry(Arc::as_ptr(vertices) as usize)
                    .or_insert_with(|| Kept {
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
                        write(context, &page.buffer, start, vertices);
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

/// A buffer of `bytes`: with `data` and never written again, or without and written by the CPU.
fn vertex_buffer<T>(device: &ID3D11Device, bytes: u64, data: Option<&[T]>) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: u32::try_from(bytes)?,
        Usage: if data.is_some() { D3D11_USAGE_IMMUTABLE } else { D3D11_USAGE_DYNAMIC },
        BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
        CPUAccessFlags: if data.is_some() { 0 } else { D3D11_CPU_ACCESS_WRITE.0 as u32 },
        ..Default::default()
    };
    let data = data.map(|data| {
        debug_assert_eq!(size_of_val(data) as u64, bytes);
        D3D11_SUBRESOURCE_DATA { pSysMem: data.as_ptr() as _, ..Default::default() }
    });
    let mut buffer = None;
    unsafe { device.CreateBuffer(&desc, data.as_ref().map(|data| data as *const _), Some(&mut buffer)) }?;
    buffer.context("no buffer")
}

/// Writes `vertices` into a page from its vertex `at` on.
fn write(context: &ID3D11DeviceContext, page: &ID3D11Buffer, at: u64, vertices: &Vertices) {
    let to = D3D11_BOX {
        left: (at * VERTEX) as u32,
        right: ((at + vertices.len() as u64) * VERTEX) as u32,
        top: 0,
        bottom: 1,
        front: 0,
        back: 1,
    };
    // SAFETY: `room` made the place this large, and a vertex is four `f32` in a `repr(C)` struct.
    unsafe { context.UpdateSubresource(page, 0, Some(&to), vertices.as_ptr() as _, 0, 0) };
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

fn room(pages: &mut Vec<Option<Page>>, last: &mut usize, device: &ID3D11Device, count: u64) -> Option<(usize, u64)> {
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
    if held + size > HELD {
        return None;
    }
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: (size * VERTEX) as u32,
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
        ..Default::default()
    };
    let mut buffer = None;
    // More than this device allows, or has left: the frame sends these.
    unsafe { device.CreateBuffer(&desc, None, Some(&mut buffer)) }.ok()?;
    *last = put(pages, Page { buffer: buffer?, size, used: count, live: count });
    Some((*last, 0))
}
