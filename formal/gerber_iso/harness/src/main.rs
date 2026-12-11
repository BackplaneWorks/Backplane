//! gerber-iso: the certified Gerber-to-netlist check on a fab output folder, outside the hub.
//!   gerber-iso <set folder> [netlist file] [--audit] [--lean <out.lean> <Name>]
//! With no netlist the set's own X2 net attributes are the netlist (the board's, as exported).
#[allow(dead_code)] #[path = "../../../../native/host/src/kicad/gerber/excellon.rs"] mod excellon;
#[allow(dead_code)] #[path = "../../../../native/host/src/kicad/gerber/rs274x.rs"] mod rs274x;
#[allow(dead_code)] #[path = "../../../../native/host/src/kicad/gerber/iso_verify.rs"] mod iso_verify;
use iso_verify as iso;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(dir) = args.first() else { eprintln!("usage: gerber-iso <set folder> [netlist] [--audit]"); std::process::exit(2) };
    let audit = args.iter().any(|a| a == "--audit");
    let netlist = args.get(1).filter(|a| !a.starts_with("--"));
    let t0 = std::time::Instant::now();
    let board = iso::board_from_dir(std::path::Path::new(dir));
    let t_read = t0.elapsed();
    let sch = match netlist { Some(p) => iso::Netlist::parse(&std::fs::read_to_string(p).expect("netlist")), None => iso::Netlist::from_attrs(&board) };
    let t1 = std::time::Instant::now();
    let x = iso::extract(&board);
    let t_extract = t1.elapsed();
    let t2 = std::time::Instant::now();
    let r = iso::verify_with(&board, &x, &sch, if audit { Some(true) } else { None });
    let t_verify = t2.elapsed();
    println!("{}", iso::describe(&r));
    println!("layers: {}", board.layers.iter().map(|l| format!("L{} {} ({} objects)", l.index, l.name, l.objs.len())).collect::<Vec<_>>().join(", "));
    println!("holes: {} plated, {} not · off the nm lattice: {} coordinates", board.holes.iter().filter(|h| h.plated).count(), board.holes.iter().filter(|h| !h.plated).count(), board.off_grid);
    println!("time: read {:.1} ms, extract {:.1} ms, verify {:.1} ms", t_read.as_secs_f64() * 1e3, t_extract.as_secs_f64() * 1e3, t_verify.as_secs_f64() * 1e3);
    // --list: every open's net and every short's two nets, one a line (for comparing with another checker's list)
    if args.iter().any(|a| a == "--list") {
        for o in &r.opens { println!("OPENNET\t{}\t{}", o.net, o.islands) }
        for s in &r.shorts { println!("SHORTNETS\t{}\t{}", s.net_a, s.net_b) }
    }
    // --probe X Y (nm): every conductor that covers the point, with the line of its file
    if let Some(k) = args.iter().position(|a| a == "--probe") {
        let p = iso::Pt { x: args[k + 1].parse().unwrap(), y: args[k + 2].parse().unwrap() };
        for (i, a) in x.atoms.iter().enumerate().filter(|(_, a)| a.node.prim.covers(p)) {
            let src = a.src.map(|(li, oi)| { let o = &board.layers[li].objs[oi]; format!("{}:{} net={} pad={}.{}", board.layers[li].name, o.line, o.net, o.part, o.pin) }).unwrap_or_else(|| "barrel".into());
            println!("probe: node {i} L{}-{} {:?} {src} must-label {}", a.node.lo, a.node.hi, match &a.node.prim { iso::Prim::Cap { a, b, d } => format!("cap ({},{})-({},{}) d={d}", a.x, a.y, b.x, b.y), iso::Prim::Poly(hs) => format!("poly of {} half-planes box {:?}", hs.len(), a.bb), iso::Prim::Clip { a: p, b: q, d, hs } => format!("cap ({},{})-({},{}) d={d} inside {} half-planes", p.x, p.y, q.x, q.y, hs.len()) }, x.must.lab[i]);
        }
    }
    if let Some(k) = args.iter().position(|a| a == "--lean") {
        let (out, name) = (&args[k + 1], &args[k + 2]);
        match iso::lean_export(&board, &x, &sch, name) { Ok(s) => { std::fs::write(out, s).expect("write"); println!("lean: wrote {out}") } Err(e) => println!("lean: not written: {e}") }
    }
    std::process::exit(match r.verdict { iso::Verdict::Certified => 0, iso::Verdict::Failed => 1, iso::Verdict::Inconclusive => 3 });
}
