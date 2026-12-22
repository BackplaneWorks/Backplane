use serde_json::json;
use std::{env, fs, time::Instant};

fn main() -> Result<(), String> {
    let args: Vec<_> = env::args().collect();
    let score_only = args.len() == 4 && args[3] == "--score";
    if args.len() != 3 && !score_only {
        return Err("usage: bp-placement BOARD.kicad_pcb SPEC.json [--score] > result.json".into());
    }
    let start = Instant::now();
    let load = |i: usize| fs::read(&args[i]).map_err(|e| e.to_string());
    let b = bp_placement::read(
        &load(1)?,
        serde_json::from_slice(&load(2)?).map_err(|e| e.to_string())?,
    )?;
    let input_s = start.elapsed().as_secs_f64();
    let start = Instant::now();
    let before = b.score(&b.original());
    let original_s = start.elapsed().as_secs_f64();
    let start = Instant::now();
    if score_only {
        println!(
            "{}",
            json!({"before":before,"seconds":{"input":input_s,"original":original_s}})
        );
        return Ok(());
    }
    let poses = b.solve()?;
    let after = b.score(&poses);
    let solver_s = start.elapsed().as_secs_f64();
    println!(
        "{}",
        json!({"geometry":b.geometry(),"before":before,"after":after,
        "seconds":{"input":input_s,"original":original_s,"solver":solver_s}})
    );
    Ok(())
}
