//! Desktop retained data, without a display server, renderer, drivers or GPUI App.
use crate::{ThreadCache, delta, memory_meter::Run, screens::plot};
use serde_json::{Value, json};

fn entry(t: usize, i: usize) -> Value {
    let text = format!(
        "Review {t}/{i} — {}\n\n{}", // i18n-ok: synthetic benchmark data
        "Check traces and clearance. ".repeat(4), // i18n-ok: synthetic benchmark data
        (0..if i % 4 == 0 { 1 } else { 16 })
            .map(|j| format!("- R{j} net **P{t}** on layer `L{}` at ({i}, {j})\n", j % 4)) // i18n-ok: synthetic benchmark data
            .collect::<String>()
    );
    json!({"id":format!("m{t}-{i}"),"text":text,"kind":if i%4 == 0 {"user"} else {"assistant"},
        "at":2_000_000_000+i,"blocks":[{"type":"p","text":text}]})
}

fn reply(t: usize) -> Value {
    let projects: Vec<_> = (0..96).map(|p| {
        let threads: Vec<_> = (0..6).map(|i| {
            let id = i*96+p;
            json!({"id":format!("t{id}"),"title":format!("Board revision {id}"),"provider":"claude","status":"idle","at":2000000000,"pinned":false}) // i18n-ok: synthetic benchmark data
        }).collect();
        json!({"id":format!("p{p}"),"title":format!("Bench {p}"),"threads":threads}) // i18n-ok: synthetic benchmark data
    }).collect();
    let entries: Vec<_> = (992..1024).map(|i| entry(t, i)).collect();
    json!({"viewDelta":{"version":1,"base":"","token":(t+1).to_string()},
        "shown":{"projects":projects,"thread":{"id":format!("t{t}"),"entries":entries}},
        "session":{"sel":format!("t{t}")},"window":{"hasMore":true,"older":format!("page{t}")}})
}

#[test]
#[ignore = "run alone with scripts/memory-bench.sh"] // i18n-ok: test runner instructions
fn workspace() {
    eprintln!(
        "SIZES Value={} Bases={} Chunk={}", // i18n-ok: benchmark output
        size_of::<Value>(),
        size_of::<delta::Bases>(),
        size_of::<plot::Chunk>()
    );
    crate::json_budget::calibrate();
    let meter = Run::start();
    meter.sample("idle");
    let mut bases = delta::Bases::default();
    let mut threads = ThreadCache::default();
    let mut shown = Value::Null;
    for t in 0..5 {
        if t != 0 {
            threads.keep(format!("t{}", t - 1), shown["thread"].take());
        }
        let target = json!({"kind":"thread","id":format!("t{t}")});
        let (mut full, token, body) =
            delta::picture(reply(t), "", t as u64 + 1, |_| None, None).unwrap();
        bases.keep_for(&target, token, body);
        shown = full["shown"].take();
        shown["thread"]["historyOlder"] = full["window"]["older"].take();
        if t == 0 {
            meter.sample("one_view");
        }
        if t < 4 {
            let mut rows: Vec<_> = (0..992)
                .map(|i| {
                    let mut row = entry(t, i);
                    crate::screens::history::stamp(&mut row, format!("page{t}-{}", i / 32));
                    row
                })
                .collect();
            rows.append(shown["thread"]["entries"].as_array_mut().unwrap());
            shown["thread"]["entries"] = Value::Array(rows);
            if t == 0 {
                meter.sample("active_history");
            }
        }
    }
    meter.sample("switched");
    plot::exercise_chunk_cache();
    meter.sample("after_plot");
    std::hint::black_box((&threads, &bases, &shown));
    drop(threads);
    meter.sample("without_threads");
    drop(bases);
    meter.sample("without_bases");
    drop(shown);
    meter.sample("plot_only");
    plot::exercise_return();
    let mut bases = delta::Bases::default();
    let mut hits = 0;
    for i in 0..16 {
        let t = i % 2;
        let target = json!({"kind":"thread","id":format!("t{t}")});
        let hot = bases.revisiting(&target);
        let offered = bases.offer_for(&target).to_string();
        if i >= 2 && offered == (i-1).to_string() {
            let old = bases.for_update(&target, &offered, &Default::default()).unwrap();
            assert_eq!(old["shown"]["thread"]["id"], target["id"]);
            hits += 1;
        }
        let (_, _, body) = delta::picture_for(hot, reply(t), "", t as u64 + 1, |_| None, None).unwrap();
        bases.keep_for(&target, (i+1).to_string(), body);
    }
    eprintln!("ABA hits={hits} offered=14"); // i18n-ok: counters
    meter.sample("alternating");
    std::hint::black_box(&bases);
}
