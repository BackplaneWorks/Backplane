//! The 3D page on the GPU. The model goes into one device buffer when it arrives and stays there; a picture is then one small uniform block, three draws and a read back, on the
//! worker thread, with a context of its own (gpui lends out neither its device nor a way to draw into its frame on Linux, so the picture reaches it as an image). None from `new`
//! when the machine has no usable device, or only a software one, which draws slower than raster.rs: the page then uses that. BACKPLANE_SOLID_RENDERER=cpu or gpu forces the choice.
use super::raster::Backdrop;
use super::solid::{Camera, Mesh, RendererMode, FOV};
use blade_graphics as gpu;
use std::sync::{Arc, Mutex, OnceLock, Weak};

const SAMPLES: u32 = 4;
const FORMAT: gpu::TextureFormat = gpu::TextureFormat::Bgra8UnormSrgb; // the byte order gpui's images take, encoded by the hardware
const DEPTH: gpu::TextureFormat = gpu::TextureFormat::Depth32Float;
/// A GPU that takes this long for one picture is stuck: the page draws that picture itself.
const WAIT_MS: u32 = 2000;

#[repr(C)] #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params { eye: [f32; 4], right: [f32; 4], up: [f32; 4], fwd: [f32; 4], proj: [f32; 4], bg: [f32; 4], bg2: [f32; 4] }
#[repr(C)] #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vert { p: [f32; 3], nxy: u32, nz: u32, color: u32, group: u32 }
#[derive(blade_macros::ShaderData)] struct ModelData { params: Params, verts: gpu::BufferPiece, fades: gpu::BufferPiece }
#[derive(blade_macros::ShaderData)] struct BgData { params: Params }

fn snorm(v: f32) -> u32 { ((v.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16) as u32 }

#[inline]
fn pack_tri(t: &[f32; 9], n: &[f32; 9], color: u32, group: u32, dst: &mut Vec<Vert>) {
    for k in 0..3 {
        let nk = &n[3 * k..3 * k + 3];
        dst.push(Vert {
            p: [t[3 * k], t[3 * k + 1], t[3 * k + 2]],
            nxy: snorm(nk[0]) | (snorm(nk[1]) << 16),
            nz: snorm(nk[2]),
            color,
            group,
        });
    }
}

/// The vertices to draw, every opaque triangle first, and how many of them are opaque. `group`: the fade group of all of them (a layer of
/// the model), else each triangle's own (Mesh::groups).
/// Packs opaque and translucent triangles in a single pass, parallelized across threads for large meshes while preserving exact triangle order.
fn vertices(m: &Mesh, group: Option<u32>) -> (Vec<Vert>, u32) {
    let n_tris = m.tris.len();
    if n_tris == 0 { return (Vec::new(), 0) }
    const PAR_THRESHOLD: usize = 16_384;
    if n_tris < PAR_THRESHOLD {
        let mut opaque_v = Vec::with_capacity(n_tris * 3);
        let mut clear_v = Vec::new();
        for i in 0..n_tris {
            let c = m.colors[i];
            let g = group.unwrap_or_else(|| m.groups.get(i).copied().unwrap_or(0));
            if c >> 24 == 0 {
                pack_tri(&m.tris[i], &m.normals[i], c, g, &mut opaque_v);
            } else {
                pack_tri(&m.tris[i], &m.normals[i], c, g, &mut clear_v);
            }
        }
        let opaque = opaque_v.len() as u32;
        opaque_v.extend_from_slice(&clear_v);
        return (opaque_v, opaque);
    }
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 8);
    let chunk = n_tris.div_ceil(threads);
    let parts: Vec<(Vec<Vert>, Vec<Vert>)> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(threads);
        let mut start = 0;
        while start < n_tris {
            let end = (start + chunk).min(n_tris);
            handles.push(s.spawn(move || {
                let mut op = Vec::with_capacity((end - start) * 3);
                let mut cl = Vec::new();
                for i in start..end {
                    let c = m.colors[i];
                    let g = group.unwrap_or_else(|| m.groups.get(i).copied().unwrap_or(0));
                    if c >> 24 == 0 {
                        pack_tri(&m.tris[i], &m.normals[i], c, g, &mut op);
                    } else {
                        pack_tri(&m.tris[i], &m.normals[i], c, g, &mut cl);
                    }
                }
                (op, cl)
            }));
            start = end;
        }
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let total_op: usize = parts.iter().map(|(op, _)| op.len()).sum();
    let total_cl: usize = parts.iter().map(|(_, cl)| cl.len()).sum();
    let mut out = Vec::with_capacity(total_op + total_cl);
    for (op, _) in &parts { out.extend_from_slice(op); }
    for (_, cl) in &parts { out.extend_from_slice(cl); }
    (out, total_op as u32)
}

struct Target { size: (u32, u32), msaa: gpu::Texture, msaa_view: gpu::TextureView, depth: gpu::Texture, depth_view: gpu::TextureView, resolve: gpu::Texture, resolve_view: gpu::TextureView, read: gpu::Buffer }
/// A layer of the model in a buffer of its own (the board, a part frame): `mesh` names it (a Weak keeps its allocation, so no later mesh can
/// take its address and be mistaken for it), `group` its fade group (None: each triangle's own).
struct Model { mesh: Weak<Mesh>, group: Option<u32>, verts: gpu::Buffer, opaque: u32, total: u32, bytes: usize }
const MAX_VRAM_CACHE_BYTES: usize = 128 << 20;
const MAX_VRAM_CACHE_ENTRIES: usize = 64;
struct Pipelines { bg: gpu::RenderPipeline, opaque: gpu::RenderPipeline, depth: gpu::RenderPipeline, blend: gpu::RenderPipeline, fade: gpu::RenderPipeline }
/// `fades`: each group's fade (Mesh::groups), host memory rewritten for each picture, `cap` floats long.
/// `cache`: bounded LRU of parked VRAM vertex buffers (still backed by live `Arc<Mesh>` via `Weak`) so A→B→A switches avoid re-upload.
pub struct Gpu { ctx: std::mem::ManuallyDrop<gpu::Context>, encoder: gpu::CommandEncoder, pipes: Pipelines, targets: Vec<Target>, models: Vec<Model>, cache: Vec<Model>, cache_bytes: usize, fades: Option<(gpu::Buffer, usize)>, last: Option<gpu::SyncPoint>, pub device: String }

/// Copies `n` bytes out of the read buffer. It is host memory the CPU does not cache (blade offers none that is: `Upload` is write-combined system memory, and
/// `Shared` can be the card's own memory across the bus, 75 to 150 ms for one 1600 x 1000 picture on an RTX 5080), where ordinary loads crawl and streaming
/// loads (SSE4.1's movntdqa) do not: 12 to 25 ms down to about one.
/// SAFETY: `src` and `dst` are valid for `n` bytes and do not overlap; `src` comes from blade's buffer mapping, which is aligned well beyond 16 bytes.
unsafe fn read_back(src: *const u8, dst: *mut u8, n: usize) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("sse4.1") && src as usize % 16 == 0 { unsafe { stream(src, dst, n) }; return }
    unsafe { std::ptr::copy_nonoverlapping(src, dst, n) }
}
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.1")]
unsafe fn stream(src: *const u8, dst: *mut u8, n: usize) {
    use std::arch::x86_64::{__m128i, _mm_storeu_si128, _mm_stream_load_si128};
    let blocks = n / 64;
    for b in 0..blocks {
        // four loads in flight a line: the write-combining buffer is read a whole 64-byte line at a time
        unsafe {
            let (s, d) = (src.add(b * 64) as *mut __m128i, dst.add(b * 64) as *mut __m128i);
            let (x0, x1, x2, x3) = (_mm_stream_load_si128(s), _mm_stream_load_si128(s.add(1)), _mm_stream_load_si128(s.add(2)), _mm_stream_load_si128(s.add(3)));
            _mm_storeu_si128(d, x0); _mm_storeu_si128(d.add(1), x1); _mm_storeu_si128(d.add(2), x2); _mm_storeu_si128(d.add(3), x3);
        }
    }
    unsafe { std::ptr::copy_nonoverlapping(src.add(blocks * 64), dst.add(blocks * 64), n - blocks * 64) }
}
// All blade-graphics resource descriptors in this module intentionally pass `name: ""`:
// blade-graphics invokes `vkSetDebugUtilsObjectNameEXT` whenever `desc.name` is non-empty,
// and Khronos Vulkan-Loader's `loader_get_icd_and_device` walks the process-global
// `loader.instances` list while a concurrent `vkEnumeratePhysicalDevices` mutates/frees
// `inst->icd_terms` on another thread, causing a SIGSEGV in `libvulkan.so.1`.
fn view(ctx: &gpu::Context, t: gpu::Texture, format: gpu::TextureFormat) -> gpu::TextureView {
    ctx.create_texture_view(t, gpu::TextureViewDesc { name: "", format, dimension: gpu::ViewDimension::D2, subresources: &gpu::TextureSubresources::default() })
}
fn pipelines(ctx: &gpu::Context) -> Pipelines {
    let shader = ctx.create_shader(gpu::ShaderDesc { source: include_str!("solid.wgsl") });
    let (model, bg) = (<ModelData as gpu::ShaderData>::layout(), <BgData as gpu::ShaderData>::layout());
    let samples = gpu::MultisampleState { sample_count: SAMPLES, ..Default::default() };
    let depth = |write: bool, compare: gpu::CompareFunction| Some(gpu::DepthStencilState { format: DEPTH, depth_write_enabled: write, depth_compare: compare, stencil: Default::default(), bias: Default::default() });
    let draw = |depth_state, blend: Option<gpu::BlendState>, write_mask: gpu::ColorWrites| ctx.create_render_pipeline(gpu::RenderPipelineDesc {
        name: "", data_layouts: &[&model], vertex: shader.at("vs_model"), vertex_fetches: &[], primitive: gpu::PrimitiveState { topology: gpu::PrimitiveTopology::TriangleList, ..Default::default() },
        depth_stencil: depth_state, fragment: Some(shader.at("fs_model")), color_targets: &[gpu::ColorTargetState { format: FORMAT, blend, write_mask }], multisample_state: samples });
    use gpu::CompareFunction::{Always, Equal, Greater};
    Pipelines {
        bg: ctx.create_render_pipeline(gpu::RenderPipelineDesc { name: "", data_layouts: &[&bg], vertex: shader.at("vs_bg"), vertex_fetches: &[], primitive: gpu::PrimitiveState { topology: gpu::PrimitiveTopology::TriangleList, ..Default::default() },
            depth_stencil: depth(false, Always), fragment: Some(shader.at("fs_bg")), color_targets: &[gpu::ColorTargetState { format: FORMAT, blend: None, write_mask: gpu::ColorWrites::default() }], multisample_state: samples }),
        opaque: draw(depth(true, Greater), None, gpu::ColorWrites::default()),
        // transparency as the hub's renderer has it: only the nearest translucent layer shows, over what is opaque. Its depth first, then its colour where the depth is its own.
        depth: draw(depth(true, Greater), None, gpu::ColorWrites::empty()),
        blend: draw(depth(false, Equal), Some(gpu::BlendState::ALPHA_BLENDING), gpu::ColorWrites::COLOR),
        // a part fading in: over everything drawn, the coat included, its opacity its fade; it writes no depth, so what is behind it still shows through
        fade: draw(depth(false, Greater), Some(gpu::BlendState::ALPHA_BLENDING), gpu::ColorWrites::COLOR),
    }
}

/// Triangle count above which `RendererMode::Auto` promotes rendering from integrated graphics to a dedicated GPU when one is available.
pub const AUTO_DGPU_TRIS: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterKind { Integrated, Discrete, Virtual, Cpu, Other }
impl AdapterKind {
    fn from_vk(t: i32) -> Self { match t { 1 => Self::Integrated, 2 => Self::Discrete, 3 => Self::Virtual, 4 => Self::Cpu, _ => Self::Other } }
    pub fn tag(self) -> &'static str { match self { Self::Discrete => "dgpu", Self::Integrated => "igpu", _ => "gpu" } }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter { pub id: u32, pub kind: AdapterKind, pub name: String }

/// Ordered hardware adapter candidates `(device_id, stats_tag)` for `(mode, tris)`.
/// Adapters are keyed by PCI `device_id` (matching `blade_graphics::ContextDesc::device_id`).
/// Empty means no GPU should be used (CPU rasterizer handles it, e.g. `Mode::Cpu`, or `Mode::Integrated` with no integrated GPU).
pub fn candidate_adapters(adapters: &[Adapter], mode: RendererMode, tris: usize) -> Vec<(u32, &'static str)> {
    let mut out = Vec::new();
    let mut push_kind = |kind: AdapterKind| {
        for a in adapters {
            if a.kind == kind && a.id != 0 && !out.iter().any(|&(id, _)| id == a.id) { out.push((a.id, a.kind.tag())); }
        }
    };
    let push_other = |out: &mut Vec<(u32, &'static str)>| {
        for a in adapters {
            if !matches!(a.kind, AdapterKind::Cpu | AdapterKind::Integrated | AdapterKind::Discrete) && a.id != 0 && !out.iter().any(|&(id, _)| id == a.id) {
                out.push((a.id, a.kind.tag()));
            }
        }
    };
    match mode {
        RendererMode::Cpu => {}
        RendererMode::Integrated => push_kind(AdapterKind::Integrated),
        RendererMode::Dedicated => { push_kind(AdapterKind::Discrete); push_kind(AdapterKind::Integrated); push_other(&mut out); }
        RendererMode::Auto => {
            let has_igpu = adapters.iter().any(|a| a.kind == AdapterKind::Integrated && a.id != 0);
            let has_dgpu = adapters.iter().any(|a| a.kind == AdapterKind::Discrete && a.id != 0);
            match (has_igpu, has_dgpu) {
                (true, true) if tris >= AUTO_DGPU_TRIS => { push_kind(AdapterKind::Discrete); push_kind(AdapterKind::Integrated); }
                (true, true) => { push_kind(AdapterKind::Integrated); push_kind(AdapterKind::Discrete); }
                (true, false) => push_kind(AdapterKind::Integrated),
                (false, true) => push_kind(AdapterKind::Discrete),
                (false, false) => {}
            }
            push_other(&mut out);
        }
    }
    out
}

/// Serialize this module's Vulkan instance/device creation and teardown (`probe_vulkan`,
/// `Gpu::for_device`, and `Drop for Gpu`) across threads:
/// NVIDIA's Linux Vulkan ICD (`libGLX_nvidia.so.0`) races on global init if two threads call
/// `vkCreateInstance` concurrently, and Khronos Vulkan-Loader's `vkDestroyDevice` walks global
/// `loader.instances` while `vkEnumeratePhysicalDevices` mutates `inst->icd_terms`.
fn vk_init_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Minimal Vulkan physical device probe (returns `None` if no Vulkan loader can be opened, so callers may fall back to `device_id = 0`).
/// Intentionally keeps the loaded Vulkan library handle open for the process lifetime: unloading `libvulkan` / `vulkan-1.dll` and its ICDs
/// right before `blade-graphics` reloads them is unsafe on NVIDIA drivers.
fn probe_vulkan() -> Option<Vec<Adapter>> {
    let _guard = vk_init_lock();
    #[cfg(target_os = "linux")]
    let _loader = gpu::VULKAN_LOADER.write().unwrap_or_else(|e| e.into_inner());
    use std::ffi::{c_char, c_void, CStr};
    #[repr(C)]
    struct VkApplicationInfo { s_type: i32, p_next: *const c_void, p_app: *const c_char, app_ver: u32, p_eng: *const c_char, eng_ver: u32, api_ver: u32 }
    #[repr(C)]
    struct VkInstanceCreateInfo { s_type: i32, p_next: *const c_void, flags: u32, p_app: *const VkApplicationInfo, layers: u32, pp_layers: *const *const c_char, exts: u32, pp_exts: *const *const c_char }
    type GetInstProc = unsafe extern "system" fn(*mut c_void, *const c_char) -> *const c_void;
    type CreateInst = unsafe extern "system" fn(*const VkInstanceCreateInfo, *const c_void, *mut *mut c_void) -> i32;
    type DestroyInst = unsafe extern "system" fn(*mut c_void, *const c_void);
    type EnumDevs = unsafe extern "system" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32;
    type GetProps = unsafe extern "system" fn(*mut c_void, *mut u8);

    #[cfg(target_os = "windows")]
    unsafe fn open_vk() -> Option<GetInstProc> {
        const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
        unsafe extern "system" {
            fn LoadLibraryExA(name: *const c_char, file: *mut c_void, flags: u32) -> *mut c_void;
            fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *const c_void;
        }
        let lib = unsafe { LoadLibraryExA(c"vulkan-1.dll".as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if lib.is_null() { return None }
        let sym = unsafe { GetProcAddress(lib, c"vkGetInstanceProcAddr".as_ptr()) };
        if sym.is_null() { return None }
        Some(unsafe { std::mem::transmute(sym) })
    }
    #[cfg(target_os = "linux")]
    unsafe fn open_vk() -> Option<GetInstProc> {
        let mut lib = unsafe { libc::dlopen(c"libvulkan.so.1".as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
        if lib.is_null() { lib = unsafe { libc::dlopen(c"libvulkan.so".as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) }; }
        if lib.is_null() { return None }
        let sym = unsafe { libc::dlsym(lib, c"vkGetInstanceProcAddr".as_ptr()) };
        if sym.is_null() { return None }
        Some(unsafe { std::mem::transmute(sym) })
    }

    unsafe {
        let get_proc = open_vk()?;
        let mut out = None;
        let p_create = get_proc(std::ptr::null_mut(), c"vkCreateInstance".as_ptr());
        if !p_create.is_null() {
            let create: CreateInst = std::mem::transmute(p_create);
            let app = VkApplicationInfo { s_type: 0, p_next: std::ptr::null(), p_app: c"backplane".as_ptr(), app_ver: 0, p_eng: c"backplane".as_ptr(), eng_ver: 0, api_ver: (1 << 22) | (1 << 12) };
            let info = VkInstanceCreateInfo { s_type: 1, p_next: std::ptr::null(), flags: 0, p_app: &app, layers: 0, pp_layers: std::ptr::null(), exts: 0, pp_exts: std::ptr::null() };
            let mut inst: *mut c_void = std::ptr::null_mut();
            if create(&info, std::ptr::null(), &mut inst) == 0 && !inst.is_null() {
                let p_destroy = get_proc(inst, c"vkDestroyInstance".as_ptr());
                let p_enum = get_proc(inst, c"vkEnumeratePhysicalDevices".as_ptr());
                let p_props = get_proc(inst, c"vkGetPhysicalDeviceProperties".as_ptr());
                if !p_enum.is_null() && !p_props.is_null() {
                    let enum_devs: EnumDevs = std::mem::transmute(p_enum);
                    let get_props: GetProps = std::mem::transmute(p_props);
                    let mut n = 0u32;
                    if enum_devs(inst, &mut n, std::ptr::null_mut()) == 0 {
                        let mut devs = vec![std::ptr::null_mut(); n as usize];
                        if n == 0 || enum_devs(inst, &mut n, devs.as_mut_ptr()) >= 0 {
                            devs.truncate(n as usize);
                            let mut list = Vec::with_capacity(devs.len());
                            for d in devs {
                                let mut raw = [0u64; 256]; // 2048 bytes, > sizeof(VkPhysicalDeviceProperties) (~824 bytes)
                                get_props(d, raw.as_mut_ptr() as *mut u8);
                                let bytes = std::slice::from_raw_parts(raw.as_ptr() as *const u8, 276);
                                let id = u32::from_ne_bytes(bytes[12..16].try_into().unwrap());
                                let ty = i32::from_ne_bytes(bytes[16..20].try_into().unwrap());
                                let name = CStr::from_bytes_until_nul(&bytes[20..276]).ok().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                                list.push(Adapter { id, kind: AdapterKind::from_vk(ty), name });
                            }
                            out = Some(list);
                        }
                    }
                }
                if !p_destroy.is_null() {
                    let destroy: DestroyInst = std::mem::transmute(p_destroy);
                    destroy(inst, std::ptr::null());
                } else {
                    log::warn!("3D page: vkDestroyInstance missing during Vulkan probe");
                }
            }
        }
        out
    }
}

pub fn adapters() -> &'static Option<Vec<Adapter>> {
    static LIST: OnceLock<Option<Vec<Adapter>>> = OnceLock::new();
    LIST.get_or_init(probe_vulkan)
}

/// An adapter slot: once a device fails a picture it is marked `Failed` and leaked (`std::mem::forget`) for the rest of the process
/// rather than torn down or retried, because a wedged GPU driver can hang or double-free on teardown.
enum Slot { Ready(Gpu), Failed }

/// Lazily initialized GPU multiplexer: keeps one context per active adapter for the process lifetime (never torn down on exit) and releases
/// uploaded vertex buffers when switching adapters or dropping to CPU.
#[derive(Default)]
pub struct Mux { slots: Vec<(u32, Slot)>, active: Option<usize> }
impl Mux {
    fn slot_index(&mut self, device_id: u32, tag: &str, allow_software: bool) -> usize {
        if let Some(i) = self.slots.iter().position(|(id, _)| *id == device_id) { return i }
        let slot = match Gpu::for_device(device_id, allow_software) {
            Some(g) => { log::info!("3D page: opened {tag} adapter {} ({:#x})", g.device, device_id); Slot::Ready(g) }
            None => Slot::Failed,
        };
        self.slots.push((device_id, slot));
        self.slots.len() - 1
    }
    pub fn forget(&mut self) {
        if let Some(prev) = self.active.take() {
            if let Some((_, Slot::Ready(g))) = self.slots.get_mut(prev) { g.forget(); }
        }
    }
    pub fn clear_all(&mut self) {
        if let Some(prev) = self.active.take() {
            if let Some((_, Slot::Ready(g))) = self.slots.get_mut(prev) { g.clear_all(); }
        }
    }
    pub fn render_layers(&mut self, mode: RendererMode, tris: usize, layers: &[(&Arc<Mesh>, Option<u32>)], fades: &[f32], cam: &Camera, w: usize, h: usize, back: &Backdrop) -> Option<(Vec<u8>, &'static str)> {
        if mode == RendererMode::Cpu { self.clear_all(); return None }
        let force_gpu = std::env::var("BACKPLANE_SOLID_RENDERER").is_ok_and(|v| v.trim() == "gpu");
        let mut candidates: Vec<(u32, &'static str)> = match adapters() {
            Some(list) => candidate_adapters(list, mode, tris),
            None => if matches!(mode, RendererMode::Auto | RendererMode::Dedicated) { vec![(0, "gpu")] } else { Vec::new() },
        };
        if candidates.is_empty() && force_gpu { candidates.push((0, "gpu")); }
        if candidates.is_empty() { self.clear_all(); return None }
        for (id, tag) in candidates {
            let idx = self.slot_index(id, tag, force_gpu);
            if matches!(self.slots[idx].1, Slot::Failed) { continue }
            if let Some(prev) = self.active { if prev != idx { if let Some((_, Slot::Ready(g))) = self.slots.get_mut(prev) { g.clear_all(); } } }
            let rendered = if let Slot::Ready(g) = &mut self.slots[idx].1 { g.render_layers(layers, fades, cam, w, h, back) } else { None };
            if let Some(px) = rendered {
                self.active = Some(idx);
                return Some((px, tag));
            }
            log::warn!("3D page: GPU device {id:#x} ({tag}) failed a picture, trying fallback");
            let dead = std::mem::replace(&mut self.slots[idx].1, Slot::Failed);
            if let Slot::Ready(g) = dead { std::mem::forget(g); }
            if self.active == Some(idx) { self.active = None; }
        }
        self.clear_all();
        None
    }
}

pub fn mux() -> &'static Mutex<Mux> {
    static MUX: OnceLock<Mutex<Mux>> = OnceLock::new();
    MUX.get_or_init(|| Mutex::new(Mux::default()))
}

/// Pre-warm Vulkan adapter enumeration and the default hardware device + shader pipelines on a
/// background thread so the first 3D frame does not pay cold Vulkan/SPIR-V init latency.
pub fn prewarm(mode: RendererMode) {
    if mode == RendererMode::Cpu { return }
    static WARMED: OnceLock<()> = OnceLock::new();
    if WARMED.set(()).is_err() { return }
    let _ = std::thread::Builder::new().name("solid-gpu-prewarm".into()).spawn(move || {
        let force_gpu = std::env::var("BACKPLANE_SOLID_RENDERER").is_ok_and(|v| v.trim() == "gpu");
        let candidates = match adapters() {
            Some(list) => candidate_adapters(list, mode, AUTO_DGPU_TRIS),
            None => if matches!(mode, RendererMode::Auto | RendererMode::Dedicated) { vec![(0, "gpu")] } else { Vec::new() },
        };
        if let Some(&(id, tag)) = candidates.first() {
            let mut m = mux().lock().unwrap_or_else(|e| e.into_inner());
            let _ = m.slot_index(id, tag, force_gpu);
        }
    });
}

impl Gpu {
    pub fn for_device(device_id: u32, allow_software: bool) -> Option<Gpu> {
        let _guard = vk_init_lock();
        let ctx = unsafe { gpu::Context::init(gpu::ContextDesc { presentation: false, device_id, ..Default::default() }) }.ok()?;
        let info = ctx.device_information().clone();
        if ctx.capabilities().sample_count_mask & SAMPLES == 0 || (info.is_software_emulated && !allow_software) { return None }
        let encoder = ctx.create_command_encoder(gpu::CommandEncoderDesc { name: "", buffer_count: 2 });
        let pipes = pipelines(&ctx);
        Some(Gpu { ctx: std::mem::ManuallyDrop::new(ctx), encoder, pipes, targets: Vec::new(), models: Vec::new(), cache: Vec::new(), cache_bytes: 0, fades: None, last: None, device: info.device_name })
    }
    fn wait(&mut self) -> bool { match self.last.take() { Some(s) => self.ctx.wait_for(&s, WAIT_MS), None => true } }
    fn same_model(m: &Model, l: &(&Arc<Mesh>, Option<u32>)) -> bool {
        Weak::as_ptr(&m.mesh) == Arc::as_ptr(l.0) && m.mesh.strong_count() > 0 && m.group == l.1
    }
    fn prune_dead_cache(&mut self) {
        let mut i = 0;
        while i < self.cache.len() {
            if self.cache[i].mesh.strong_count() == 0 {
                let dead = self.cache.remove(i);
                self.cache_bytes = self.cache_bytes.saturating_sub(dead.bytes);
                self.ctx.destroy_buffer(dead.verts);
            } else {
                i += 1;
            }
        }
    }
    fn park_model(&mut self, m: Model) {
        if m.mesh.strong_count() == 0 || m.bytes > MAX_VRAM_CACHE_BYTES {
            self.ctx.destroy_buffer(m.verts);
            return;
        }
        self.cache_bytes += m.bytes;
        self.cache.push(m);
        while self.cache.len() > MAX_VRAM_CACHE_ENTRIES || self.cache_bytes > MAX_VRAM_CACHE_BYTES {
            let evicted = self.cache.remove(0);
            self.cache_bytes = self.cache_bytes.saturating_sub(evicted.bytes);
            self.ctx.destroy_buffer(evicted.verts);
        }
    }
    /// Prepare `self.models` for `layers`: reuses active or VRAM-cached layers with zero upload,
    /// packs any missing layers into a SINGLE combined staging buffer, and returns `(staging, copies)`
    /// to be recorded in the same command encoder as the render pass (zero intermediate GPU fence stalls).
    fn prepare_uploads(&mut self, layers: &[(&Arc<Mesh>, Option<u32>)]) -> Option<(Option<gpu::Buffer>, Vec<(u64, gpu::Buffer, u64)>)> {
        if self.models.len() == layers.len() && self.models.iter().zip(layers).all(|(m, l)| Self::same_model(m, l)) {
            return Some((None, Vec::new()));
        }
        if !self.wait() { return None }
        self.prune_dead_cache();
        let mut old = std::mem::take(&mut self.models);
        let mut missing: Vec<(usize, &Arc<Mesh>, Option<u32>)> = Vec::new();
        let mut slots: Vec<Option<Model>> = (0..layers.len()).map(|_| None).collect();
        for (idx, l) in layers.iter().enumerate() {
            if let Some(i) = old.iter().position(|m| Self::same_model(m, l)) {
                slots[idx] = Some(old.swap_remove(i));
            } else if let Some(i) = self.cache.iter().position(|m| Self::same_model(m, l)) {
                let hit = self.cache.remove(i);
                self.cache_bytes = self.cache_bytes.saturating_sub(hit.bytes);
                slots[idx] = Some(hit);
            } else {
                missing.push((idx, l.0, l.1));
            }
        }
        for m in old { self.park_model(m); }

        if missing.is_empty() {
            self.models = slots.into_iter().flatten().collect();
            return Some((None, Vec::new()));
        }

        // Pack all missing layers' vertices (each large layer parallelized internally).
        let packed: Vec<(usize, &Arc<Mesh>, Option<u32>, Vec<Vert>, u32)> = missing
            .into_iter()
            .filter_map(|(idx, mesh, grp)| {
                let (data, opaque) = vertices(mesh, grp);
                (!data.is_empty()).then_some((idx, mesh, grp, data, opaque))
            })
            .collect();
        if packed.is_empty() {
            self.models = slots.into_iter().flatten().collect();
            return Some((None, Vec::new()));
        }

        // Allocate ONE combined staging buffer for all new layers (16-byte aligned offsets).
        let mut total_bytes = 0u64;
        let mut offsets = Vec::with_capacity(packed.len());
        for (_, _, _, data, _) in &packed {
            let sz = (data.len() * std::mem::size_of::<Vert>()) as u64;
            offsets.push((total_bytes, sz));
            total_bytes = (total_bytes + sz + 15) & !15;
        }
        let staging = self.ctx.create_buffer(gpu::BufferDesc { name: "", size: total_bytes, memory: gpu::Memory::Upload });
        let mut copies = Vec::with_capacity(packed.len());
        for ((idx, mesh, grp, data, opaque), (off, sz)) in packed.into_iter().zip(offsets) {
            let bytes: &[u8] = bytemuck::cast_slice(&data);
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), staging.data().add(off as usize), bytes.len()); }
            let verts = self.ctx.create_buffer(gpu::BufferDesc { name: "", size: sz, memory: gpu::Memory::Device });
            copies.push((off, verts, sz));
            slots[idx] = Some(Model { mesh: Arc::downgrade(mesh), group: grp, verts, opaque, total: data.len() as u32, bytes: sz as usize });
        }
        self.ctx.sync_buffer(staging);
        self.models = slots.into_iter().flatten().collect();
        Some((Some(staging), copies))
    }
    /// The targets for this size; the draft's and the picture at rest's both stay, they alternate through a drag.
    /// Returns `(index, needs_init)`: texture initialization is recorded in the render pass's own command encoder (no extra submit).
    fn target(&mut self, size: (u32, u32)) -> (usize, bool) {
        if let Some(i) = self.targets.iter().position(|t| t.size == size) { return (i, false) }
        if self.targets.len() >= 2 { let t = self.targets.remove(0); self.drop_target(t); }
        let extent = gpu::Extent { width: size.0, height: size.1, depth: 1 };
        let tex = |format, sample_count, usage| self.ctx.create_texture(gpu::TextureDesc { name: "", format, size: extent, array_layer_count: 1, mip_level_count: 1, sample_count, dimension: gpu::TextureDimension::D2, usage, external: None });
        let (msaa, depth, resolve) = (tex(FORMAT, SAMPLES, gpu::TextureUsage::TARGET), tex(DEPTH, SAMPLES, gpu::TextureUsage::TARGET), tex(FORMAT, 1, gpu::TextureUsage::TARGET | gpu::TextureUsage::COPY));
        let read = self.ctx.create_buffer(gpu::BufferDesc { name: "", size: size.0 as u64 * size.1 as u64 * 4, memory: gpu::Memory::Upload });
        let t = Target { size, msaa, msaa_view: view(&self.ctx, msaa, FORMAT), depth, depth_view: view(&self.ctx, depth, DEPTH), resolve, resolve_view: view(&self.ctx, resolve, FORMAT), read };
        self.targets.push(t);
        (self.targets.len() - 1, true)
    }
    fn drop_target(&mut self, t: Target) {
        self.wait();
        for v in [t.msaa_view, t.depth_view, t.resolve_view] { self.ctx.destroy_texture_view(v); }
        for x in [t.msaa, t.depth, t.resolve] { self.ctx.destroy_texture(x); }
        self.ctx.destroy_buffer(t.read);
    }
    /// One picture as BGRA bytes, None when the GPU failed it.
    #[cfg(test)]
    pub fn render(&mut self, mesh: &Arc<Mesh>, cam: &Camera, w: usize, h: usize) -> Option<Vec<u8>> { self.render_faded(mesh, &[], cam, w, h) }
    /// `render` with each group of triangles at its fade.
    #[cfg(test)]
    pub fn render_faded(&mut self, mesh: &Arc<Mesh>, fades: &[f32], cam: &Camera, w: usize, h: usize) -> Option<Vec<u8>> { self.render_layers(&[(mesh, None)], fades, cam, w, h, &Backdrop::DARK) }
    /// The fades into their buffer (group 0, the board, is always 1); whether any group is between 0 and 1.
    /// Zero heap allocation: writes directly into the mapped upload buffer.
    fn put_fades(&mut self, fades: &[f32]) -> bool {
        let n = fades.len().max(1);
        if self.fades.as_ref().map_or(true, |f| f.1 < n) {
            if let Some((old, _)) = self.fades.take() { self.wait(); self.ctx.destroy_buffer(old); }
            let cap = n.next_power_of_two().max(64);
            self.fades = Some((self.ctx.create_buffer(gpu::BufferDesc { name: "", size: cap as u64 * 4, memory: gpu::Memory::Upload }), cap));
        }
        let (buf, _) = self.fades.unwrap();
        let mut any = false;
        unsafe {
            let dst = buf.data() as *mut f32;
            *dst = 1.0;
            for g in 1..n {
                let f = fades.get(g).copied().unwrap_or(1.0).clamp(0.0, 1.0);
                any |= f < 1.0;
                *dst.add(g) = f;
            }
        }
        self.ctx.sync_buffer(buf);
        any
    }
    /// A picture of the model in layers (each a mesh and its fade group, None: each triangle's own), each group at its fade.
    pub fn render_layers(&mut self, layers: &[(&Arc<Mesh>, Option<u32>)], fades: &[f32], cam: &Camera, w: usize, h: usize, back: &Backdrop) -> Option<Vec<u8>> {
        let (staging, copies) = self.prepare_uploads(layers)?;
        let size = (w as u32, h as u32);
        let (at, needs_init) = self.target(size);
        if !self.wait() {
            if let Some(s) = staging { self.ctx.destroy_buffer(s); }
            return None;
        }
        let (msaa, depth, resolve, read, msaa_tex, depth_tex, resolve_tex) = {
            let t = &self.targets[at];
            (t.msaa_view, t.depth_view, t.resolve_view, t.read, t.msaa, t.depth, t.resolve)
        };
        let fading = self.put_fades(fades);
        let fbuf = self.fades?.0;
        let draws: Vec<(gpu::Buffer, u32, u32)> = self.models.iter().map(|m| (m.verts, m.opaque, m.total)).collect();
        let f = 1.0 / (FOV / 2.0).tan(); let v = |a: [f32; 3]| [a[0], a[1], a[2], 0.0]; let e = cam.eye();
        let params = Params { eye: v(e), right: v(cam.right), up: v(cam.up), fwd: v(cam.fwd), proj: [f * h as f32 / w as f32, f, (cam.dist * 0.02).max(1e-3), 0.0 /* the pass: 0 at rest, 1 fading parts only */],
            bg: { let t = back.linear().0; [t[0], t[1], t[2], 1.0] }, bg2: { let b = back.linear().1; [b[0], b[1], b[2], h as f32] } };
        self.encoder.start();
        if needs_init {
            for x in [msaa_tex, depth_tex, resolve_tex] { self.encoder.init_texture(x); }
        }
        if let Some(s) = staging {
            let mut xfer = self.encoder.transfer("solid-upload");
            for (off, dst, sz) in copies {
                xfer.copy_buffer_to_buffer(gpu::BufferPiece { buffer: s, offset: off }, dst.into(), sz);
            }
        }
        {
            let mut pass = self.encoder.render("solid", gpu::RenderTargetSet {
                colors: &[gpu::RenderTarget { view: msaa, init_op: gpu::InitOp::Clear(gpu::TextureColor::OpaqueBlack), finish_op: gpu::FinishOp::ResolveTo(resolve) }],
                depth_stencil: Some(gpu::RenderTarget { view: depth, init_op: gpu::InitOp::Clear(gpu::TextureColor::TransparentBlack), finish_op: gpu::FinishOp::Discard }) });
            { let mut p = pass.with(&self.pipes.bg); p.bind(0, &BgData { params }); p.draw(0, 3, 0, 1); }
            // every layer's opaque triangles, then the translucent ones' depth, then their colour, then the parts fading in, over all of it
            let data = |verts: gpu::Buffer, params: Params| ModelData { params, verts: verts.into(), fades: fbuf.into() };
            { let mut p = pass.with(&self.pipes.opaque); for &(v, opaque, _) in &draws { if opaque > 0 { p.bind(0, &data(v, params)); p.draw(0, opaque, 0, 1); } } }
            if draws.iter().any(|d| d.2 > d.1) {
                { let mut p = pass.with(&self.pipes.depth); for &(v, opaque, total) in &draws { if total > opaque { p.bind(0, &data(v, params)); p.draw(opaque, total - opaque, 0, 1); } } }
                { let mut p = pass.with(&self.pipes.blend); for &(v, opaque, total) in &draws { if total > opaque { p.bind(0, &data(v, params)); p.draw(opaque, total - opaque, 0, 1); } } }
            }
            if fading { let mut q = params; q.proj[3] = 1.0; let mut p = pass.with(&self.pipes.fade); for &(v, _, total) in &draws { p.bind(0, &data(v, q)); p.draw(0, total, 0, 1); } }
        }
        self.encoder.transfer("solid-read").copy_texture_to_buffer(resolve_tex.into(), read.into(), size.0 * 4, gpu::Extent { width: size.0, height: size.1, depth: 1 });
        let done = self.ctx.submit(&mut self.encoder);
        let ok = self.ctx.wait_for(&done, WAIT_MS);
        if let Some(s) = staging { self.ctx.destroy_buffer(s); }
        if !ok { self.last = Some(done); return None }
        self.ctx.sync_buffer(read);
        let n = w * h * 4; let mut px = Vec::with_capacity(n);
        unsafe { read_back(read.data(), px.as_mut_ptr(), n); px.set_len(n); }
        Some(px)
    }
}
impl Gpu {
    /// Parks active layers in the bounded VRAM LRU cache when the page is put away so returning
    /// to a still-live `Arc<Mesh>` (A→B→A) avoids re-packing and re-uploading; dropped meshes are pruned.
    pub fn forget(&mut self) {
        if self.wait() {
            self.prune_dead_cache();
            for m in std::mem::take(&mut self.models) { self.park_model(m); }
        }
    }
    /// Releases all active and cached VRAM buffers (used when switching adapters or dropping to CPU).
    pub fn clear_all(&mut self) {
        if self.wait() {
            for m in std::mem::take(&mut self.models) { self.ctx.destroy_buffer(m.verts); }
            for m in std::mem::take(&mut self.cache) { self.ctx.destroy_buffer(m.verts); }
            self.cache_bytes = 0;
        }
    }
}
impl Drop for Gpu {
    fn drop(&mut self) {
        self.wait();
        for t in std::mem::take(&mut self.targets) { self.drop_target(t); }
        for m in std::mem::take(&mut self.models) { self.ctx.destroy_buffer(m.verts); }
        for m in std::mem::take(&mut self.cache) { self.ctx.destroy_buffer(m.verts); }
        self.cache_bytes = 0;
        if let Some((f, _)) = self.fades.take() { self.ctx.destroy_buffer(f); }
        for p in [&mut self.pipes.bg, &mut self.pipes.opaque, &mut self.pipes.depth, &mut self.pipes.blend, &mut self.pipes.fade] { self.ctx.destroy_render_pipeline(p); }
        self.ctx.destroy_command_encoder(&mut self.encoder);
        // Serialize vkDestroyDevice/vkDestroyInstance against concurrent vkCreateInstance/vkEnumeratePhysicalDevices.
        let _guard = vk_init_lock();
        unsafe { std::mem::ManuallyDrop::drop(&mut self.ctx); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "stress the installed Vulkan driver with concurrent helper starts"]
    fn probe_while_starting_helpers() {
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                for _ in 0..60 { let _ = probe_vulkan(); }
            });
            start.wait();
            for _ in 0..60 {
                let mut cmd = std::process::Command::new("true");
                crate::launch::detached(&mut cmd);
                assert!(crate::launch::spawn_helper(&mut cmd).unwrap().wait().unwrap().success());
            }
        });
    }

    #[test]
    fn vram_lru_cache_reuses_live_layers_and_prunes_dropped_meshes() {
        let Some(mut g) = Gpu::for_device(0, true) else { return };
        let tri = |x: f32, c: u32| Arc::new(Mesh {
            tris: vec![[x, 0.0, 0.0, x + 1.0, 0.0, 0.0, x, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]],
            colors: vec![c],
            groups: vec![0],
            refs: vec![String::new()],
            without: crate::viewers::solid::LeftOut::Nothing, rough: false,
            center: [x + 0.3, 0.3, 0.0],
            radius: 1.0,
        });
        let a = tri(0.0, 0x00ff0000);
        let b = tri(0.0, 0x0000ff00);
        let cam = Camera::fitted(&a);
        let px_a1 = g.render_layers(&[(&a, Some(0))], &[1.0], &cam, 64, 64, &Backdrop::DARK).unwrap();
        g.forget();
        assert_eq!(g.cache.len(), 1, "forget() parks live mesh in VRAM LRU cache");
        let _ = g.render_layers(&[(&b, Some(0))], &[1.0], &cam, 64, 64, &Backdrop::DARK).unwrap();
        // A is still parked while B is active
        assert_eq!(g.cache.len(), 1);
        g.forget();
        assert_eq!(g.cache.len(), 2);
        // Returning to A hits VRAM cache and renders identical pixels
        let px_a2 = g.render_layers(&[(&a, Some(0))], &[1.0], &cam, 64, 64, &Backdrop::DARK).unwrap();
        assert_eq!(px_a1, px_a2);
        // Dropping B prunes its buffer on next upload/forget
        drop(b);
        g.forget();
        assert_eq!(g.cache.len(), 1, "dropped Arc<Mesh> must be pruned from VRAM cache");
        g.clear_all();
        assert_eq!(g.cache.len(), 0);
        assert_eq!(g.cache_bytes, 0);
    }

    #[test]
    fn concurrent_render_and_vulkan_init_do_not_crash() {
        let Some(mut g) = Gpu::for_device(0, true) else { return };
        let tri = |x: f32| Arc::new(Mesh {
            tris: vec![[x, 0.0, 0.0, x + 1.0, 0.0, 0.0, x, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]],
            colors: vec![0x00ff0000],
            groups: vec![0],
            refs: vec![String::new()],
            without: crate::viewers::solid::LeftOut::Nothing, rough: false,
            center: [x + 0.3, 0.3, 0.0],
            radius: 1.0,
        });
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2 = stop.clone();
        let renderer = std::thread::spawn(move || {
            let mut i = 0usize;
            while !stop2.load(std::sync::atomic::Ordering::Relaxed) || i < 4 {
                let m = tri((i % 7) as f32 * 0.1);
                let cam = Camera::fitted(&m);
                let side = 32 + (i % 3) * 16; // rotates target sizes to force texture + buffer creation
                assert!(g.render_layers(&[(&m, Some(0))], &[1.0], &cam, side, side, &Backdrop::DARK).is_some());
                i += 1;
            }
        });
        for _ in 0..3 {
            let _ = probe_vulkan();
            if let Some(other) = Gpu::for_device(0, true) {
                drop(other);
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        renderer.join().unwrap();
    }

}
