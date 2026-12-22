//! core/plot's making of a plot, and server/plot's `Pv.child`, in Rust: a board or schematic file to the same `Plot`
//! child prints, and the same info file. Items become pieces (integer micrometres), sorted by (layer, mode, width, bucket, ink, key hash),
//! runs of one rank and ink become chunks of delta-coded varints. Pieces of one rank and key hash keep the order sort leaves them in:
//! the forms are dealt into hands as Pcb2.par deals them and the items as Piece.psort does, and the sorts and merges are stable alike.
use super::board::{self, Info, Item, Prim, Pt};
use super::fl;
use super::plot::{Chunk, Plot, Rect};
use super::schematic;
use super::sexpr;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Num.um: millimetres to micrometres, two's complement
pub fn um(x: f32) -> u32 { if x < 0.0 { 0u32.wrapping_sub(fl::to_u32(fl::round((-x) * 1000.0))) } else { fl::to_u32(fl::round(x * 1000.0)) } }
fn zig(d: u32) -> u32 { (d << 1) ^ 0u32.wrapping_sub(d >> 31) }

// LO.Look — American Embedded Dark default (parsed from assets/kicad/colors/american-embedded-dark.json).
fn look_board(i: u32) -> (u32, u32) {
    bp_kicad_core::ae_theme::board_look(false, i)
}
/// A Gerber set (kicad/gerber): the board's colours, and the fab layers a board view leaves out drawn too (the mask's openings, the
/// paste, the courtyards and fab drawings), each toggled in the layer list
fn look_gerber(i: u32) -> (u32, u32) {
    bp_kicad_core::ae_theme::gerber_look(false, i)
}
/// Cadence Allegro-style Net-Color / PDN plot kind (pitch-black canvas, copper/pads/vias/zones colored by electrical net & bus group).
pub const NETCOLOR: u32 = 5;

/// 16-slot Cadence Allegro Net-Color / PDN palette: power rails, GND planes, clocks/diff pairs, parallel data/address buses, serial, analog, reset.
/// Slot 0 is intentionally muted slate-blue so power rails, GND, clocks and signal buses stand out cleanly against `#000000`.
pub const NET_PALETTE: [(u32, &str); 16] = [
    (0x4e687a, "Misc"),      // 0: unnamed / generic single-ended nets
    (0x1e78ff, "GND"),       // 1: ground planes, returns, mounting holes — royal blue
    (0xffe600, "+5V/PWR"),   // 2: primary power (+5V, +12V, +24V, VBUS, VIN, VBAT, MAIN_POWER) — electric gold
    (0xff1e90, "+3V3"),      // 3: 3.3V rail — hot neon magenta
    (0x39ff14, "1.35/1.8V"), // 4: mid-voltage / DRAM rail (+1V8, +1V5, +1V35, VDDQ) — neon lime green
    (0xff8c32, "CORE"),      // 5: core power (+1V25, +1V2, +1V1, +1V0, VCORE) — warm neon peach/amber
    (0xb24bff, "VREF/AUX"),  // 6: reference / termination / analog rails (+0V675, VREF, VTT, AVDD) — electric violet
    (0x00ffa6, "SW/REG"),    // 7: switching nodes / regulators / Power netclass fallback — neon mint
    (0xff2438, "CLK/DQS"),   // 8: clocks & strobes (CK, CLK, DQS, OSC, XTAL) — vivid crimson red
    (0xff4d6d, "DIFF"),      // 9: high-speed differential pairs (USB, HDMI, PCIE, ETH, SDI, *_P/*_N) — neon coral-red
    (0x00f0ff, "DATA"),      // 10: parallel data buses (DQ, DATA, DM, D0..31) — blazing electric cyan
    (0x00d4b8, "ADDR/CMD"),  // 11: address / command / bank buses (DDR_A*, BA*, CAS, RAS, WE, CS, CKE, ODT) — sky-teal
    (0xc8ff2e, "SERIAL"),    // 12: serial / debug buses (SPI, QSPI, I2C, SDA, SCL, UART, CAN, SWD, JTAG) — chartreuse
    (0xff6ec7, "PWR2"),      // 13: secondary power rails (+3V0, +2V5, VDD*, VCC*, VOUT) — neon pink
    (0xffa64d, "ANALOG"),    // 14: analog / sense nets (ADC, DAC, AIN, SENSE, ISNS, VSNS) — soft neon orange
    (0xffe066, "CTRL/RST"),  // 15: reset / enable / status (RST, RESET, EN, PG, PGOOD, IRQ, INT) — warm yellow
];

/// Structural non-copper colors in Net-Color / PDN mode (copper layers 5..=13 and vias 23 take their net bucket in `chunk_look`).
fn look_netcolor(i: u32) -> (u32, u32) {
    match i {
        5..=13 => (0x4e687a, 220),  // copper layers kept visible; actual colour comes from net bucket
        23 => (0xe8f4ff, 255),      // vias — coloured by net bucket in chunk_look
        24 => (0x000000, 255),      // hole — pitch-black drill knockout
        22 => (0xffffff, 255),      // Edge.Cuts — razor-sharp pure white board outline
        16 => (0xb8dce6, 175),      // F.SilkS — crisp cyan-white silkscreen
        3 => (0x3d7a8a, 105),       // B.SilkS — subtle teal back silkscreen
        17 => (0x30e8a0, 95),       // F.CrtYd — subtle neon mint package outlines (Allegro style)
        1 => (0x1a7a5c, 65),        // B.CrtYd — faint back package outlines
        19..=21 => (0x66a3c2, 120), // Dwgs.User / Cmts.User / Margin
        _ => (0, 0),
    }
}

/// Optional KiCad `.kicad_pro` net-color & netclass rules loaded alongside a `.kicad_pcb` for Net-Color mode.
#[derive(Clone, Debug, Default)]
pub struct NetTheme {
    pub colors: HashMap<String, u32>,
    pub patterns: Vec<(String, String)>,
}

fn parse_kicad_color(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix('#') {
        if hex.len() >= 6 { return u32::from_str_radix(&hex[..6], 16).ok(); }
    }
    let inner = t.strip_prefix("rgba(").or_else(|| t.strip_prefix("rgb("))?.strip_suffix(')')?;
    let mut parts = inner.split(',').map(|p| p.trim().parse::<f32>().ok());
    let (r, g, b) = (parts.next()??, parts.next()??, parts.next()??);
    Some(((r.clamp(0.0, 255.0) as u32) << 16) | ((g.clamp(0.0, 255.0) as u32) << 8) | (b.clamp(0.0, 255.0) as u32))
}

fn glob_match(pat: &str, text: &str) -> bool {
    let (p, t) = (pat.as_bytes(), text.as_bytes());
    let (mut pi, mut ti, mut star, mut m) = (0usize, 0usize, None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi].eq_ignore_ascii_case(&t[ti])) {
            pi += 1; ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi); m = ti; pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1; m += 1; ti = m;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' { pi += 1; }
    pi == p.len()
}

impl NetTheme {
    /// Load explicit `net_settings.net_colors` and `net_settings.netclass_patterns` from the sibling `.kicad_pro` if present.
    pub fn for_pcb(path: &str) -> NetTheme {
        if path.is_empty() { return NetTheme::default(); }
        let low = path.to_ascii_lowercase();
        let Some(stem) = low.strip_suffix(".kicad_pcb").map(|s| &path[..s.len()]) else { return NetTheme::default(); };
        let Ok(raw) = std::fs::read_to_string(format!("{stem}.kicad_pro")) else { return NetTheme::default(); };
        Self::from_pro_str(&raw)
    }

    pub fn from_pro_str(raw: &str) -> NetTheme {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) else { return NetTheme::default(); };
        let ns = &v["net_settings"];
        let mut theme = NetTheme::default();
        if let Some(obj) = ns["net_colors"].as_object() {
            for (k, val) in obj {
                if let Some(c) = val.as_str().and_then(parse_kicad_color) {
                    theme.colors.insert(k.clone(), c);
                }
            }
        }
        if let Some(arr) = ns["netclass_patterns"].as_array() {
            for row in arr {
                if let (Some(pat), Some(cls)) = (row["pattern"].as_str(), row["netclass"].as_str()) {
                    if !pat.is_empty() && !cls.is_empty() {
                        theme.patterns.push((pat.to_string(), cls.to_string()));
                    }
                }
            }
        }
        theme
    }

    fn netclass_of(&self, net: &str) -> Option<&str> {
        self.patterns.iter().find(|(pat, _)| glob_match(pat, net)).map(|(_, cls)| cls.as_str())
    }

    /// Resolve a net's `(palette_slot, explicit_kicad_pro_rgb)` for Cadence Allegro Net-Color / PDN mode.
    pub fn classify(&self, net: &str) -> (u32, Option<u32>) {
        let explicit = self.colors.get(net).copied();
        let slot = net_slot(net, self.netclass_of(net));
        (slot, explicit)
    }
}

fn has_token(u: &str, tok: &str) -> bool {
    if u == tok { return true; }
    for part in u.split(|c: char| !c.is_ascii_alphanumeric()) {
        if part == tok { return true; }
    }
    false
}

/// Deterministic Cadence Allegro Net-Color / PDN classifier: maps any KiCad/Altium net name (plus optional `.kicad_pro` netclass) to palette slot `0..=15`.
pub fn net_slot(net: &str, netclass: Option<&str>) -> u32 {
    let trimmed = net.trim();
    if trimmed.is_empty() || trimmed == "0" || trimmed.starts_with("unconnected-") || trimmed.starts_with("Net-(") {
        return 0;
    }
    let leaf = trimmed.rsplit('/').next().unwrap_or(trimmed);
    let u = leaf.to_ascii_uppercase();

    // 1: Ground / Return planes
    if u == "GND" || u == "0V" || u == "GNDA" || u == "GNDD" || u == "GNDP" || u == "AGND" || u == "DGND" || u == "PGND" || u == "SGND" || u == "CGND" || u == "EGND" || u == "SHIELD" || u == "EARTH"
        || u.starts_with("GND_") || u.ends_with("_GND") || u.starts_with("VSS") || u.ends_with("_VSS") || has_token(&u, "GND") || has_token(&u, "VSS") {
        return 1;
    }
    // 7: Switching / regulator nodes (SW_*, BOOT*, BST*, PHASE*, LX*) — checked before voltage rails so SW_1V35/BOOT_3V3 stay distinct
    if u.starts_with("SW_") || u.starts_with("SW0") || u.starts_with("SW1") || u.starts_with("SW2") || u.starts_with("SW3") || u == "SW"
        || u.starts_with("BOOT") || u.starts_with("BST") || u.contains("_BOOT") || u.contains("PHASE") || u.starts_with("REG_") || u.starts_with("LX_") {
        return 7;
    }
    // 2: Primary high-current power (+5V, +12V, +24V, VBUS, VIN, VBAT, MAIN_POWER)
    if u.starts_with("+5V") || u == "5V" || u == "5V0" || u.starts_with("+5.0") || u.starts_with("5V_")
        || u.starts_with("+12V") || u == "12V" || u.starts_with("+24V") || u == "24V" || u.starts_with("+48V") || u == "48V"
        || u.contains("VBUS") || u.contains("MAIN_POWER") || u.contains("MAIN_PWR") || u.starts_with("VIN") || u.starts_with("VBAT") || u.starts_with("VSYS") || u == "DC_IN" || u == "PWR_IN" {
        return 2;
    }
    // 3: +3V3 rail
    if u.starts_with("+3V3") || u.starts_with("+3.3") || u == "3V3" || u == "3.3V" || u.contains("3V3") || u.contains("3_3V") {
        return 3;
    }
    // 4: Mid-voltage / DRAM rail (+1V8, +1V5, +1V35, VDDQ, VDRAM)
    if u.starts_with("+1V8") || u.starts_with("+1.8") || u == "1V8" || u.contains("1V8")
        || u.starts_with("+1V5") || u.starts_with("+1.5") || u == "1V5" || u.contains("1V5")
        || u.starts_with("+1V35") || u.starts_with("+1.35") || u == "1V35" || u.contains("1V35")
        || u.contains("VDDQ") || u.contains("VDRAM") || u.contains("VDDR") {
        return 4;
    }
    // 5: Core power (+1V25, +1V2, +1V1, +1V0, +0V9, +0V8, VCORE)
    if u.starts_with("+1V25") || u.starts_with("+1.25") || u.contains("1V25")
        || u.starts_with("+1V2") || u.starts_with("+1.2") || u == "1V2" || u.contains("1V2")
        || u.starts_with("+1V1") || u.starts_with("+1.1") || u == "1V1"
        || u.starts_with("+1V0") || u.starts_with("+1.0") || u == "1V0" || u == "1V"
        || u.starts_with("+0V9") || u.starts_with("+0V8") || u.contains("VCORE") || u.contains("VDD_CORE") {
        return 5;
    }
    // 6: Reference / termination / analog supply (+0V675, +0V75, VREF, VTT, AVDD, PVDD)
    if u.starts_with("+0V6") || u.starts_with("+0V7") || u.contains("0V675") || u.contains("0V75")
        || u.contains("VREF") || u.contains("VTT") || u.contains("AVDD") || u.contains("PVDD") || u.contains("VCCA") || u.contains("VDDA") {
        return 6;
    }
    // 13: Secondary / generic power rails (+3V0, +2V5, +*, -*, VDD*, VCC*, VOUT*)
    if u.starts_with('+') || u.starts_with('-') || u.starts_with("VDD") || u.starts_with("VCC") || u.starts_with("VOUT") || u.starts_with("VAUX") || u.starts_with("VPP") || u.starts_with("PWR_") {
        return 13;
    }
    // 8: Clocks & Strobes (CK, CLK, DQS, OSC, XTAL)
    if u.contains("CLK") || u.contains("DQS") || u.contains("_CK_") || u.ends_with("_CK") || u.ends_with("_CKP") || u.ends_with("_CKN")
        || has_token(&u, "CK") || u.contains("OSC") || u.contains("XTAL") {
        return 8;
    }
    // 15: Reset / Enable / Power-good / Interrupts (checked BEFORE generic *_N diff pairs so DDR_RESET_N stays here)
    if has_token(&u, "RST") || u.contains("RESET") || has_token(&u, "NRST") || u.ends_with("_EN") || u.starts_with("EN_") || u == "EN"
        || has_token(&u, "PG") || u.contains("PGOOD") || has_token(&u, "IRQ") || has_token(&u, "INT") || u.contains("PWRGD") {
        return 15;
    }
    // 10: Parallel Data buses (DQ*, DATA*, DM0..7, DDR_D*)
    if u.contains("DQ") || u.contains("DATA") || u.contains("_DM") || u.starts_with("DM")
        || u.starts_with("DDR_D") || u.starts_with("RAM_D") || u.starts_with("BUS_D") {
        return 10;
    }
    // 11: Address / Command / Bank buses (DDR_A*, ADDR*, BA*, CAS, RAS, WE, CS, CKE, ODT — checked BEFORE *_N diff pairs!)
    if u.contains("ADDR") || u.starts_with("DDR_A") || u.contains("_BA") || u.starts_with("BA")
        || u.contains("CAS") || u.contains("RAS") || u.contains("CKE") || u.contains("ODT")
        || u.contains("_WE") || u.contains("_CS") || u.contains("_ACT") || u.contains("_BG") || u.contains("ZQ") {
        return 11;
    }
    // 12: Serial & Debug buses (SPI, QSPI, I2C, SDA, SCL, UART, TXD, RXD, CAN, SWD, JTAG)
    if u.contains("SPI") || u.contains("I2C") || has_token(&u, "SDA") || has_token(&u, "SCL")
        || u.contains("MOSI") || u.contains("MISO") || u.contains("UART") || u.contains("TXD") || u.contains("RXD")
        || has_token(&u, "CAN") || u.contains("SWD") || u.contains("JTAG") || u.contains("MDIO") {
        return 12;
    }
    // 9: High-speed Differential Pairs (USB, HDMI, PCIE, ETH, SDI, LVDS, MIPI, *_P/*_N, *+/-)
    if u.contains("USB") || u.contains("HDMI") || u.contains("PCIE") || u.contains("ETH") || u.contains("RGMII")
        || u.contains("SDI") || u.contains("LVDS") || u.contains("MIPI") || u.contains("SFP") || u.contains("TMDS")
        || u.ends_with("_P") || u.ends_with("_N") || u.ends_with("_DP") || u.ends_with("_DM") || u.ends_with('+') || u.ends_with('-') {
        return 9;
    }
    // 14: Analog / Sense nets
    if u.contains("ADC") || u.contains("DAC") || u.contains("AIN") || u.contains("SENSE") || u.contains("ISNS") || u.contains("VSNS") || u.contains("NTC") || u.contains("THERM") {
        return 14;
    }
    // Fallback: sibling .kicad_pro netclass patterns
    if let Some(cls) = netclass {
        let cu = cls.to_ascii_uppercase();
        if cu.contains("GND") { return 1; }
        if cu.contains("PWR") || cu.contains("POWER") { return 7; }
        if cu.contains("CLK") { return 8; }
        if cu.contains("DIFF") || cu.contains("HS") || cu.contains("USB") { return 9; }
        if cu.contains("DDR") || cu.contains("MEM") || cu.contains("BUS") { return 11; }
    }
    0
}

/// The kind of a Gerber set's plot (look_gerber; its outline from Edge.Cuts, as a board's)
pub const GERBER: u32 = 2;
fn look_plain(kind: u32, layer: u32) -> (u32, u32) { match kind { 1 => schematic::look(layer), GERBER => look_gerber(layer), NETCOLOR => look_netcolor(layer), _ => look_board(layer) } }
pub const DIFF: u32 = 8;
/// Look.of: a layer's colour and opacity in a board (0), a schematic (1), or a comparison of either (kind | DIFF)
pub fn look(kind: u32, layer: u32) -> (u32, u32) {
    if kind < DIFF { return look_plain(kind, layer) }
    if (26..=28).contains(&layer) { return (match layer { 26 => 15026253, 27 => 16098596, _ => 3187820 }, 235) }
    // a Gerber set against its board: its layers grey beneath (its differences are tints in their own colours: kicad/gerber/compare.rs),
    // light enough to read as the copper round a difference on a dark ground and dark enough on a light one
    if kind & 7 == GERBER { let (_, al) = look_plain(GERBER, layer); return (0x8a919c, if al == 0 { 0 } else { (al * 2 / 3).max(90) }) }
    let (c, a) = look_plain(kind & 7, layer);
    (c, a / 3)
}

// Rank: layer, mode, width, bucket in one U32: 5 + 2 + 21 + 4 bits
fn rank_of(layer: u32, mode: u32, width: u32, kh: u32) -> u32 { (layer << 27) | (mode << 25) | (width.min(2097151) << 4) | (kh & 15) }
fn fnv(s: &str, mut h: u32) -> u32 { for c in s.chars() { h = (h ^ c as u32).wrapping_mul(16777619) } h }

pub struct Piece { rank: u32, ink: u32, kh: u32, n: u32, ints: Vec<u32>, info: Info }
fn ints(ps: &[Pt], closed: bool) -> (u32, Vec<u32>) {
    let n = ps.len() + (closed && !ps.is_empty()) as usize;
    let mut v = Vec::with_capacity(n * 2);
    for p in ps { v.push(um(p.x)); v.push(um(p.y)) }
    if closed { if let Some(p) = ps.first() { v.push(um(p.x)); v.push(um(p.y)) } }
    (n as u32, v)
}
fn ring(c: Pt, r: f32) -> Vec<Pt> {
    // Keep small circles at 32 segments; scale smoothly up to 128 for large circles so deep zoom shows no faceting (chord error <= 5 um).
    let segs = if r <= 1.0 {
        32u32
    } else {
        let cos_a = (1.0 - (0.005 / r).min(0.5)).clamp(-1.0, 1.0);
        ((fl::PI / cos_a.acos()).ceil() as u32).clamp(32, 128)
    };
    (0..=segs).map(|i| { let a = (i as f32 / segs as f32) * (2.0 * fl::PI); Pt { x: c.x + r * fl::cos(a), y: c.y + r * fl::sin(a) } }).collect()
}
/// Piece.prim: how one primitive is drawn: its mode, width and points. `bucket` fills the low 4 bits of `rank` (normally `kh & 15`, or net palette slot in `NETCOLOR` mode).
fn piece_bucket(p: Prim, layer: u32, bucket: u32, kh: u32, ink: u32, info: Info) -> Piece {
    let (mode, width, (n, xs)) = match p {
        Prim::Seg { a, b, w } => (1, um(w), ints(&[a, b], false)),
        Prim::Line { ps, w } => (1, um(w), ints(&ps, false)),
        Prim::Circ { c, r, fill: true, .. } => (2, um(r * 2.0), ints(&[c], false)),
        Prim::Circ { c, r, w, fill: false } => (1, um(w), ints(&ring(c, r), false)),
        Prim::Poly { ps, fill: true, .. } => (0, 0, ints(&ps, false)),
        Prim::Poly { ps, w, fill: false } => (1, um(w), ints(&ps, true)),
        Prim::Tint { ps, color, alpha } => (0, board::tint_code(color, alpha), ints(&ps, false)),
    };
    Piece { ink, rank: rank_of(layer, mode, width, bucket), kh, n, ints: xs, info }
}

/// Box: signed extents
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bx { x0: i32, y0: i32, x1: i32, y1: i32 }
impl Bx {
    pub fn empty() -> Bx { Bx { x0: i32::MAX, y0: i32::MAX, x1: i32::MIN, y1: i32::MIN } }
    fn pt(&mut self, x: u32, y: u32) { let (x, y) = (x as i32, y as i32); self.x0 = self.x0.min(x); self.y0 = self.y0.min(y); self.x1 = self.x1.max(x); self.y1 = self.y1.max(y) }
    fn with(&mut self, o: &Bx) { self.x0 = self.x0.min(o.x0); self.y0 = self.y0.min(o.y0); self.x1 = self.x1.max(o.x1); self.y1 = self.y1.max(o.y1) }
    fn rect(&self) -> Rect { Rect { x0: self.x0 as u32, y0: self.y0 as u32, x1: self.x1 as u32, y1: self.y1 as u32 } }
    fn edge_pts(&mut self, ps: &[Pt], r: f32) { for p in ps { self.pt(um(p.x - r), um(p.y - r)); self.pt(um(p.x + r), um(p.y + r)) } }
    /// Edge.prim: a board's rectangle takes a circle to its radius, stroke widths left out
    fn edge(&mut self, p: &Prim) {
        match p {
            Prim::Seg { a, b, .. } => self.edge_pts(&[*a, *b], 0.0),
            Prim::Line { ps, .. } | Prim::Poly { ps, .. } | Prim::Tint { ps, .. } => self.edge_pts(ps, 0.0),
            Prim::Circ { c, r, .. } => self.edge_pts(&[*c], *r),
        }
    }
}

// Work over the cores
const BLOCK: usize = 16;
fn workers() -> usize { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(8) }
/// f(0..n) on a few threads of their own (a panic comes back here), answers in order.
fn par_map<T: Send>(n: usize, f: &(dyn Fn(usize) -> T + Sync)) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let parts: Vec<Vec<(usize, T)>> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..workers().min(n.max(1))).map(|_| std::thread::Builder::new().stack_size(16 << 20).spawn_scoped(s, || {
            let mut v = vec![];
            loop {
                let a = next.fetch_add(BLOCK, Ordering::Relaxed);
                if a >= n { break }
                for i in a..(a + BLOCK).min(n) { v.push((i, f(i))) }
            }
            v
        }).expect("a plot thread")).collect();
        hs.into_iter().map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    });
    let mut out: Vec<Option<T>> = (0..n).map(|_| None).collect();
    for p in parts { for (i, t) in p { out[i] = Some(t) } }
    out.into_iter().map(|t| t.unwrap()).collect()
}
/// Board.deal, Part.deal, Item.deal: alternately into two hands, each newest first
fn deal(fs: Vec<u32>) -> (Vec<u32>, Vec<u32>) {
    let (mut a, mut b) = (Vec::with_capacity(fs.len() / 2 + 1), Vec::with_capacity(fs.len() / 2 + 1));
    for f in fs { a.push(f); std::mem::swap(&mut a, &mut b) }
    a.reverse(); b.reverse();
    (a, b)
}
fn hands(d: u32, fs: Vec<u32>, out: &mut Vec<u32>) { if d == 0 { out.extend(fs) } else { let (a, b) = deal(fs); hands(d - 1, a, out); hands(d - 1, b, out) } }
/// the forms in the order Pcb2.par and Sch.par leave their items
fn form_order(n: usize) -> Vec<u32> { let mut o = Vec::with_capacity(n); hands(8, (0..n as u32).collect(), &mut o); o }

type OrderedPiece = ((u32, u32, u32), u32); // (rank, authored ink, key hash), index
/// Piece.psort: items dealt into 2^d hands, each hand's pieces (backwards, as Piece.of makes them) sorted, hands merged, the first hand first among equals
fn psort(d: u32, its: Vec<u32>, ps: &[Option<Piece>]) -> Vec<OrderedPiece> {
    if d == 0 {
        let mut v: Vec<OrderedPiece> = its.iter().rev().filter_map(|i| ps[*i as usize].as_ref().map(|p| ((p.rank, p.ink, p.kh), *i))).collect();
        v.sort_by_key(|e| e.0);
        return v
    }
    let big = its.len() >= 1 << 16 && d >= 3;
    let (a, b) = deal(its);
    let (x, y) = if big { std::thread::scope(|s| { let h = s.spawn(|| psort(d - 1, a, ps)); let y = psort(d - 1, b, ps); (h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)), y) }) } else { (psort(d - 1, a, ps), psort(d - 1, b, ps)) };
    let mut o = Vec::with_capacity(x.len() + y.len());
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() { if x[i].0 <= y[j].0 { o.push(x[i]); i += 1 } else { o.push(y[j]); j += 1 } }
    o.extend_from_slice(&x[i..]); o.extend_from_slice(&y[j..]);
    o
}

struct Enc<'p> { d: Vec<u8>, px: u32, py: u32, h: u32, tab: HashMap<&'p str, u32>, info: String }
impl<'p> Enc<'p> {
    fn put(&mut self, c: u8) { self.d.push(c); self.h = (self.h ^ c as u32).wrapping_mul(16777619) }
    fn num(&mut self, mut z: u32) { while z >= 128 { self.put((z & 127) as u8 | 128); z >>= 7 } self.put(z as u8) }
    fn pts(&mut self, xs: &[u32]) {
        for q in xs.chunks_exact(2) { let (x, y) = (q[0], q[1]); let (dx, dy) = (x.wrapping_sub(self.px), y.wrapping_sub(self.py)); self.px = x; self.py = y; self.num(zig(dx)); self.num(zig(dy)) }
    }
    fn idx(&mut self, s: &'p str) {
        let i = match self.tab.get(s) { Some(i) => *i, None => { let n = self.tab.len() as u32; self.tab.insert(s, n); self.info.push_str(s); self.info.push('\0'); n } };
        self.num(i)
    }
}
/// Chunk.tint: fills with a width are tints, their colour their own; in `NETCOLOR` mode copper & vias take their 4-bit net bucket; the rest take their layer's.
fn chunk_look(kind: u32, rank: u32) -> (u32, u32) {
    let (layer, mode, width, bucket) = (rank >> 27, (rank >> 25) & 3, (rank >> 4) & 2097151, rank & 15);
    if mode == 0 && width != 0 { return (board::tint_color(width), board::tint_alpha(width)); }
    if (kind & 7) == NETCOLOR && (matches!(layer, 5..=13) || layer == 23) {
        let color = NET_PALETTE[bucket as usize].0;
        let base_alpha = if layer == 23 { 255 } else if bucket == 0 { 165 } else { 242 };
        let alpha = if kind >= DIFF { base_alpha / 3 } else { base_alpha };
        return (color, alpha);
    }
    look(kind, layer)
}
/// Chunk.of: one run of equal rank. Its sig is the running hash of the bytes, on through the info table last char first, xor the rank and ink.
fn chunk(run: &[OrderedPiece], ps: &[Option<Piece>], kind: u32) -> (Chunk, String) {
    let ((rank, ink, _), _) = run[0];
    let (layer, mode, width) = (rank >> 27, (rank >> 25) & 3, (rank >> 4) & 2097151);
    let mut e = Enc { d: Vec::new(), px: 0, py: 0, h: board::FNV, tab: HashMap::new(), info: String::new() };
    for (_, i) in run {
        let p = ps[*i as usize].as_ref().unwrap();
        e.idx(&p.info);
        if mode != 2 { e.num(p.n) }
        e.pts(&p.ints);
    }
    let (color, alpha) = if ink == 0 { chunk_look(kind, rank) } else {
        (super::plot::AUTHORED | (ink & 0xffffff), ink >> 24)
    };
    let mut h = e.h;
    for c in e.info.chars().rev() { h = (h ^ c as u32).wrapping_mul(16777619) }
    (Chunk { sig: h ^ rank ^ ink, layer, color, alpha, mode, width, d: e.d, info: String::new() }, e.info)
}

/// Plot.of: the chunks of some pieces in item order (None: a hidden layer's), their extent, and the board's rectangle; beside it the info file (Infos.file).
fn plot_of(ps: Vec<Option<Piece>>, kind: u32, edge: Bx) -> (Plot, String) {
    let sorted = psort(5, (0..ps.len() as u32).collect(), &ps);
    let group = |&((rank, ink, _), _): &OrderedPiece| (rank, ink);
    let runs: Vec<_> = sorted.chunk_by(|a, b| group(a) == group(b)).collect();
    let mut bx = Bx::empty();
    for p in ps.iter().flatten() { for q in p.ints.chunks_exact(2) { bx.pt(q[0], q[1]) } }
    let done = par_map(runs.len(), &|i| chunk(runs[i], &ps, kind));
    let mut infos = String::new();
    let mut cs = Vec::with_capacity(done.len());
    for (c, t) in done { infos.push_str(&format!("{} {} ", c.sig, t.chars().count())); infos.push_str(&t); infos.push('\n'); cs.push(c) }
    (Plot { cs, b: bx.rect(), thick: 1600, solid: None, edge: edge.rect(), note: String::new(), warn: false }, infos)
}
/// a piece per item with its layer's opacity; the edge box beside; infos shared within the thread (a board has few distinct ones)
struct Shown { kind: u32, edge_layer: u32, net_theme: NetTheme }
thread_local! { static SEEN: std::cell::RefCell<HashSet<Info>> = std::cell::RefCell::new(HashSet::new()); }
fn shared(i: Info) -> Info { SEEN.with(|m| { let mut m = m.borrow_mut(); match m.get(&*i) { Some(a) => a.clone(), None => { m.insert(i.clone()); i } } }) }
impl Shown {
    #[cfg(test)]
    fn new(kind: u32) -> Shown { Self::with_theme(kind, NetTheme::default()) }
    fn with_theme(kind: u32, net_theme: NetTheme) -> Shown { Shown { kind, edge_layer: if kind & 7 != 1 { board::EDGE } else { u32::MAX }, net_theme } }
    fn take(&self, mut it: Item, edge: &mut Bx) -> Option<Piece> {
        if it.layer == self.edge_layer { edge.edge(&it.prim) }
        if look(self.kind, it.layer).1 == 0 { return None }
        let kh = fnv(&it.key, board::FNV);
        if (self.kind & 7) == NETCOLOR && (matches!(it.layer, 5..=13) || it.layer == 23) {
            let net_name = field(&it.info, "net").unwrap_or("");
            let (slot, explicit) = self.net_theme.classify(net_name);
            let dim = self.kind >= DIFF;
            if it.info.starts_with("zone") {
                if let Prim::Poly { ps, fill: true, .. } = it.prim {
                    let color = explicit.unwrap_or(NET_PALETTE[slot as usize].0);
                    let base_alpha = if slot == 0 { 52 } else { 96 };
                    let alpha = if dim { base_alpha / 3 } else { base_alpha };
                    it.prim = Prim::Tint { ps, color, alpha };
                }
            } else if let Some(rgb) = explicit {
                if let Prim::Poly { ps, fill: true, .. } = it.prim {
                    it.prim = Prim::Tint { ps, color: rgb, alpha: if dim { 242 / 3 } else { 242 } };
                }
            }
            return Some(piece_bucket(it.prim, it.layer, slot, kh, 0, shared(it.info)));
        }
        Some(piece_bucket(it.prim, it.layer, kh, kh, it.ink, shared(it.info)))
    }
}
/// a board's items, form by form, in any thread (Pcb2.one)
fn board_form<'b>(f: &'b [u8], i: usize, sig: bool, nets: &board::Nets) -> Vec<Item> {
    let mut o = vec![];
    let x = sexpr::parse(f);
    board::form_named(&mut o, &x, i, if sig { board::hash(f, board::FNV) } else { 0 }, nets);
    o
}
fn board_plot_kind(fs: &[&[u8]], kind: u32, path: &str) -> (Plot, String) {
    let theme = if (kind & 7) == NETCOLOR { NetTheme::for_pcb(path) } else { NetTheme::default() };
    let (sh, nets) = (Shown::with_theme(kind, theme), board::nets(fs));
    let per: Vec<(Vec<Option<Piece>>, Bx)> = par_map(fs.len(), &|i| {
        let mut e = Bx::empty();
        let v: Vec<Option<Piece>> = board_form(fs[i], i, false, &nets).into_iter().map(|it| sh.take(it, &mut e)).collect();
        (v, e)
    });
    let (mut edge, total) = (Bx::empty(), per.iter().map(|p| p.0.len()).sum::<usize>());
    let mut slots: Vec<(Vec<Option<Piece>>, Bx)> = per;
    let mut ps = Vec::with_capacity(total);
    for i in form_order(fs.len()) { let (v, e) = &mut slots[i as usize]; edge.with(e); ps.append(v) }
    plot_of(ps, kind, edge)
}
#[cfg(test)]
fn board_plot(fs: &[&[u8]]) -> (Plot, String) { board_plot_kind(fs, 0, "") }
/// Pcb2.items.text
pub fn board_items(fs: &[&[u8]]) -> Vec<Item> {
    let nets = board::nets(fs);
    let mut per = par_map(fs.len(), &|i| board_form(fs[i], i, true, &nets));
    let mut o = vec![];
    for i in form_order(fs.len()) { o.append(&mut per[i as usize]) }
    o
}
/// Sch.items over a file's forms
pub fn sch_items(fs: &[&[u8]]) -> Vec<Item> {
    sch_items_with(fs, schematic::hops::Settings::default())
}
pub(super) fn sch_items_with(fs: &[&[u8]], settings: schematic::hops::Settings) -> Vec<Item> {
    schematic::items_with_settings(fs, &|n, f| par_map(n, f), &form_order(fs.len()), settings)
}
/// Plot.of over items
pub fn items_plot(its: Vec<Item>, kind: u32) -> (Plot, String) { items_plot_at(its, kind, "") }
pub fn items_plot_at(its: Vec<Item>, kind: u32, path: &str) -> (Plot, String) {
    let theme = if (kind & 7) == NETCOLOR { NetTheme::for_pcb(path) } else { NetTheme::default() };
    let (sh, mut edge) = (Shown::with_theme(kind, theme), Bx::empty());
    let ps: Vec<Option<Piece>> = its.into_iter().map(|it| sh.take(it, &mut edge)).collect();
    SEEN.with(|m| m.borrow_mut().clear());
    plot_of(ps, kind, edge)
}
/// Pv.thick: the first (thickness ..) near a board's start, in micrometres (1.6 mm when there is none)
pub fn thick(b: &[u8]) -> u32 {
    let t = sexpr::decode(&b[..b.len().min(8192)]);
    let Some(seg) = t.split('(').find(|s| s.starts_with("thickness ")) else { return 1600 };
    let f = format!("({})", seg.split(')').next().unwrap_or(""));
    um(sexpr::parse(f.as_bytes()).f(0))
}

/// What reading a file came to: `Pv.child`'s exits.
pub enum Read { Plot(Box<Plot>, String), Half, Fail(String) }
pub const UNREAD: &str = "@bp.file-unread";
/// Pv.child.empty: an empty or unreadable live file: being saved if it is there, else gone.
pub fn empty(path: &str) -> Read {
    if std::fs::metadata(path).is_ok() { Read::Half } else { Read::Fail(format!("@bp.file-missing:{}", path.rsplit('/').next().unwrap_or(path))) }
}
/// a file's bytes as its plot; `fixed` (a version in a commit): what does not parse is unread rather than half written
pub fn of_bytes(kind: u32, b: &[u8], fixed: bool) -> Read { of_bytes_at(kind, b, fixed, "") }
/// of_bytes for the file at `path` ("" unknown): an Altium sheet's special strings get its project's parameters and its name
pub fn of_bytes_at(kind: u32, b: &[u8], fixed: bool, path: &str) -> Read {
    of_bytes_with(kind, b, fixed, path, super::plotread::drawing(path, None))
}
pub(super) fn of_bytes_with(kind: u32, b: &[u8], fixed: bool, path: &str, settings: schematic::hops::Settings) -> Read {
    // an Altium document (an OLE compound file): its own reader, the same items (altium/)
    if super::altium_hook::is_cfb(b) {
        let Some((its, thick)) = super::altium_hook::items(kind, b, path) else { return if fixed { Read::Fail(UNREAD.into()) } else { Read::Half } };
        let (mut p, t) = items_plot_at(its, kind, path);
        p.thick = thick;
        return Read::Plot(Box::new(p), t)
    }
    let Some(fs) = sexpr::forms(b) else { return if fixed { Read::Fail(UNREAD.into()) } else { Read::Half } };
    let is_board = (kind & 7) == 0 || (kind & 7) == NETCOLOR;
    let (mut p, t) = if is_board { board_plot_kind(&fs, kind, path) } else { items_plot(sch_items_with(&fs, settings), kind) };
    p.thick = if is_board { thick(b) } else { 0 };
    Read::Plot(Box::new(p), t)
}
/// Pv.write: a file written whole, then put in place (a reader never sees half of it)
pub fn write_infos(path: &str, text: &str) {
    if path.is_empty() { return }
    if let Some((d, _)) = path.rsplit_once('/') { let _ = std::fs::create_dir_all(d); }
    let new = format!("{path}.new");
    if std::fs::write(&new, text).is_ok() { let _ = crate::plat::fs::rename(&new, path); }
}
/// Line.plot: the lines child prints (a byte goes as the char of that number), for comparing with it
pub fn lines(p: &Plot) -> Vec<u8> {
    let mut o = format!("b{} {} {} {} {} {} {} {} {}\n", p.b.x0, p.b.y0, p.b.x1, p.b.y1, p.thick, p.edge.x0, p.edge.y0, p.edge.x1, p.edge.y1).into_bytes();
    for c in &p.cs {
        o.extend(format!("c{} {} {} {} {} {} {} {} ", c.sig, c.layer, c.color, c.alpha, c.mode, c.width, c.d.len(), c.info.chars().count()).into_bytes());
        for b in &c.d { if *b < 128 { o.push(*b) } else { o.push(0xc0 | (b >> 6)); o.push(0x80 | (b & 63)) } }
        o.extend(c.info.as_bytes()); o.push(b'\n');
    }
    if let Some(s) = &p.solid { // Line.solid
        o.extend(format!("m{} {} {} {} {} {} {} {} ", s.n, s.b[0], s.b[1], s.b[2], s.b[3], s.b[4], s.b[5], s.d.len()).into_bytes());
        for b in &s.d { if *b < 128 { o.push(*b) } else { o.push(0xc0 | (b >> 6)); o.push(0x80 | (b & 63)) } }
        o.push(b'\n');
    }
    o
}
/// Infos.find (`--plot-info`): piece idx's info of the chunk with this sig, from an info file's text; the last line of a sig wins, as the scan does
pub fn info_find(t: &str, sig: u32, idx: usize) -> String {
    let (mut rest, mut hit): (&str, Option<&str>) = (t, None);
    while !rest.is_empty() {
        let Some((s, r)) = rest.split_once(' ') else { break };
        let Some((n, r)) = r.split_once(' ') else { break };
        let n: usize = n.parse().unwrap_or(0);
        let end = r.char_indices().nth(n).map(|(i, _)| i).unwrap_or(r.len());
        if n > 0 && s.parse::<u32>().ok() == Some(sig) { hit = Some(&r[..end]) }
        rest = r[end..].strip_prefix('\n').unwrap_or(&r[end..]);
    }
    hit.unwrap_or("").split('\0').nth(idx).unwrap_or("").to_string()
}

/// Every piece an info file holds with the field `name=value` (a `;`-separated entry of its text), as (chunk sig, piece index): what a cross-probe lights.
/// Every piece's info in an info file, as (chunk sig, piece index, info).
fn info_all(t: &str) -> Vec<(u32, usize, &str)> {
    let (mut by_sig, mut rest): (std::collections::HashMap<u32, &str>, &str) = (Default::default(), t);
    while !rest.is_empty() {
        let Some((s, r)) = rest.split_once(' ') else { break };
        let Some((n, r)) = r.split_once(' ') else { break };
        let n: usize = n.parse().unwrap_or(0);
        let end = r.char_indices().nth(n).map(|(i, _)| i).unwrap_or(r.len());
        if n > 0 { if let Ok(sg) = s.parse::<u32>() { by_sig.insert(sg, &r[..end]); } }
        rest = r[end..].strip_prefix('\n').unwrap_or(&r[end..]);
    }
    by_sig.into_iter().flat_map(|(sig, text)| text.split('\0').enumerate().map(move |(i, p)| (sig, i, p))).collect()
}
pub(super) fn field<'a>(info: &'a str, k: &str) -> Option<&'a str> { info.split(';').skip(1).find_map(|f| f.strip_prefix(k).and_then(|r| r.strip_prefix('='))) }
/// A reference without a schematic unit's letters ("U1A" is unit A of U1, as the board names it); "R12" and "TP" stay.
pub fn ref_base(r: &str) -> &str { let t = r.trim_end_matches(|c: char| c.is_ascii_uppercase()); if t.len() < r.len() && t.ends_with(|c: char| c.is_ascii_digit()) { t } else { r } }
/// A pin or pad's (part, number): a schematic pin ("pin 3;...;symbol=U1A") by its part's board reference, a board pad ("pad 3;...;ref=U1").
pub(super) fn pin_of(info: &str) -> Option<(String, String)> {
    let head = info.split(';').next().unwrap_or("");
    if let Some(n) = head.strip_prefix("pin ") { return field(info, "symbol").map(|r| (ref_base(r).to_string(), n.to_string())) }
    head.strip_prefix("pad ").and_then(|n| field(info, "ref").map(|r| (r.to_string(), n.to_string())))
}
/// Cross-probing a connection between a schematic and its board, through the pins it touches: the board nets of the pins in schematic group `g`
/// (`sch` the schematic's info file, `pcb` the board's), or, the other way, the schematic groups holding the pins of board net `net`.
pub fn nets_of_group(sch: &str, pcb: &str, g: &str) -> Vec<String> {
    let pins: std::collections::HashSet<(String, String)> = info_all(sch).into_iter().filter(|p| field(p.2, "g") == Some(g)).filter_map(|p| pin_of(p.2)).collect();
    let mut out: Vec<String> = info_all(pcb).into_iter().filter(|p| pin_of(p.2).map_or(false, |k| pins.contains(&k))).filter_map(|p| field(p.2, "net").map(str::to_string)).filter(|n| !n.is_empty()).collect();
    out.sort(); out.dedup(); out
}
pub fn groups_of_net(pcb: &str, sch: &str, net: &str) -> Vec<String> {
    let pins: std::collections::HashSet<(String, String)> = info_all(pcb).into_iter().filter(|p| field(p.2, "net") == Some(net)).filter_map(|p| pin_of(p.2)).collect();
    let mut out: Vec<String> = info_all(sch).into_iter().filter(|p| pin_of(p.2).map_or(false, |k| pins.contains(&k))).filter_map(|p| field(p.2, "g").map(str::to_string)).filter(|g| !g.is_empty()).collect();
    out.sort(); out.dedup(); out
}
/// `info_scan` for any of `values`; a part (`name` "ref") is also its units or its whole: U1 lights U1A, U1B and U1C on a schematic, U1C lights U1 on a
/// board (and only U1C on the schematic).
pub fn info_scan_any(t: &str, name: &str, values: &[String]) -> Vec<(u32, usize)> {
    let want: std::collections::HashSet<&str> = values.iter().map(String::as_str).collect();
    let hit = |v: &str| want.contains(v) || (name == "ref" && (want.contains(ref_base(v)) || values.iter().any(|w| ref_base(w) == v)));
    info_all(t).into_iter().filter(|p| field(p.2, name).map_or(false, hit)).map(|p| (p.0, p.1)).collect()
}

/// The last line of a sig wins, as `info_find` does.
pub fn info_scan(t: &str, name: &str, value: &str) -> Vec<(u32, usize)> {
    let want = format!("{name}={value}");
    let mut by_sig: std::collections::HashMap<u32, &str> = std::collections::HashMap::new();
    let mut rest = t;
    while !rest.is_empty() {
        let Some((s, r)) = rest.split_once(' ') else { break };
        let Some((n, r)) = r.split_once(' ') else { break };
        let n: usize = n.parse().unwrap_or(0);
        let end = r.char_indices().nth(n).map(|(i, _)| i).unwrap_or(r.len());
        if n > 0 { if let Ok(sg) = s.parse::<u32>() { by_sig.insert(sg, &r[..end]); } }
        rest = r[end..].strip_prefix('\n').unwrap_or(&r[end..]);
    }
    let mut out = vec![];
    for (sig, text) in by_sig { for (i, piece) in text.split('\0').enumerate() { if piece.split(';').any(|f| f == want) { out.push((sig, i)) } } }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn numbers() {
        assert_eq!(um(1.6), 1600); assert_eq!(um(-1.6), 0u32.wrapping_sub(1600)); assert_eq!(um(0.0), 0); assert_eq!(um(0.0004), 0); assert_eq!(zig(0), 0); assert_eq!(zig(1), 2); assert_eq!(zig(u32::MAX), 1);
        let mut e = Enc { d: vec![], px: 0, py: 0, h: board::FNV, tab: HashMap::new(), info: String::new() };
        e.num(0); e.num(127); e.num(128); e.num(u32::MAX); assert_eq!(e.d, [0, 127, 128, 1, 255, 255, 255, 255, 15]);
    }
    #[test] fn deal_is_board_deal() {
        // [1,2,3,4,5]: a=[], b=[1]; a=[1], b=[2]; a=[2], b=[3,1]; a=[3,1], b=[4,2]; a=[4,2], b=[5,3,1]
        assert_eq!(deal(vec![1, 2, 3, 4, 5]), (vec![4, 2], vec![5, 3, 1]));
        let mut o = form_order(1000); o.sort(); assert_eq!(o, (0..1000).collect::<Vec<u32>>());
    }
    #[test] fn thickness() { assert_eq!(thick(b"(kicad_pcb (general (thickness 1.2) (x 1)))"), 1200); assert_eq!(thick(b"(kicad_pcb)"), 1600); }
    #[test] fn a_connection_crosses_between_schematic_and_board_through_its_pins() {
        let line = |sig: u32, t: &str| format!("{sig} {} {t}\n", t.chars().count());
        let sch = &line(5, "wire;g=7\0pin 3;name=K;symbol=U1A;g=7\0pin 1;symbol=R1;g=7\0pin 2;symbol=R1;g=9");
        let pcb = &line(8, "pad 3;net=Net-(U1A-K);ref=U1\0pad 1;net=Net-(U1A-K);ref=R1\0pad 2;net=GND;ref=R1\0track;net=GND");
        assert_eq!(nets_of_group(sch, pcb, "7"), ["Net-(U1A-K)"]); assert_eq!(nets_of_group(sch, pcb, "9"), ["GND"]);
        assert_eq!(groups_of_net(pcb, sch, "GND"), ["9"]); assert_eq!(groups_of_net(pcb, sch, "Net-(U1A-K)"), ["7"]);
        let mut lit = info_scan_any(sch, "g", &["7".into()]); lit.sort(); assert_eq!(lit, [(5, 0), (5, 1), (5, 2)], "the wire and both pins of the group");
        let parts = &line(1, "symbol;ref=U1A\0symbol;ref=U1B\0symbol;ref=U12\0symbol;ref=TP");
        let mut u = info_scan_any(parts, "ref", &["U1".into()]); u.sort(); assert_eq!(u, [(1, 0), (1, 1)], "every unit of U1, not U12");
        assert_eq!(info_scan_any(&line(2, "pad 1;ref=U1"), "ref", &["U1C".into()]), [(2, 0)]);
        assert_eq!(info_scan_any(parts, "ref", &["U1B".into()]), [(1, 1)], "a unit tapped on the schematic is that unit there");
        assert_eq!((ref_base("U1A"), ref_base("R12"), ref_base("TP"), ref_base("SW1AB")), ("U1", "R12", "TP", "SW1"));
    }
    #[test] fn info_lookup() {
        let t = "7 6 a\0日\0x\0\n9 0 \n11 2 b\0\n7 2 c\0\n";
        assert_eq!(info_find(t, 7, 0), "c"); assert_eq!(info_find(t, 11, 0), "b"); assert_eq!(info_find(t, 11, 5), ""); assert_eq!(info_find(t, 9, 0), ""); assert_eq!(info_find(t, 1, 0), "");
    }
    // law plot_hidden_not_sent: an item on a layer the viewers hide is never sent
    #[test] fn plot_hidden_not_sent() {
        let (b, _) = board_plot(&[&b"(gr_line (start 0 0) (end 1 1) (layer \"F.CrtYd\") (width 0.1) (uuid \"a\"))"[..], &b"(gr_line (start 0 0) (end 1 1) (layer \"F.Cu\") (width 0.1) (uuid \"b\"))"[..]]);
        assert_eq!(b.cs.len(), 1); assert_eq!(b.cs[0].layer, 12);
        for kind in [0u32, 1, 8, 9] { for layer in 0..32u32 {
            let it = Item { ink: 0, key: "k".into(), sig: 0, layer, prim: Prim::Seg { a: Pt { x: 0.0, y: 0.0 }, b: Pt { x: 1.0, y: 1.0 }, w: 0.1 }, info: "i".into() };
            let mut e = Bx::empty();
            assert_eq!(Shown::new(kind).take(it, &mut e).is_none(), look(kind, layer).1 == 0, "{kind} {layer}");
        } }
    }
    // law plot_courtyard_hidden
    #[test] fn plot_courtyard_hidden() { assert_eq!(look(0, 17).1, 0) }
    #[test]
    fn schematic_authored_colors_survive_chunking() {
        // a and q (also b and r) deliberately hash into the same low four bits.
        let input = br#"(kicad_sch (version 20250114)
            (text "A" (uuid a) (at 10 10 0) (effects (font (size 1 1) (color 0 0 255 1))))
            (text "B" (uuid q) (at 20 10 0) (effects (font (size 1 1) (color 0 255 0 0.5))))
            (text "C" (at 30 10 0) (effects (font (size 1 1) (color 0 0 0 0))))
            (rectangle (uuid b) (start 1 1) (end 5 6) (stroke (width 0.2) (color 255 128 0 1)) (fill (type none)))
            (rectangle (uuid r) (start 7 1) (end 9 6) (stroke (width 0.2) (color 0 0 0 0)) (fill (type none)))
            (wire (pts (xy 2 2) (xy 4 4)) (stroke (width 0.2) (color 0 0 0 1)))
        )"#;
        let Read::Plot(plot, _) = of_bytes(1, input, true) else { panic!("expected schematic") };
        let parsed = super::super::plot::parse_child(std::str::from_utf8(&lines(&plot)).unwrap());
        let strokes = |layer, width| parsed.cs.iter()
            .filter(|c| c.layer == layer && c.mode == 1 && c.width == width)
            .map(|c| (c.authored(), c.rgb(), c.alpha)).collect::<HashSet<_>>();
        let automatic = |layer| { let (rgb, a) = schematic::look(layer); (false, rgb, a) };
        assert_eq!(strokes(5, 125), HashSet::from([(true, 0x0000ff, 255), (true, 0x00ff00, 128), automatic(5)]));
        assert_eq!(strokes(4, 200), HashSet::from([(true, 0xff8000, 255), automatic(4)]));
        assert_eq!(strokes(14, 200), HashSet::from([(true, 0, 255)]), "opaque black is explicit");
    }

    // law plot_tint_own_colour: a coloured box goes in its own colour
    #[test] fn plot_tint_own_colour() { assert_eq!(chunk_look(1, rank_of(1, 0, board::tint_code(12386304, 16), 0)), (12386304, 16)) }
    // law tint_code_again: a tint once packed packs again the same
    #[test] fn tint_code_again() {
        assert_eq!(board::tint_code(board::tint_color(1523716), board::tint_alpha(1523716)), 1523716);
        for c in [0u32, 0x123456, 0xffffff, 0x800080] { for a in [0u32, 1, 100, 255, 300] {
            let k = board::tint_code(c, a); assert!(k != 0); assert_eq!(board::tint_code(board::tint_color(k), board::tint_alpha(k)), k);
        } }
    }
    // law plot_numbers_exact: numbers survive the wire exactly, small and large
    #[test] fn plot_numbers_exact() {
        let ns = [0u32, 1, 31, 32, 1024, 123456789, 4294967295];
        let mut e = Enc { d: vec![], px: 0, py: 0, h: board::FNV, tab: HashMap::new(), info: String::new() };
        for n in ns { e.num(n) }
        let (mut out, mut acc, mut sh) = (vec![], 0u32, 0u32);
        for b in &e.d { acc |= ((*b & 127) as u32) << sh; if *b >= 128 { sh += 7 } else { out.push(acc); acc = 0; sh = 0 } }
        assert_eq!(out, ns);
    }
    // law look_plain_board, look_plain_sch
    #[test] fn look_plain_board() { for l in 0..40 { assert_eq!(look(0, l), look_plain(0, l)) } }
    #[test] fn look_plain_sch() { for l in 0..40 { assert_eq!(look(1, l), look_plain(1, l)) } }
    // law look_marks_distinct
    #[test] fn look_marks_distinct() { let (a, b, c) = (look(8, 26).0, look(8, 27).0, look(8, 28).0); assert!(a != b && b != c && a != c) }
    #[test] fn net_color_classifier_and_plot_distinct_by_net_on_same_layer() {
        // Real DDR3/PDN net names map to distinct Cadence Allegro palette slots
        assert_eq!(net_slot("GND", None), 1);
        assert_eq!(net_slot("+5V", None), 2);
        assert_eq!(net_slot("MAIN_POWER", None), 2);
        assert_eq!(net_slot("+3V3", None), 3);
        assert_eq!(net_slot("+1V35", None), 4);
        assert_eq!(net_slot("+1V25", None), 5);
        assert_eq!(net_slot("/+0V675", None), 6);
        assert_eq!(net_slot("/SW_1V35", None), 7);
        assert_eq!(net_slot("/DDR_CK_P", None), 8);
        assert_eq!(net_slot("/DDR_DQS0_P", None), 8);
        assert_eq!(net_slot("USB_DP", None), 9);
        assert_eq!(net_slot("/DDR_DQ0", None), 10);
        assert_eq!(net_slot("/DDR_A0", None), 11);
        assert_eq!(net_slot("/DDR_CAS_N", None), 11);
        assert_eq!(net_slot("I2C_SDA", None), 12);
        assert_eq!(net_slot("ADC_VSNS", None), 14);
        assert_eq!(net_slot("/DDR_RESET_N", None), 15);
        assert_eq!(net_slot("Net-(U1-Pad1)", None), 0);

        // .kicad_pro netclass patterns & explicit net_colors work cleanly
        let theme = NetTheme::from_pro_str(r##"{"net_settings":{"net_colors":{"CUSTOM_RAIL":"#12ab34"},"netclass_patterns":[{"pattern":"/MEM_*","netclass":"DDR"},{"pattern":"MYPWR_*","netclass":"Power"}]}}"##);
        assert_eq!(theme.classify("CUSTOM_RAIL").1, Some(0x12ab34));
        assert_eq!(theme.classify("/MEM_SIG").0, 11);
        assert_eq!(theme.classify("MYPWR_A").0, 7);

        // Tracks on the SAME layer (F.Cu) with different nets produce chunks with different net colors; zone pours are translucent (~38%)
        let pcb = br#"(kicad_pcb (version 20240108)
            (net 0 "") (net 1 "GND") (net 2 "+5V") (net 3 "+3V3") (net 4 "/DDR_DQ0") (net 5 "/DDR_CK_P")
            (segment (start 0 0) (end 5 0) (width 0.25) (layer "F.Cu") (net 2) (uuid "t1"))
            (segment (start 0 1) (end 5 1) (width 0.25) (layer "F.Cu") (net 3) (uuid "t2"))
            (segment (start 0 2) (end 5 2) (width 0.25) (layer "F.Cu") (net 4) (uuid "t3"))
            (segment (start 0 3) (end 5 3) (width 0.25) (layer "F.Cu") (net 5) (uuid "t4"))
            (zone (net 1) (net_name "GND") (layer "F.Cu") (filled_polygon (layer "F.Cu") (pts (xy 0 0) (xy 10 0) (xy 10 10) (xy 0 10))))
            (gr_rect (start 0 0) (end 10 10) (layer "Edge.Cuts") (width 0.1) (uuid "e1"))
        )"#;
        let Read::Plot(p, _) = of_bytes(NETCOLOR, pcb, true) else { panic!("expected plot") };
        let fcu_tracks: std::collections::HashSet<u32> = p.cs.iter().filter(|c| c.layer == 12 && c.mode == 1).map(|c| c.color).collect();
        assert_eq!(fcu_tracks, std::collections::HashSet::from([NET_PALETTE[2].0, NET_PALETTE[3].0, NET_PALETTE[10].0, NET_PALETTE[8].0]), "same-layer tracks get distinct per-net colors");
        let zone = p.cs.iter().find(|c| c.layer == 12 && c.mode == 0 && c.width != 0).expect("GND zone tint chunk");
        assert!(zone.alpha <= 105 && zone.alpha >= 85, "zone pour should be ~38% translucent, got alpha {}", zone.alpha);
        let edge = p.cs.iter().find(|c| c.layer == 22).expect("Edge.Cuts chunk");
        assert_eq!((edge.color, edge.alpha), (0xffffff, 255));

        // Diff / Highlight-edits in NETCOLOR mode dims unchanged net-colored copper under bright diff marks (layers 26..=28)
        let fs = sexpr::forms(pcb).unwrap();
        let its = board_items(&fs);
        let (dp, _) = items_plot(its, NETCOLOR | DIFF);
        let diff_tracks: Vec<&Chunk> = dp.cs.iter().filter(|c| c.layer == 12 && c.mode == 1).collect();
        assert_eq!(diff_tracks.len(), 4);
        assert!(diff_tracks.iter().all(|c| c.alpha == 242 / 3), "unchanged net tracks should dim to 1/3 alpha in diff");
        assert_eq!(diff_tracks.iter().map(|c| c.color).collect::<std::collections::HashSet<_>>(), fcu_tracks, "net colors stay distinct in diff mode");
        let diff_zone = dp.cs.iter().find(|c| c.layer == 12 && c.mode == 0 && c.width != 0).expect("dimmed GND zone");
        assert!(diff_zone.alpha <= 36, "zone pour should also dim in diff, got {}", diff_zone.alpha);
    }
    #[test] fn info_scan_finds_a_field_across_pieces() {
        let (a, b) = ("pad 1;net=GND;ref=R1\0pad 2;net=VCC;ref=R1", "track;net=GND"); let t = &format!("7 {} {a}\n9 {} {b}", a.chars().count(), b.chars().count());
        let mut a = info_scan(t, "net", "GND"); a.sort(); assert_eq!(a, vec![(7, 0), (9, 0)]);
        assert_eq!(info_scan(t, "ref", "R1").len(), 2); assert!(info_scan(t, "net", "G").is_empty(), "whole values only");
    }
}
