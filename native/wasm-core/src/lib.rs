//! `bp-wasm-core`: Pure-Rust WebAssembly core for Backplane's wholly-in-browser mode.
//! Reuses Backplane's exact `bp-kicad-core` pure modules (`sexpr`, `board`, `schematic`,
//! `drawings`, `glb`, `ae_theme`, `strokefont`) with zero OS syscalls and zero GPL code.

#![allow(dead_code)]

#[path = "../../host/crates/bp-kicad-core/src/ae_theme.rs"]
pub mod ae_theme;
#[path = "../../host/crates/bp-kicad-core/src/board.rs"]
pub mod board;
#[path = "../../host/crates/bp-kicad-core/src/drawings.rs"]
pub mod drawings;
#[path = "../../host/crates/bp-kicad-core/src/fl.rs"]
pub mod fl;
#[path = "../../host/crates/bp-kicad-core/src/glb.rs"]
pub mod glb;
#[path = "../../host/crates/bp-kicad-core/src/schematic.rs"]
pub mod schematic;
#[path = "../../host/crates/bp-kicad-core/src/sexpr.rs"]
pub mod sexpr;
#[path = "../../host/crates/bp-kicad-core/src/strokefont.rs"]
pub mod strokefont;
#[path = "../../host/crates/bp-kicad-core/src/strokefont_data.rs"]
pub mod strokefont_data;

pub mod plot2d;
pub mod sc;

use std::cell::RefCell;

thread_local! {
    static RESULT_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn set_result(bytes: Vec<u8>) -> i32 {
    let len = bytes.len() as i32;
    RESULT_BUF.with(|cell| {
        *cell.borrow_mut() = bytes;
    });
    len
}

fn set_json_result(v: serde_json::Value) -> i32 {
    set_result(v.to_string().into_bytes())
}

/// Convert binary GLB into a compact binary mesh buffer for WebGL2 `Solid3DViewer`:
/// Header: `[u32 tri_count, f32 cx, f32 cy, f32 cz, f32 radius]` (20 bytes)
/// Body per triangle (3 vertices * 10 f32 = 30 f32): `[pos(3), nrm(3), rgba(4)]`.
pub fn parse_glb_mesh(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let tris = glb::tris(bytes).map_err(|_| "GLB too large or malformed".to_string())?;
    if tris.is_empty() {
        return Err("GLB contains no triangles".into());
    }
    let mut min_p = [f32::INFINITY; 3];
    let mut max_p = [f32::NEG_INFINITY; 3];
    for t in &tris {
        for v in [t.a, t.b, t.c] {
            for k in 0..3 {
                min_p[k] = min_p[k].min(v[k]);
                max_p[k] = max_p[k].max(v[k]);
            }
        }
    }
    let center = [
        0.5 * (min_p[0] + max_p[0]),
        0.5 * (min_p[1] + max_p[1]),
        0.5 * (min_p[2] + max_p[2]),
    ];
    let dx = 0.5 * (max_p[0] - min_p[0]);
    let dy = 0.5 * (max_p[1] - min_p[1]);
    let dz = 0.5 * (max_p[2] - min_p[2]);
    let radius = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);

    let mut out = Vec::with_capacity(20 + tris.len() * 3 * 10 * 4);
    out.extend_from_slice(&(tris.len() as u32).to_le_bytes());
    for c in center {
        out.extend_from_slice(&c.to_le_bytes());
    }
    out.extend_from_slice(&radius.to_le_bytes());

    for t in &tris {
        let e1 = [t.b[0] - t.a[0], t.b[1] - t.a[1], t.b[2] - t.a[2]];
        let e2 = [t.c[0] - t.a[0], t.c[1] - t.a[1], t.c[2] - t.a[2]];
        let mut n = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if nl > 1e-12 {
            n[0] /= nl;
            n[1] /= nl;
            n[2] /= nl;
        } else {
            n = [0.0, 0.0, 1.0];
        }
        let r = ((t.color >> 16) & 0xff) as f32 / 255.0;
        let g = ((t.color >> 8) & 0xff) as f32 / 255.0;
        let b = (t.color & 0xff) as f32 / 255.0;
        let a = 1.0 - (((t.color >> 24) & 0xff) as f32 / 255.0);
        for v in [t.a, t.b, t.c] {
            for f in [v[0], v[1], v[2], n[0], n[1], n[2], r, g, b, a] {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
    }
    Ok(out)
}

#[no_mangle]
pub extern "C" fn bp_version() -> u32 {
    0x0010_0400 // 0.16.4
}

#[no_mangle]
pub extern "C" fn bp_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[no_mangle]
pub unsafe extern "C" fn bp_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        let _ = Vec::from_raw_parts(ptr, 0, len);
    }
}

#[no_mangle]
pub extern "C" fn bp_result_ptr() -> *const u8 {
    RESULT_BUF.with(|cell| cell.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn bp_result_len() -> usize {
    RESULT_BUF.with(|cell| cell.borrow().len())
}

#[no_mangle]
pub unsafe extern "C" fn bp_parse_pcb(ptr: *const u8, len: usize, light: u32) -> i32 {
    let slice = if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    };
    set_json_result(plot2d::parse_pcb_plot(slice, light != 0))
}

#[no_mangle]
pub unsafe extern "C" fn bp_parse_sch(ptr: *const u8, len: usize, light: u32) -> i32 {
    bp_parse_sch_project(ptr, len, light, std::ptr::null(), 0)
}

#[no_mangle]
pub unsafe extern "C" fn bp_parse_sch_project(
    ptr: *const u8, len: usize, light: u32, project: *const u8, project_len: usize,
) -> i32 {
    let pro = if project.is_null() || project_len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(project, project_len)
    };
    let slice = if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    };
    set_json_result(plot2d::parse_sch_plot(slice, light != 0, pro))
}

#[no_mangle]
pub unsafe extern "C" fn bp_board_summary(ptr: *const u8, len: usize) -> i32 {
    let slice = if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    };
    set_json_result(plot2d::board_summary(slice))
}

#[no_mangle]
pub unsafe extern "C" fn bp_parse_sc(ptr: *const u8, len: usize) -> i32 {
    let slice = if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    };
    set_json_result(sc::parse_sc_container(slice))
}

#[no_mangle]
pub unsafe extern "C" fn bp_parse_glb(ptr: *const u8, len: usize) -> i32 {
    let slice = if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    };
    match parse_glb_mesh(slice) {
        Ok(buf) => set_result(buf),
        Err(err) => {
            set_result(err.into_bytes());
            -1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, data) in entries {
            let offset = out.len() as u32;
            let nb = name.as_bytes();
            // Local file header
            out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // store
            out.extend_from_slice(&0u16.to_le_bytes()); // time
            out.extend_from_slice(&0u16.to_le_bytes()); // date
            out.extend_from_slice(&0u32.to_le_bytes()); // crc
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(nb);
            out.extend_from_slice(data);

            // Central directory header
            cd.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&offset.to_le_bytes());
            cd.extend_from_slice(nb);
        }
        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        // EOCD
        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn parses_real_kicad_pcb_fixture() {
        let bytes = include_bytes!("../../../test/files/fixtures/plot/ecc83-pp.kicad_pcb");
        let plot = plot2d::parse_pcb_plot(bytes, false);
        assert_eq!(plot["ok"], true);
        assert_eq!(plot["fam"], "pcb");
        assert!(plot["chunks"].as_array().unwrap().len() > 5);
        assert!(plot["pieceCount"].as_u64().unwrap() > 100);

        let sum = plot2d::board_summary(bytes);
        assert_eq!(sum["ok"], true);
        assert!(sum["widthMm"].as_f64().unwrap() > 10.0);
        assert!(sum["footprintCount"].as_u64().unwrap() > 5);
    }

    #[test]
    fn parses_real_kicad_sch_fixture() {
        let bytes = include_bytes!("../../../test/files/fixtures/plot/ecc83-pp.kicad_sch");
        let plot = plot2d::parse_sch_plot(bytes, false, &[]);
        assert_eq!(plot["ok"], true);
        assert_eq!(plot["fam"], "sch");
        assert!(plot["chunks"].as_array().unwrap().len() > 3);
    }

    #[test]
    fn parses_solidcraft_sc_container() {
        let zip = make_stored_zip(&[
            ("container.json", br#"{"format":"solidcraft-container/1"}"#),
            (
                "document.json",
                br#"{"name":"Enclosure Assembly","units":"mm","links":{"bracket":{"path":"bracket.step","file_sha256":"abc123"}},"occurrences":[{"id":"occ1"}],"features":[{"id":"f1","type":"extrude","name":"Base Plate"}]}"#,
            ),
            ("blobs/bracket.step", b"ISO-10303-21;\nEND-ISO-10303-21;\n"),
        ]);
        let parsed = sc::parse_sc_container(&zip);
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["role"], "assembly");
        assert_eq!(parsed["title"], "Enclosure Assembly");
        assert_eq!(parsed["links"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["embeddedAssets"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["embeddedAssets"][0]["kind"], "step");
    }
}
