//! Live-scale benchmark harness for Pebble Index integration (76 projects, 7,500 threads,
//! 140,000 settings, 450 tasks, 40 open asks, 25 bots, 15 rooms, 20,000 messages).
//! Run with:
//!   scripts/cargo-q test --offline --profile fast --bin backplane-hub pebble_bench::live_scale_benchmark -- --ignored --nocapture
use crate::present::sections;
use crate::session::composer::mention;
use crate::session::index::Index;
use crate::session::search;
use crate::state::State;
use crate::store::Store;
use serde_json::json;
use std::time::Instant;

fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0)
}

fn pct(samples: &mut [f64], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let idx = ((samples.len() as f64 - 1.0) * p).round() as usize;
    samples[idx.min(samples.len() - 1)]
}

fn bench<F: FnMut()>(name: &str, iters: usize, mut f: F) {
    // warmup
    for _ in 0..3 {
        f();
    }
    let mut ms = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t0 = Instant::now();
        f();
        ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let p50 = pct(&mut ms, 0.50);
    let p95 = pct(&mut ms, 0.95);
    let p99 = pct(&mut ms, 0.99);
    let mean = ms.iter().sum::<f64>() / ms.len() as f64;
    println!(
        "{name:<42} | p50: {p50:>7.3} ms | p95: {p95:>7.3} ms | p99: {p99:>7.3} ms | mean: {mean:>7.3} ms (n={iters})"
    );
}

fn build_live_scale_state() -> (State, u64) {
    let mut st = State::new();
    st.lean = false;
    let base_ts: u64 = 1_796_000_000;

    let domains = [
        "pcb-router",
        "kicad-viewer",
        "usb-pd-board",
        "motor-driver",
        "lidar-sensor",
        "power-supply",
        "enclosure-cad",
        "firmware-stm32",
        "ble-beacon",
        "thermal-sim",
        "audio-dsp",
        "can-bus-node",
        "battery-bms",
        "oled-display",
        "fpga-bridge",
        "antenna-rf",
        "stepper-ctrl",
        "solar-mppt",
        "gps-tracker",
    ];
    let actions = [
        "Fix", "Optimize", "Review", "Design", "Debug", "Refactor", "Verify", "Benchmark",
        "Layout", "Route", "Simulate", "Test", "Measure", "Calibrate", "Audit",
    ];

    // 76 projects
    for p in 0..76usize {
        let pid = format!("p{p:03}");
        let dom = domains[p % domains.len()];
        let title = format!("{dom}-rev{}", p / domains.len() + 1);
        let root = format!("/home/user/hw/{title}");
        st.apply(&json!({
            "$": "ProjectCreated",
            "id": pid,
            "title": title,
            "root": root,
            "at": base_ts + p as u64 * 100
        }));
    }

    // 25 bots
    for b in 0..25usize {
        let bid = format!("bot-{b:02}");
        let bth = format!("t-bot-{b:02}");
        let name = if b == 0 { "Bub".to_string() } else { format!("Agent-{dom}-{b}", dom = domains[b % domains.len()]) };
        st.apply(&json!({
            "$": "ThreadCreated",
            "id": bth,
            "project": "scratch",
            "title": name,
            "provider": "claude",
            "model": "sonnet",
            "at": base_ts + b as u64
        }));
        st.apply(&json!({
            "$": "BotSet",
            "id": bid,
            "name": name,
            "thread": bth,
            "persona": "Hardware review bot",
            "at": base_ts + b as u64
        }));
    }
    st.apply(&json!({"$": "UberSet", "bot": "bot-00", "uid": "u1"}));

    // 15 rooms
    for r in 0..15usize {
        st.apply(&json!({
            "$": "RoomSet",
            "id": format!("room-{r:02}"),
            "name": format!("hw-team-{}", domains[r % domains.len()]),
            "members": "bot-00\nbot-01\nbot-02",
            "ephemeral": false,
            "closed": false,
            "at": base_ts + r as u64 * 50
        }));
    }

    // 7,500 threads across 76 projects
    for i in 0..7_500usize {
        let tid = format!("t-{i:05}");
        let pid = format!("p{:03}", i % 76);
        let dom = domains[i % domains.len()];
        let act = actions[(i / 7) % actions.len()];
        // Include realistic duplicate titles so slug deduplication is exercised
        let title = if i % 50 == 0 {
            format!("{act} {dom} schematic review")
        } else {
            format!("{act} {dom} issue #{i} impedance check")
        };
        let at = base_ts + 10_000 + i as u64 * 10;
        st.apply(&json!({
            "$": "ThreadCreated",
            "id": tid,
            "project": pid,
            "title": title,
            "provider": "claude",
            "model": "sonnet",
            "at": at
        }));
        if i % 3 == 0 {
            st.apply(&json!({
                "$": "ThreadSettled",
                "id": tid,
                "manual": false,
                "at": at + 5
            }));
        } else if i % 29 == 0 {
            st.apply(&json!({
                "$": "TurnChanged",
                "thread": tid,
                "state": "running",
                "at": at + 5
            }));
        }
        if i % 4 == 0 {
            st.apply(&json!({
                "$": "SettingSet",
                "key": format!("summary.{tid}"),
                "value": format!("Checked {dom} layout impedance and decoupling caps for #{i}"),
                "at": at + 6
            }));
        }
    }

    // 450 delegated tasks (half active, half done)
    for k in 0..450usize {
        let task_id = format!("task-{k:04}");
        let parent = format!("t-{:05}", (k * 13) % 7_500);
        let child = format!("t-{:05}", (k * 13 + 1) % 7_500);
        st.apply(&json!({
            "$": "TaskDelegated",
            "task": task_id,
            "parent": parent,
            "child": child,
            "depth": 1,
            "at": base_ts + 200_000 + k as u64
        }));
        if k % 2 == 0 {
            st.apply(&json!({
                "$": "TaskStateSet",
                "task": task_id,
                "state": "done",
                "summary": "finished",
                "at": base_ts + 201_000 + k as u64
            }));
        }
    }

    // 40 open asks + 500 historical closed asks
    for a in 0..540usize {
        let aid = format!("ask-{a:04}");
        let th = format!("t-{:05}", (a * 11) % 7_500);
        st.apply(&json!({
            "$": "AskOpened",
            "id": aid,
            "thread": th,
            "kind": if a % 2 == 0 { "approval" } else { "question" },
            "tool": "Bash",
            "detail": "Run DRC check?",
            "options": "yes\nno",
            "at": base_ts + 250_000 + a as u64
        }));
        if a >= 40 {
            st.apply(&json!({
                "$": "AskClosed",
                "id": aid,
                "answer": "yes",
                "at": base_ts + 251_000 + a as u64
            }));
        }
    }

    // 140,000 settings (realistic mix of sidebar.*, tok.*, seen.*, told.*, usage.*, summary.*)
    let prefixes = [
        "tok.day.2026-12-01.",
        "seen.t-",
        "told.t-",
        "usage.t-",
        "sidebar.looked.t-",
        "sidebar.visit.p",
        "session.t-",
    ];
    let existing = st.settings.len();
    let need = 140_000usize.saturating_sub(existing);
    for s in 0..need {
        let pre = prefixes[s % prefixes.len()];
        let k = format!("{pre}{s:06}");
        let v = format!("{}", base_ts + s as u64);
        st.apply(&json!({
            "$": "SettingSet",
            "key": k,
            "value": v,
            "at": base_ts + 300_000 + s as u64
        }));
    }

    (st, base_ts + 500_000)
}

#[test]
#[ignore]
fn live_scale_benchmark() {
    let rss0 = rss_kib();
    let t_build = Instant::now();
    let (st, now) = build_live_scale_state();
    let build_ms = t_build.elapsed().as_secs_f64() * 1000.0;
    let rss1 = rss_kib();

    println!("=== PEBBLE INDEX LIVE-SCALE BENCHMARK ===");
    println!(
        "Dataset: {} projects, {} threads, {} settings, {} tasks, {} asks, {} bots, {} rooms",
        st.projects.len(),
        st.threads.len(),
        st.settings.len(),
        st.tasks.len(),
        st.asks.len(),
        st.bots_nav.len(),
        st.rooms_nav.len(),
    );
    println!(
        "State fold: {build_ms:.1} ms | RSS: {rss0} KiB -> {rss1} KiB (delta +{} KiB = {:.1} MiB)",
        rss1.saturating_sub(rss0),
        rss1.saturating_sub(rss0) as f64 / 1024.0
    );

    // 1. Sigil completions (rows_at)
    bench("sigil '>' empty (top threads)", 50, || {
        let rows = mention::rows_at(&st, "t-00001", ">", 1);
        assert!(!rows.is_empty());
    });
    bench("sigil '>' query '>lidar'", 50, || {
        let rows = mention::rows_at(&st, "t-00001", "check >lidar", 12);
        assert!(!rows.is_empty());
    });
    bench("sigil '>' query '>usb-pd'", 50, || {
        let rows = mention::rows_at(&st, "t-00001", "see >usb-pd", 11);
        assert!(!rows.is_empty());
    });
    bench("sigil '%' query '%motor'", 50, || {
        let rows = mention::rows_at(&st, "t-00001", "%motor", 6);
        assert!(!rows.is_empty());
    });
    bench("sigil '@' query '@bub'", 50, || {
        let rows = mention::rows_at(&st, "t-00001", "@bub", 4);
        assert!(!rows.is_empty());
    });
    bench("sigil '#' query '#hw'", 50, || {
        let rows = mention::rows_at(&st, "t-00001", "#hw", 3);
        assert!(!rows.is_empty());
    });
    bench("mentions.resolve (refs_plain)", 50, || {
        let refs = mention::refs_plain(&st, "compare >fix-pcb-router-schematic-review-00000 and %lidar-sensor-rev1 with @bub");
        assert!(!refs.is_empty());
    });

    // 2. Title search across 7,500 threads (PebbleIndex)
    let ws = search::words("lidar impedance");
    bench("thread.search titles ('lidar impedance')", 50, || {
        let hits = st.pebble.search_titles(&ws, true, 12);
        assert!(!hits.is_empty());
    });

    // 2b. give_hits on 7,500 threads (PebbleIndex O(W) vs legacy O(N) slice)
    bench("pebble.give_hits (O(W) indexed)", 50, || {
        let hits = st.pebble.give_hits("hand >fix-pcb-router-schematic-review-00000 and %lidar-sensor-rev1 to @bub");
        assert_eq!(hits.len(), 3);
    });
    let all_threads: Vec<(String, String)> = st.threads.iter().map(|(i, t)| (i.clone(), t.title.clone())).collect();
    let all_projects: Vec<(String, String)> = st.projects.iter().map(|(i, p)| (i.clone(), p.title.clone())).collect();
    let all_bots: Vec<(String, String)> = st.bots_nav.iter().map(|(i, b)| (i.clone(), b.name.clone())).collect();
    bench("mention::give_hits (slice, 7.5k th)", 30, || {
        let hits = mention::give_hits("hand >fix-pcb-router-schematic-review-00000 and %lidar-sensor-rev1 to @bub", &all_threads, &all_projects, &all_bots);
        assert_eq!(hits.len(), 3);
    });

    // 2b2. Thread switch / busy thread render prep (RefIndex + status + owns_work + wants_person)
    bench("thread switch prep (busy Bub/thread)", 100, || {
        let ri = mention::RefIndex::new(&st);
        let r = ri.refs_in("local", "check >fix-pcb-router-schematic-review-00000 %lidar-sensor-rev1 @bub #hw-team-pcb-router");
        let w = crate::state::visible::status(&st, "t-00001");
        let ow = crate::state::visible::owns_work(&st, "t-00001");
        let wp = crate::state::visible::wants_person(&st, "t-00001");
        assert!(!r.is_empty() && !w.is_empty() && (ow || !ow) && (wp || !wp));
    });

    // 2c. Checkpoint reload + rebuild_pebble_index() startup latency
    let ckpt_bytes = serde_json::to_vec(&st).unwrap();
    let t_reload = Instant::now();
    let mut restored: State = serde_json::from_slice(&ckpt_bytes).unwrap();
    let t_rebuild = Instant::now();
    restored.rebuild_pebble_index();
    let rebuild_ms = t_rebuild.elapsed().as_secs_f64() * 1000.0;
    let total_reload_ms = t_reload.elapsed().as_secs_f64() * 1000.0;
    println!("Checkpoint reload: {total_reload_ms:.1} ms (pebble rebuild alone: {rebuild_ms:.1} ms, indexed {} threads)", restored.pebble.indexed_threads());

    // 2d. Incremental commit overhead (500 live mutations)
    let mut commit_ms = Vec::with_capacity(500);
    for k in 0..500u64 {
        let ev = json!({
            "$": "ThreadRenamed",
            "id": format!("t-{:05}", k % 7500),
            "title": format!("Updated lidar thermal check #{k}"),
            "at": now + 100 + k
        });
        let t0 = Instant::now();
        restored.apply(&ev);
        commit_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    println!(
        "incremental commit (500 renames)           | p50: {:>7.3} ms | p95: {:>7.3} ms | p99: {:>7.3} ms",
        pct(&mut commit_ms.clone(), 0.50),
        pct(&mut commit_ms.clone(), 0.95),
        pct(&mut commit_ms, 0.99),
    );

    // 2e. Concurrent read latency under active write load (6 readers + 1 writer on RwLock<State>)
    {
        let shared = std::sync::Arc::new(std::sync::RwLock::new(restored));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let w_shared = shared.clone();
        let w_stop = stop.clone();
        let writer = std::thread::spawn(move || {
            let mut k = 0u64;
            while !w_stop.load(std::sync::atomic::Ordering::Relaxed) {
                let ev = json!({
                    "$": "MessagePosted",
                    "thread": format!("t-{:05}", k % 7500),
                    "msg": format!("cm-{k}"),
                    "role": "user",
                    "text": "concurrent write probe",
                    "at": now + 2000 + k
                });
                {
                    let mut g = w_shared.write().unwrap();
                    g.apply(&ev);
                }
                k += 1;
                std::thread::sleep(std::time::Duration::from_micros(200));
            }
            k
        });
        let mut readers = Vec::new();
        for _ in 0..6 {
            let r_shared = shared.clone();
            let ws_c = ws.clone();
            readers.push(std::thread::spawn(move || {
                let mut lat = Vec::with_capacity(60);
                for i in 0..60 {
                    let t0 = Instant::now();
                    let g = r_shared.read().unwrap();
                    if i % 2 == 0 {
                        let rows = mention::rows_at(&g, "t-00001", "see >lidar", 10);
                        assert!(!rows.is_empty());
                    } else {
                        let hits = g.pebble.search_titles(&ws_c, true, 12);
                        assert!(!hits.is_empty());
                    }
                    lat.push(t0.elapsed().as_secs_f64() * 1000.0);
                }
                lat
            }));
        }
        let mut all_lat = Vec::new();
        for r in readers {
            all_lat.extend(r.join().unwrap());
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let writes = writer.join().unwrap();
        let p50 = pct(&mut all_lat.clone(), 0.50);
        let p95 = pct(&mut all_lat.clone(), 0.95);
        let p99 = pct(&mut all_lat, 0.99);
        println!(
            "concurrent reads under live writes ({writes} w) | p50: {p50:>7.3} ms | p95: {p95:>7.3} ms | p99: {p99:>7.3} ms (n=360)"
        );
    }

    // 3. Settings prefix lookup on 140,000 settings
    bench("settings_prefix ('sidebar.visit.')", 100, || {
        let c = st.settings_prefix("sidebar.visit.").count();
        assert!(c > 0);
    });

    // 4. Sidebar / view.update sections::build on 76 projects, 7,500 threads, 140k settings, 450 tasks
    let rows = crate::present::merged::merged_projects(&st, &[], &|_| false, &|_| String::new(), "here", &[]);
    let open = std::collections::HashSet::new();
    let ctx_empty = sections::Ctx { hub: "local", now, query: "", open: &open, selected: "t-00001" };
    bench("view.update sections::build (7.5k th)", 15, || {
        let out = sections::build(&st, &rows, &serde_json::Value::Null, &ctx_empty);
        assert!(out.is_array());
    });
    let ctx_search = sections::Ctx { hub: "local", now, query: "lidar", open: &open, selected: "t-00001" };
    bench("view.update sections::build search", 15, || {
        let out = sections::build(&st, &rows, &serde_json::Value::Null, &ctx_search);
        assert!(out.is_array());
    });

    // 5. Full-text message search index (20,000 messages flushed to search.bin)
    let tmp = crate::plat::tmp::file("pebble-bench", "events.jsonl");
    let store = Store::open(tmp.path()).unwrap();
    let mut lines = Vec::with_capacity(20_000);
    for i in 0..20_000usize {
        let tid = format!("t-{:05}", i % 7_500);
        let dom = ["impedance", "decoupling", "schematic", "bootloader", "thermal", "differential", "gerber", "oscilloscope"][i % 8];
        let extra = if i % 97 == 0 { "pebble_needle_exact" } else { "nominal_trace_width" };
        lines.push(json!({
            "$": "MessagePosted",
            "thread": tid,
            "msg": format!("m-{i:06}"),
            "role": if i % 2 == 0 { "user" } else { "assistant" },
            "text": format!("Measured {dom} on channel {} with token_{i} and {extra} across bus {}", i % 16, i % 64),
            "at": 1_796_000_000u64 + i as u64
        }).to_string());
    }
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    store.append_many(&refs).unwrap();
    let t_idx = Instant::now();
    let mut idx = Index::default();
    idx.sync(&store);
    let idx_ms = t_idx.elapsed().as_secs_f64() * 1000.0;
    println!("Full-text index sync+flush (20k msgs): {idx_ms:.1} ms");

    let q1 = search::words("pebble_needle_exact");
    bench("full-text query ('pebble_needle_exact')", 30, || {
        let (hits, _) = idx.query(&store, &q1, None, &|_| true, Some(3), 40, true);
        assert!(!hits.is_empty());
    });
    let q2 = search::words("impedance decoupling");
    bench("full-text query ('impedance decoupling')", 30, || {
        let (hits, _) = idx.query(&store, &q2, None, &|_| true, Some(3), 40, true);
        assert!(hits.len() <= 40);
    });
    let q3 = search::words("bootloader");
    bench("full-text find in thread ('bootloader')", 30, || {
        let (hits, _) = idx.query(&store, &q3, Some("t-00003"), &|_| true, None, 1000, true);
        assert!(!hits.is_empty());
    });
}
