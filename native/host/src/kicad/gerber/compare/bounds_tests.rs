use super::*;

// Reference holder before the bounded scan.
fn full_scan<'a>(b: [f32; 4], g: &Grid, cells: &[bool], cands: &[(&'a Item, [f32; 4])]) -> Option<&'a Item> {
    let (i0, i1) = g.span(b[0], b[2], g.w, g.x0); let (j0, j1) = g.span(b[1], b[3], g.h, g.y0);
    if i1 <= i0 || j1 <= j0 { return None }
    let mut best: Option<(&Item, usize)> = None;
    for (it, ib) in cands {
        if ib[0] > b[2] || ib[2] < b[0] || ib[1] > b[3] || ib[3] < b[1] { continue }
        let mut sub = Grid { x0: g.x0 + i0 as f32 * CELL, y0: g.y0 + j0 as f32 * CELL, w: i1 - i0, h: j1 - j0, bits: vec![false; (i1 - i0) * (j1 - j0)] };
        sub.draw(&it.prim, true);
        SCANNED.with(|s| s.set(s.get() + sub.bits.len()));
        let mut n = 0;
        for j in 0..sub.h { for i in 0..sub.w { if sub.bits[j * sub.w + i] && cells[(j + j0) * g.w + i + i0] { n += 1 } } }
        if n > 0 && best.map_or(true, |x| n > x.1) { best = Some((it, n)) }
    }
    best.map(|x| x.0)
}

fn pt(x: f32, y: f32) -> Pt { Pt { x, y } }
fn item(prim: Prim, label: &str) -> Item {
    Item { ink: 0, sig: 0, key: String::new(), layer: 12, prim, info: Arc::from(label) }
}
fn pad(x: f32, y: f32, r: f32, label: &str) -> Item {
    item(Prim::Circ { c: pt(x, y), r, w: 0., fill: true }, label)
}

#[test]
fn scan_only_the_occupied_part_and_keep_the_first_tie() {
    let g = Grid::new([0., 0., 12., 10.]);
    let b = [1., 1., 11., 9.];
    let mask = vec![true; g.bits.len()];
    let pads = [pad(2., 2., 0.1, "pad first"), pad(8., 7., 0.1, "pad second")];
    let cands = pads.iter().map(|p| (p, bbox(&[p]))).collect::<Vec<_>>();
    let check = |lookup: Holder| {
        SCANNED.with(|s| s.set(0));
        let winner = lookup(b, &g, &mask, &cands).unwrap();
        assert!(std::ptr::eq(winner, &pads[0]));
        SCANNED.with(|s| s.get())
    };
    let before = check(full_scan);
    let n = check(holder);
    eprintln!("cells scanned: {before} full, {n} bounded");
    assert!(before >= 2 * 400 * 320);
    assert!((1..=200).contains(&n), "scanned {n} cells for two 8-cell diameters");
}

// A mark's primitive, colour, opacity, key and label must match in sequence.
// Also paint the marks by layer and colour and compare every cell, including empty cells.
fn same(b: [f32; 4], old: &(Vec<Item>, Vec<Layer>), new: &(Vec<Item>, Vec<Layer>)) {
    assert_eq!(old.1, new.1);
    assert_eq!(old.0.len(), new.0.len());
    for (i, (a, z)) in old.0.iter().zip(&new.0).enumerate() { assert_eq!(a, z, "mark {i}") }
    for layer in old.0.iter().map(|m| m.layer).collect::<std::collections::BTreeSet<_>>() {
        let inks = old.0.iter().filter(|m| m.layer == layer).map(|m| match m.prim {
            Prim::Tint { color, .. } => color,
            _ => panic!("unexpected comparison primitive"),
        }).collect::<std::collections::BTreeSet<_>>();
        for ink in inks {
            let paint = |marks: &[Item]| {
                let mut grid = Grid::new(b);
                for m in marks {
                    if m.layer == layer && matches!(m.prim, Prim::Tint { color, .. } if color == ink) {
                        grid.draw(&m.prim, true);
                    }
                }
                grid.bits
            };
            assert!(paint(&old.0) == paint(&new.0), "pixels on layer {layer} in {ink:x}");
        }
    }
}

fn small_pair() -> (Vec<Item>, Vec<Item>) {
    let board = (0..64).map(|i| pad(0.5 + (i % 8) as f32, 0.5 + (i / 8) as f32, 0.21, "pad 1;ref=U1")).collect::<Vec<_>>();
    let mut stale = board.clone();
    for m in &mut stale { if let Prim::Circ { c, .. } = &mut m.prim { c.x += 0.45 } }
    (stale, board)
}

#[test]
fn identical_stale_and_clipped_exports() {
    let (stale, board) = small_pair();
    let mut clipped = board.clone();
    clipped.push(pad(201., 1., 0.8, "pad edge")); // 8,000-cell grid clips the far side
    let mut far = board.clone();
    far.push(pad(200.7, 1., 1.2, "pad far"));
    for (export, design, identical) in [(&board, &board, true), (&stale, &board, false), (&clipped, &far, false)] {
        let old = compare_using(export, design, full_scan);
        assert_eq!(old.0.is_empty(), identical);
        same(bbox(&export.iter().chain(design).collect::<Vec<_>>()), &old, &compare(export, design));
    }
}

#[test]
fn random_layers_match_the_full_scan() {
    let mut seed = 0x5629_49ae_u32;
    let mut rand = || { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); seed >> 8 };
    for case in 0..2048 {
        let offset = [0., -31.07, 104.003, 1000.125][case % 4];
        let point = |i: u32, j: u32| pt(offset + (i % 112) as f32 * CELL, (j % 112) as f32 * CELL);
        let mut shape = || {
            let a = point(rand(), rand());
            let b = point(rand(), rand());
            let w = [0., CELL, 0.071, 0.4][rand() as usize % 4];
            let r = (rand() % 29 + 1) as f32 * CELL;
            let rect = vec![a, pt(b.x, a.y), b, pt(a.x, b.y)];
            match rand() % 6 {
                0 => Prim::Seg { a, b, w },
                1 => Prim::Circ { c: a, r, w, fill: rand() % 2 == 0 },
                2 => Prim::Poly { ps: rect, w, fill: rand() % 2 == 0 },
                3 => Prim::Tint { ps: rect, color: 0, alpha: 0 },
                4 => Prim::Circ { c: a, r: CELL / 2., w: 0., fill: true },
                _ => Prim::Line { ps: (0..=8).map(|k| {
                    let t = k as f32 * std::f32::consts::PI / 8.;
                    pt(a.x + r * t.cos(), a.y + r * t.sin())
                }).collect(), w },
            }
        };
        let mut board = vec![pad(offset, 1., 0.3, "pad first"), pad(offset, 1., 0.3, "pad second")];
        let mut export = vec![pad(offset + 0.6, 1., 0.3, "pad touching")];
        for i in 0..6 {
            board.push(item(shape(), &format!("track;net=B{i}")));
            export.push(item(shape(), "track"));
        }
        if case % 8 == 0 {
            // A zone with many edges spanning several bands, including crossings
            // outside the clipped rectangle and shared vertices on row centres.
            let ps = (0..80).map(|_| {
                let x = (rand() % 144) as f32 - 16.;
                let y = (rand() % 128) as f32 + 0.5;
                pt(offset + x * CELL, y * CELL)
            }).collect();
            let zone = Prim::Poly { ps, w: 0., fill: true };
            let mut regular = Grid::new([offset, 0., offset + 2., 2.5]);
            let mut bounded = Grid::new([offset, 0., offset + 2., 2.5]);
            regular.draw(&zone, true);
            let area = bounded.raster::<true>(&zone, true);
            assert!(regular.bits == bounded.bits, "zone {case}");
            for (k, &set) in bounded.bits.iter().enumerate() {
                if set {
                    assert!((area.left..area.right).contains(&(k % bounded.w)));
                    assert!((area.top..area.bottom).contains(&(k / bounded.w)));
                }
            }
            board.push(item(zone, "zone;net=GND"));
        }
        let b = bbox(&board.iter().chain(&export).collect::<Vec<_>>());
        let run = |lookup| {
            let (marks, l) = one_layer(&export, &board, &[], b, "F.Cu", 12, false, lookup).unwrap();
            (marks, vec![l])
        };
        same(b, &run(full_scan), &run(holder));

        // Also compare the winner for a partial rectangle and an irregular mask.
        let g = Grid::new(b);
        let cands = board.iter().map(|it| (it, bbox(&[it]))).collect::<Vec<_>>();
        let mask = (0..g.bits.len()).map(|_| rand() % 3 == 0).collect::<Vec<_>>();
        let clip = [offset, 0.5, offset + 1.4, 1.5];
        assert_eq!(full_scan(clip, &g, &mask, &cands), holder(clip, &g, &mask, &cands), "case {case}");
    }
}

/// Run against a local export without checking large design fixtures into the tree.
#[test]
#[ignore = "set BP_COMPARE_BOARD and BP_COMPARE_GERBERS to a board and its Gerber directory"]
fn real_export_matches_full_scan() {
    use super::super::super::{plotgen, sexpr};
    let path = std::path::PathBuf::from(std::env::var_os("BP_COMPARE_GERBERS").unwrap());
    let bytes = std::fs::read(std::env::var_os("BP_COMPARE_BOARD").unwrap()).unwrap();
    let design = plotgen::board_items(&sexpr::forms(&bytes).unwrap());
    let export = super::super::read_set_in(&path, None).items;
    assert!(!design.is_empty() && !export.is_empty());
    let old = compare_using(&export, &design, full_scan);
    let new = compare(&export, &design);
    same(bbox(&design.iter().chain(&export).collect::<Vec<_>>()), &old, &new);
    eprintln!("matched {} layers and {} marks", old.1.len(), old.0.len());
}
