//! Same workload for baseline and candidate. No sockets, external services or real agent turns.
use crate::{
    hub::{Cfg, Hub},
    memory_meter::Run,
    present::{screen::Recent, NotPorted, Routed},
};
use serde_json::json;
use std::{io::Write, mem::size_of, sync::Arc};

pub static SHARED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const THREADS: usize = 576;
const PROJECTS: usize = 96;

fn fixture(dir: &std::path::Path) {
    let mut log = std::io::BufWriter::new(std::fs::File::create(dir.join("events.jsonl")).unwrap());
    for p in 0..PROJECTS {
        writeln!(log, "{}", json!({"$":"ProjectCreated","id":format!("p{p}"),"title":format!("Bench {p}"),"root":"","at":1})).unwrap();
    }
    for t in 0..THREADS {
        let id = format!("t{t}");
        writeln!(log, "{}", json!({"$":"ThreadCreated","id":id,"project":format!("p{}",t%PROJECTS),"title":format!("Board revision {t}"),"env":"local","provider":"claude","model":"","branch":"","worktree":"","at":2})).unwrap();
        for i in 0..if t < 8 { 1024 } else { 96 } {
            let role = if i % 4 == 0 { "user" } else { "assistant" };
            let text = format!(
                "Review {t}/{i} — {}\n\n{}",
                "Check traces and clearance. ".repeat(4),
                (0..if role == "user" { 1 } else { 16 })
                    .map(|j| format!("- R{j} net **P{t}** on layer `L{}` at ({i}, {j})\n", j % 4))
                    .collect::<String>()
            );
            writeln!(log, "{}", json!({"$":"MessagePosted","thread":id,"msg":format!("m{t}-{i}"),"role":role,"text":text,"at":2_000_000_000 + i})).unwrap();
        }
    }
    log.flush().unwrap();
}

#[tokio::test]
#[ignore = "run alone with scripts/memory-bench.sh"]
async fn workspace() {
    let mode = std::env::var("BP_BENCH_ALLOC").unwrap_or_else(|_| "default".into());
    eprintln!("ALLOC mode={mode}");
    #[cfg(target_env = "gnu")]
    if mode != "default" {
        crate::tune_allocator();
        if mode != "tuned" {
            let opts = mode.split(',').map(|s| s.parse::<i32>().unwrap()).collect::<Vec<_>>();
            assert!(matches!(opts.as_slice(), [1 | 2, 64 | 128, 0 | 128]));
            unsafe {
                assert_eq!(libc::mallopt(libc::M_ARENA_MAX, opts[0]), 1);
                assert_eq!(libc::mallopt(libc::M_MMAP_THRESHOLD, opts[1] * 1024), 1);
                assert_eq!(libc::mallopt(libc::M_TOP_PAD, opts[2] * 1024), 1);
            }
        }
    }
    SHARED.store(true, std::sync::atomic::Ordering::Relaxed);
    let home = crate::plat::tmp::dir("mem-workspace");
    fixture(&home);
    eprintln!(
        "SIZES Thread={} Row={} Ent={} CachedMergedThread={} SentBody={} Value={}",
        size_of::<crate::state::Thread>(),
        size_of::<crate::model::Row>(),
        size_of::<crate::model::Ent>(),
        size_of::<crate::present::merged::CachedMergedThread>(),
        size_of::<crate::hub::SentBody>(),
        size_of::<serde_json::Value>()
    );
    crate::json_budget::calibrate();
    let meter = Run::start();
    meter.sample("idle");
    let screen = Recent::new();
    let presenter = Routed::new(
        Arc::new(NotPorted),
        vec![Box::new(screen.clone())],
        &home,
        false,
    );
    let cfg = Cfg {
        home: home.to_path_buf(),
        version: "1".into(),
        commit: "bench".into(),
        listen: "127.0.0.1:3799".into(),
        os: "linux".into(),
        arch: "x64".into(),
    };
    let h = Hub::start(cfg, Arc::new(presenter)).await.unwrap();
    screen.bind(&h);
    meter.sample("index");
    let policies = crate::statehost::start_with(h.clone(), Some(true));
    tokio::time::timeout(std::time::Duration::from_secs(120), async {
        while !policies.booted() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        policies.with_state(|s| (s.projects.len(), s.threads.len())),
        Some((PROJECTS, THREADS))
    );
    meter.sample("policy");
    policies.with_state(|st| {
        use crate::present::merged::{merged_projects_in, CachedMerged};
        let rows = merged_projects_in(
            st,
            &[],
            &|_| false,
            &|_| String::new(),
            &|_| String::new(),
            "bench",
            &[],
            &|_| String::new(),
            &|_| String::new(),
        );
        let cache = CachedMerged::from_merged(&rows, st, &[]);
        drop(rows);
        meter.sample("with_merge");
        assert_eq!(cache.hydrate(st, &[]).len(), PROJECTS);
    });
    meter.sample("without_merge");
    for t in 0..THREADS {
        let page = h.page(&format!("t{t}"), 0, 32).await.unwrap();
        assert!(page.rows.len() >= 32);
    }
    meter.sample("pages");
    let mut clients: Vec<_> = (0..4).map(|_| h.connect(true).0).collect();
    let mut durations = Vec::new();
    let mut deltas = 0;
    for rev in 1..=16u64 {
        for (idx, c) in clients.iter_mut().enumerate() {
            let thread = format!("t{}", (rev - 1) * 4 + idx as u64);
            let p = json!({"version":1,"hub":"bench","generation":c.gen,"epoch":h.epoch,"requestRevision":rev,
                "target":{"kind":"thread","id":thread},"nativeSidebar":1, "client":{"kind":"desktop"},
                "session":{"sel":thread,"drafts":{"@ob.closed":"1"},"open":{}},
                "viewDelta":{"version":1,"token":if rev == 1 { String::new() } else { (rev-1).to_string() }}});
            let start = std::time::Instant::now();
            let out = h
                .view_request(
                    c,
                    json!(crate::session::CONTROL_ID_FLOOR + rev),
                    "view.open",
                    &json!({"p":p}),
                )
                .await;
            durations.push(start.elapsed().as_micros());
            let answer = &out[0];
            assert_eq!(answer["ok"], true, "{:?}", answer["error"]);
            let r = &answer["result"];
            assert_eq!(r["viewDelta"]["token"], rev.to_string());
            if r["viewDelta"]["ops"].is_array() {
                deltas += 1;
            } else {
                assert!(r["shown"]["thread"]["entries"].as_array().unwrap().len() >= 16);
            }
        }
        if rev == 1 {
            meter.sample("four_views");
        }
    }
    durations.sort_unstable();
    eprintln!(
        "VIEWS deltas={deltas} p50_us={} p95_us={}",
        durations[31], durations[60]
    );
    assert!(deltas > 0);
    drain().await;
    meter.sample("drained");
    drain().await;
    meter.sample("views");
    std::hint::black_box(&clients);
    #[cfg(target_env = "gnu")]
    unsafe { libc::malloc_trim(0); }
    meter.sample("trimmed");
    for c in &clients { h.detach(c.client); }
    drop(clients);
    drain().await;
    meter.sample("disconnected");
    crate::present::thread::census(&meter);
    crate::session::release_hot_windows();
    meter.sample("without_hot_windows");
    crate::retained::release_buffers();
    meter.sample("without_scratch");
    crate::session::clear_window_page_cache_for_test();
    meter.sample("without_windows");
    screen.census(&meter);
    h.census(&meter);
    crate::present::keys::census(&meter);
    // Force a cold read of the first transcript after cache churn, including the oldest message.
    let p = h.page("t0", 33, 32).await.unwrap();
    assert!(p
        .rows
        .iter()
        .any(|r| r.id == "m0-0" && r.text.starts_with("Review 0/0 — ")));
    drop(p);
    meter.sample("reloaded");
    // Terminal census on this disposable instance only. No further reads or commits.
    h.store.census(&meter);
    policies.census(&meter);
    *h.model.write().await = Default::default();
    meter.sample("without_model");
}

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
static PENDING: AtomicUsize = AtomicUsize::new(0);
pub(crate) struct Pending;
impl Pending {
    pub(crate) fn new() -> Self {
        PENDING.fetch_add(1, SeqCst);
        Self
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        PENDING.fetch_sub(1, SeqCst);
    }
}

async fn drain() {
    // Require completed blocking drops and a quiet allocator for three ticks.
    let mut last = crate::memory_meter::live();
    let mut stable = 0;
    for _ in 0..500 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let live = crate::memory_meter::live();
        stable = if PENDING.load(SeqCst) == 0 && live == last { stable + 1 } else { 0 };
        if stable == 3 { return; }
        last = live;
    }
    panic!("deferred destruction did not settle");
}

// One actual rendered timeline supplied by the independent socket verifier.
// Run separately so compression trials never enter the measured heap.
#[test]
#[ignore = "requires a synthetic 32-row timeline from memory_workspace.py"]
fn codecs() {
    use std::io::Read;
    let path = std::path::PathBuf::from(std::env::var_os("BP_TIMELINE_SAMPLE").unwrap());
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 32);
    let raw = crate::cbor::encode(&v);
    std::fs::write(path.with_extension("cbor"), &raw).unwrap();
    for method in ["cbor", "cbor_deflate", "cbor_ruzstd", "json_deflate"] {
        let mut times = Vec::new();
        let mut reads = Vec::new();
        let mut size = 0;
        for _ in 0..31 {
            let start = std::time::Instant::now();
            let encoded = if method == "json_deflate" { serde_json::to_vec(&v).unwrap() } else { crate::cbor::encode(&v) };
            let bytes = match method {
                "cbor" => encoded,
                "cbor_ruzstd" => ruzstd::encoding::compress_to_vec(&encoded[..], ruzstd::encoding::CompressionLevel::Fastest),
                _ => {
                    let mut writer = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
                    writer.write_all(&encoded).unwrap();
                    writer.finish().unwrap()
                }
            };
            size = bytes.len();
            times.push(start.elapsed().as_nanos());
            let start = std::time::Instant::now();
            let mut restored = Vec::new();
            match method {
                "cbor" => restored = bytes,
                "cbor_ruzstd" => { ruzstd::decoding::StreamingDecoder::new(&bytes[..]).unwrap().read_to_end(&mut restored).unwrap(); }
                _ => { flate2::read::DeflateDecoder::new(&bytes[..]).read_to_end(&mut restored).unwrap(); }
            }
            let rebuilt = if method == "json_deflate" { serde_json::from_slice(&restored).unwrap() } else { crate::cbor::decode(&restored).unwrap() };
            reads.push(start.elapsed().as_nanos());
            assert_eq!(serde_json::to_vec(&rebuilt).unwrap(), serde_json::to_vec(&v).unwrap());
        }
        times.sort_unstable();
        reads.sort_unstable();
        eprintln!("CODEC {method} bytes={size} encode_ns={} decode_ns={}", times[15], reads[15]); // i18n-ok: benchmark output
    }
}
