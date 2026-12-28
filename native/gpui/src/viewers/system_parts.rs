//! What the editor's multi-board views read of a `.kicad_mbsch` or `.kicad_mbasm`. They write the whole file anew from that, so anything else in it
//! (a newer version's parts) would be gone after a save, with no word. A file that has more is not opened for editing (system_page.rs).

enum Node { Word(String), List(Vec<Node>) }
impl Node {
    fn name(&self) -> &str { match self { Node::List(v) => match v.first() { Some(Node::Word(w)) => w, _ => "" }, _ => "" } }
}

/// The file's tree. `None` when it is not one finished list: the views say what is wrong with it.
fn tree(text: &str) -> Option<Node> {
    let (mut open, mut done): (Vec<Vec<Node>>, Option<Node>) = (vec![], None);
    let mut c = text.chars().peekable();
    while let Some(x) = c.next() {
        let node = match x {
            _ if x.is_whitespace() => continue,
            '(' => { open.push(vec![]); continue }
            ')' => Node::List(open.pop()?),
            '"' => {
                let mut w = String::new();
                loop { match c.next()? { '"' => break, '\\' => w.push(c.next()?), y => w.push(y) } }
                Node::Word(w)
            }
            _ => {
                let mut w = String::from(x);
                while let Some(y) = c.next_if(|y| !y.is_whitespace() && !matches!(y, '(' | ')' | '"')) { w.push(y) }
                Node::Word(w)
            }
        };
        match open.last_mut() { Some(l) => l.push(node), None if done.is_none() => done = Some(node), None => return None }
    }
    done.filter(|_| open.is_empty())
}

/// The lists the views read, by the list they stand in.
fn known(list: &str) -> &'static [&'static str] {
    match list {
        "kicad_mbsch" => &["version", "generator", "title", "assembly", "module", "connection"],
        "module" => &["title", "project", "schematic", "pcb", "source_hash", "at", "size", "board_size", "entry"],
        "entry" => &["value", "footprint", "side", "pcb_at", "pin"],
        "connection" => &["label", "type", "from", "to", "cable_length", "wire_gauge", "pin_map"],
        "pin_map" => &["from_net", "to_net", "system_net", "swapped"],
        "kicad_mbasm" => &["version", "generator", "name", "schematic", "board_instance", "connector_mate"],
        "board_instance" => &["module", "pcb", "fixed", "translation", "rotation"],
        "connector_mate" => &["from", "to", "standoff", "offset", "flip", "rotate"],
        _ => &[],
    }
}
/// How many words, and then numbers, they read of a list.
fn values(list: &str) -> (usize, usize) {
    match list {
        "kicad_mbsch" | "kicad_mbasm" => (0, 0),
        "version" | "cable_length" | "standoff" | "rotate" => (0, 1),
        "at" | "size" | "offset" => (0, 2),
        "board_size" | "translation" | "rotation" => (0, 3),
        "pcb_at" => (0, 4),
        "from" | "to" | "pin_map" => (2, 0),
        "pin" => (4, 2),
        _ => (1, 0),
    }
}
/// The lists that a list has many of. Of any other they read the first alone.
const MANY: [&str; 7] = ["module", "connection", "entry", "pin", "pin_map", "board_instance", "connector_mate"];
const PINS: [&str; 15] = ["power_in", "pwr_in", "power_out", "pwr_out", "ground", "gnd", "input", "signal_in", "output", "signal_out", "bidirectional", "bidi", "unconnected", "nc", "passive"];

fn more(x: &Node) -> bool {
    let Node::List(all) = x else { return false };
    let (name, known, (words, numbers)) = (x.name(), known(x.name()), values(x.name()));
    let own: Vec<&str> = all.iter().skip(1).filter_map(|c| match c { Node::Word(w) => Some(&w[..]), _ => None }).collect();
    if own.len() > words + numbers || own.iter().skip(words).any(|n| n.parse::<f64>().is_err()) { return true }
    let is = |v: &str, all: &[&str]| all.iter().any(|a| a.eq_ignore_ascii_case(v));
    let odd = match (name, &own[..]) {
        ("fixed" | "flip" | "swapped", [v]) => !["yes", "no", "true", "false", "1", "0"].contains(v), // i18n-ok: KiCad's file format
        ("type", [v]) => !is(v, &["direct", "wire", "cable", "harness"]), // i18n-ok: KiCad's file format
        ("pin", [_, _, _, v, ..]) => !is(v, &PINS),
        _ => false,
    };
    let lists: Vec<&Node> = all.iter().filter(|c| matches!(c, Node::List(_))).collect();
    odd || lists.iter().enumerate().any(|(i, c)| {
        let n = c.name();
        // an instance's `module` is a name, not the schematic's module: there is one, and it holds nothing
        let named = name == "board_instance" && n == "module";
        !known.contains(&n) || (named || !MANY.contains(&n)) && lists[..i].iter().any(|b| b.name() == n)
            || if named { matches!(c, Node::List(v) if v.len() > 2 || matches!(v.get(1), Some(Node::List(_)))) } else { more(c) }
    })
}
/// Whether the file has something the views would leave out of what they save: a list, a value or a kind they do not know, or a second one of what
/// there is one of. (Numbers keep four decimals and a kind gets its usual spelling, as when KiCad saves.)
pub fn newer(text: &str) -> bool { matches!(tree(text), Some(x) if matches!(x.name(), "kicad_mbsch" | "kicad_mbasm") && more(&x)) }

#[cfg(test)]
mod tests {
    use super::newer;
    const SCH: &str = r#"(kicad_mbsch (version 20261208) (generator "g") (title "A \"b\" (c)") (assembly "s.kicad_mbasm")
        (module "m" (title "M") (project "m.kicad_pro") (schematic "m.kicad_sch") (pcb "m.kicad_pcb") (source_hash "9") (at 1 -2.5) (size 3 4) (board_size 1 2 1.6)
            (entry "J1" (value "v") (footprint "a:b") (side "top") (pcb_at 1 2 90 6) (pin "1" "P" "+3V3" power_in 0 0) (pin "2" "P" "" passive 0 2.54)) (entry "J2"))
        (connection "c" (label "L") (type wire) (from "m" "J1") (to "n" "J1") (cable_length 12) (wire_gauge "AWG 24")
            (pin_map "1" "2" (from_net "A") (to_net "B") (system_net "C") (swapped no)) (pin_map "2" "1" (from_net "") (to_net "") (system_net "") (swapped yes))))"#;
    const ASM: &str = r#"(kicad_mbasm (version 1) (generator "g") (name "n") (schematic "s.kicad_mbsch")
        (board_instance "a" (module "m") (pcb "m.kicad_pcb") (fixed yes) (translation 0 0 0) (rotation 0 0 90)) (board_instance "b" (module "m") (pcb "m.kicad_pcb"))
        (connector_mate "x" (from "a" "J1") (to "b" "J1") (standoff 10.0) (offset 0 0) (flip no) (rotate 0)))"#;

    #[test] fn a_file_of_todays_kicad_has_nothing_more() {
        assert!(!newer(SCH) && !newer(ASM));
        for other in ["", "(kicad_pcb (version 1))", "(kicad_mbsch (harness 1)", "(kicad_mbsch) (more)", "word"] { assert!(!newer(other), "the view says what is wrong with {other}") }
    }
    #[test] fn a_part_that_would_be_left_out_is_seen_wherever_it_stands() {
        let put = |s: &str, at: &str, with: &str| { assert_eq!(s.matches(at).count(), 1, "{at}"); let t = s.replace(at, with); assert!(newer(&t), "{with}") };
        put(SCH, r#"(title "M")"#, r#"(title "M") (harness "h" (length 2))"#);
        put(SCH, r#"(assembly "s.kicad_mbasm")"#, r#"(assembly "s.kicad_mbasm") (assembly "t.kicad_mbasm")"#);
        put(SCH, "(at 1 -2.5)", "(at 1 -2.5 90)");
        put(SCH, "(at 1 -2.5)", "(at 1in -2.5)");
        put(SCH, r#"(pcb "m.kicad_pcb")"#, r#"(pcb "m.kicad_pcb") (pcb "o.kicad_pcb")"#);
        put(SCH, r#"(entry "J2")"#, r#"(entry "J2" locked)"#);
        put(SCH, "power_in 0 0", "optical 0 0");
        put(SCH, "power_in 0 0", "power_in 0 0 (length 3)");
        put(SCH, "(type wire)", "(type fibre)");
        put(SCH, r#"(from "m" "J1")"#, r#"(from "m" "J1" "A")"#);
        put(SCH, "(swapped no)", "(swapped twisted)");
        put(ASM, "(fixed yes)", "(fixed axis)");
        put(ASM, "(standoff 10.0)", "(standoff 10.0 (tolerance 0.1))");
        put(ASM, "(rotation 0 0 90)", "(rotation 0 0 90) (scale 1)");
        assert!(newer(r#"(kicad_mbasm (board_instance "a" (module "m" (title "t"))))"#) && newer(r#"(kicad_mbasm (board_instance "a" (module "m") (module "n")))"#));
    }
}
