//! Layers to triangles in glTF's axes (metres, y up), and for the tests and test/pcb3d/compare.py to a whole GLB: one mesh per layer
//! (`pcb3d_<layer>`), glTF 2.0 binary. The hub writes no board GLB: nothing read it.
//!
//! Board (x, y, z) goes to glTF (x, z, y) / 1000, which glb::tris and solid::of read back as board coordinates. That map swaps two
//! axes, which mirrors, so each triangle's last two corners swap too and its front face stays outward.
//! A primitive holds at most 65535 vertices (16-bit indices): a bigger layer is several primitives of one mesh.
use super::Layer;
use super::super::glb::Tri3;
#[cfg(test)] use std::fmt::Write;

#[cfg(test)] const MAX_VERT: usize = 65535;

fn gl(p: [f32; 3]) -> [f32; 3] { [p[0] / 1000.0, p[2] / 1000.0, p[1] / 1000.0] }

/// The layers' triangles in glTF convention (metres, y up), outward-facing, coloured by their layer.
pub fn tris(layers: &[Layer]) -> Vec<Tri3> {
    let mut out = Vec::with_capacity(layers.iter().map(|l| l.tris()).sum());
    for l in layers {
        for t in l.idx.chunks_exact(3) {
            out.push(Tri3 { a: gl(l.pos[t[0] as usize]), b: gl(l.pos[t[2] as usize]), c: gl(l.pos[t[1] as usize]), color: l.color });
        }
    }
    out
}

/// One primitive: its vertices (glTF convention) and 16-bit indices.
#[cfg(test)] struct Prim { pos: Vec<[f32; 3]>, idx: Vec<u16> }

#[cfg(test)] fn split_with_scratch(l: &Layer, local: &mut Vec<u16>, stamp: &mut Vec<u32>, gen: &mut u32) -> Vec<Prim> {
    if local.len() < l.pos.len() {
        local.resize(l.pos.len(), 0);
        stamp.resize(l.pos.len(), 0);
    }
    let next_gen = |stamp: &mut [u32], gen: &mut u32| {
        if *gen == u32::MAX {
            stamp.fill(0);
            *gen = 1;
        } else {
            *gen += 1;
        }
        *gen
    };
    let mut n = next_gen(stamp, gen);
    let mut prims = Vec::with_capacity(l.pos.len() / MAX_VERT + 1);
    let mut cur = Prim {
        pos: Vec::with_capacity(l.pos.len().min(MAX_VERT)),
        idx: Vec::with_capacity(if l.pos.len() <= MAX_VERT { l.idx.len() } else { l.idx.len().min(MAX_VERT * 6) }),
    };
    for t in l.idx.chunks_exact(3) {
        let mut fresh = 0usize;
        let (v0, v1, v2) = (t[0] as usize, t[1] as usize, t[2] as usize);
        if stamp[v0] != n { fresh += 1; }
        if v1 != v0 && stamp[v1] != n { fresh += 1; }
        if v2 != v0 && v2 != v1 && stamp[v2] != n { fresh += 1; }
        if cur.pos.len() + fresh > MAX_VERT {
            prims.push(std::mem::replace(&mut cur, Prim { pos: Vec::new(), idx: Vec::new() }));
            n = next_gen(stamp, gen);
        }
        // the corners swap (b and c) for the mirrored axes
        for vi in [v0, v2, v1] {
            if stamp[vi] != n {
                stamp[vi] = n;
                local[vi] = cur.pos.len() as u16;
                cur.pos.push(gl(l.pos[vi]));
            }
            cur.idx.push(local[vi]);
        }
    }
    if !cur.idx.is_empty() { prims.push(cur) }
    prims
}

#[cfg(test)] fn pad4(b: &mut Vec<u8>) {
    let rem = b.len() & 3;
    if rem != 0 { b.resize(b.len() + (4 - rem), 0); }
}

#[cfg(test)] fn escape_json(name: &str) -> String {
    let mut esc = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '"' | '\\' => { esc.push('\\'); esc.push(c); }
            c if (c as u32) < 32 => esc.push(' '),
            c => esc.push(c),
        }
    }
    esc
}

/// The GLB of the layers (empty layers are left out). `name` goes in the asset's extras.
#[cfg(test)] pub fn glb(layers: &[Layer], name: &str) -> Vec<u8> {
    let est_bin: usize = layers.iter().filter(|l| !l.idx.is_empty()).map(|l| l.pos.len() * 12 + l.idx.len() * 2 + 16).sum();
    let mut bin: Vec<u8> = Vec::with_capacity(est_bin);
    let (mut views, mut accs, mut meshes, mut mats, mut nodes, mut scene) = (String::new(), String::new(), String::new(), String::new(), String::new(), String::new());
    let (mut nv, mut na, mut nm) = (0usize, 0usize, 0usize);
    let (mut local, mut stamp, mut gen) = (Vec::new(), Vec::new(), 0u32);
    for l in layers.iter().filter(|l| !l.idx.is_empty()) {
        let (r, g, b, a) = ((l.color >> 16 & 255) as f32 / 255.0, (l.color >> 8 & 255) as f32 / 255.0, (l.color & 255) as f32 / 255.0, (255 - (l.color >> 24)) as f32 / 255.0);
        let blend = if a < 1.0 { ",\"alphaMode\":\"BLEND\"" } else { "" };
        if nm > 0 { mats.push(',') }
        let (metal, rough) = match l.name {
            "finish_top" | "finish_bottom" | "hole_walls" => (0.94f32, 0.20f32),
            "copper_top" | "copper_bottom" => (0.92, 0.24),
            "mask_top" | "mask_bottom" | "mask_cu_top" | "mask_cu_bottom" => (0.0, 0.24),
            "silk_top" | "silk_bottom" => (0.0, 0.72),
            _ => (0.0, 0.76),
        };
        let _ = write!(mats, "{{\"name\":\"{}\",\"pbrMetallicRoughness\":{{\"baseColorFactor\":[{},{},{},{}],\"metallicFactor\":{},\"roughnessFactor\":{}}}{},\"doubleSided\":false}}", l.name, r, g, b, a, metal, rough, blend);
        let mut prims = String::new();
        for (k, p) in split_with_scratch(l, &mut local, &mut stamp, &mut gen).iter().enumerate() {
            pad4(&mut bin);
            let (po, pl) = (bin.len(), p.pos.len() * 12);
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for v in &p.pos { for i in 0..3 { lo[i] = lo[i].min(v[i]); hi[i] = hi[i].max(v[i]); bin.extend_from_slice(&v[i].to_le_bytes()) } }
            pad4(&mut bin);
            let (io, il) = (bin.len(), p.idx.len() * 2);
            for i in &p.idx { bin.extend_from_slice(&i.to_le_bytes()) }
            let _ = write!(views, "{}{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{},\"target\":34962}},{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{},\"target\":34963}}", if nv > 0 { "," } else { "" }, po, pl, io, il);
            let _ = write!(accs, "{}{{\"bufferView\":{},\"componentType\":5126,\"count\":{},\"type\":\"VEC3\",\"min\":[{},{},{}],\"max\":[{},{},{}]}},{{\"bufferView\":{},\"componentType\":5123,\"count\":{},\"type\":\"SCALAR\"}}",
                if na > 0 { "," } else { "" }, nv, p.pos.len(), lo[0], lo[1], lo[2], hi[0], hi[1], hi[2], nv + 1, p.idx.len());
            let _ = write!(prims, "{}{{\"attributes\":{{\"POSITION\":{}}},\"indices\":{},\"material\":{},\"mode\":4}}", if k > 0 { "," } else { "" }, na, na + 1, nm);
            nv += 2; na += 2;
        }
        if nm > 0 { meshes.push(','); nodes.push(','); scene.push(','); }
        let _ = write!(meshes, "{{\"name\":\"pcb3d_{}\",\"primitives\":[{}]}}", l.name, prims);
        let _ = write!(nodes, "{{\"name\":\"pcb3d_{}\",\"mesh\":{}}}", l.name, nm);
        let _ = write!(scene, "{}", nm);
        nm += 1;
    }
    pad4(&mut bin);
    let esc = escape_json(name);
    let mut json = format!("{{\"asset\":{{\"version\":\"2.0\",\"generator\":\"Backplane pcb3d\",\"extras\":{{\"name\":\"{}\"}}}},\"scene\":0,\"scenes\":[{{\"nodes\":[{}]}}],\"nodes\":[{}],\"meshes\":[{}],\"materials\":[{}],\"accessors\":[{}],\"bufferViews\":[{}],\"buffers\":[{{\"byteLength\":{}}}]}}",
        esc, scene, nodes, meshes, mats, accs, views, bin.len());
    while json.len() % 4 != 0 { json.push(' ') }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&0x46546C67u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    out.extend_from_slice(json.as_bytes());
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E4942u32.to_le_bytes());
    out.extend_from_slice(&bin);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glb_roundtrips_through_tris_and_escapes_asset_name() {
        let layers = vec![
            Layer { name: "substrate", color: 0x001a5c2a, pos: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]], idx: vec![0, 1, 2] },
            Layer { name: "empty", color: 0, pos: vec![], idx: vec![] },
            Layer { name: "copper_top", color: 0x00c8923a, pos: vec![[1.0, 1.0, 1.6], [5.0, 1.0, 1.6], [1.0, 5.0, 1.6]], idx: vec![0, 1, 2] },
        ];
        let bytes = glb(&layers, "rev\"f\\line\n1");
        assert_eq!(bytes.len() % 4, 0);
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), 0x46546C67);
        let jlen = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let doc: serde_json::Value = serde_json::from_slice(&bytes[20..20 + jlen]).unwrap();
        assert_eq!(doc["asset"]["extras"]["name"], "rev\"f\\line 1");
        assert_eq!(doc["nodes"].as_array().unwrap().len(), 2);
        let got = super::super::super::glb::tris(&bytes).unwrap();
        let want = tris(&layers);
        assert_eq!(got.len(), want.len());
        assert_eq!(got.len(), 2);
    }

    #[test]
    fn split_handles_layers_over_65535_vertices_into_multiple_primitives() {
        let n_tris = 22_000usize; // 66,000 unique vertices (> MAX_VERT = 65535)
        let mut pos = Vec::with_capacity(n_tris * 3);
        let mut idx = Vec::with_capacity(n_tris * 3);
        for i in 0..n_tris {
            let b = (i * 3) as u32;
            let x = i as f32;
            pos.push([x, 0.0, 0.0]);
            pos.push([x + 0.5, 0.0, 0.0]);
            pos.push([x, 0.5, 0.0]);
            idx.extend_from_slice(&[b, b + 1, b + 2]);
        }
        let layer = Layer { name: "copper_top", color: 0x00c8923a, pos, idx };
        let (mut local, mut stamp, mut gen) = (Vec::new(), Vec::new(), 0u32);
        let prims = split_with_scratch(&layer, &mut local, &mut stamp, &mut gen);
        assert_eq!(prims.len(), 2);
        assert!(prims.iter().all(|p| p.pos.len() <= MAX_VERT));
        assert_eq!(prims.iter().map(|p| p.idx.len() / 3).sum::<usize>(), n_tris);
    }
}
