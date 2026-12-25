//! The hub's side of dev-profile (compiled only with the `dev-profile` feature; docs/DEV-PROFILE.md): starting the snapshot writer, the
//! `backplane-hub dev-profile ...` command the optimizer bot and a person read reports with, and the `dev.profile.*` RPCs the GPUI HUD reads
//! the live hub through. A default build has none of this: no module, no subcommand, no method (`hub.rs` answers it "unknown method").
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Arc, time::Duration};

/// Starts the snapshots for this hub: tagged with its commit, platform and the size of its home (threads, projects, settings, bots, rooms, log lines).
pub fn start(hub: &Arc<crate::hub::Hub>) {
    let weak = Arc::downgrade(hub);
    let every = std::env::var("BACKPLANE_DEV_PROFILE_INTERVAL").ok().and_then(|v| v.parse().ok()).unwrap_or(10u64);
    bp_prof::start(bp_prof::Config { app: "hub", home: hub.cfg.home.clone(), commit: hub.cfg.commit.clone(), dirty: option_env!("BACKPLANE_DEV_DIRTY").is_some_and(|v| v == "1"), interval: Duration::from_secs(every), scale: Some(Box::new(move || scale(&weak))) });
}
fn scale(hub: &std::sync::Weak<crate::hub::Hub>) -> Value {
    let st = crate::statehost::policies().and_then(|p| p.with_state(|st| json!({"threads": st.threads.len(), "projects": st.projects.len(), "settings": st.settings.len(), "bots": st.bots_nav.len(), "rooms": st.rooms_nav.len()})));
    let mut v = st.unwrap_or_else(|| json!({}));
    if let Some(h) = hub.upgrade() { v["log_lines"] = json!(h.store.len()); let ids = h.clients(); v["clients"] = json!(ids.len()); let q = ids.iter().map(|c| h.outbox_pending(*c)).max().unwrap_or(0); bp_prof::gauge("ws.outbox.pending.max", q as f64); v["outbox_pending_max"] = json!(q); }
    v
}

/// The hub's dev-profile RPCs. `dev.profile.report` {top?, traces?, prefix?, text?}: this run's live report (the same JSON the CLI prints);
/// `dev.profile.flush`: writes a snapshot now and says where. None: not one of them.
pub fn rpc(m: &str, p: &Value, home: &std::path::Path) -> Option<Value> {
    match m {
        "dev.profile.report" => {
            let o = bp_prof::report::Opts { top: p["top"].as_u64().unwrap_or(25).clamp(1, 200) as usize, traces: p["traces"].as_u64().unwrap_or(8).clamp(0, 64) as usize, commit: None, app: None, prefix: p["prefix"].as_str().map(str::to_string) };
            let live = bp_prof::live();
            let mut r = bp_prof::report::report(std::slice::from_ref(&live), &o);
            if p["text"] == true { r["text"] = json!(bp_prof::report::text_report(&r)) }
            Some(r)
        }
        // the web client's values (web/src/dev-profile.ts, a `bun web/build.ts --dev-profile` bundle): ms durations per name, bounded here too
        "dev.profile.web" => {
            let mut spans: Vec<(String, bp_prof::hist::Hist)> = vec![];
            for (k, v) in p["spans"].as_object().into_iter().flatten().take(256) {
                let name = bp_prof::intern("web", k).trim_start_matches("web.").to_string(); let mut h = bp_prof::hist::Hist::default();
                for x in v.as_array().into_iter().flatten().take(4096) { if let Some(ms) = x.as_f64().filter(|m| m.is_finite() && *m >= 0.0) { h.add((ms * 1e6) as u64) } }
                if h.n > 0 { spans.push((name, h)) }
            }
            let counters: Vec<(String, u64)> = p["counters"].as_object().into_iter().flatten().take(64).map(|(k, v)| (bp_prof::intern("web", k).trim_start_matches("web.").to_string(), v.as_u64().unwrap_or(0))).collect();
            let ua = p["ua"].as_str().unwrap_or("").chars().take(120).collect::<String>();
            let s = bp_prof::write_external(home, "web", option_env!("BACKPLANE_COMMIT").unwrap_or("unknown"), option_env!("BACKPLANE_DEV_DIRTY") == Some("1"), 10_000, &spans, &counters, json!({"os": "browser", "ua": ua}));
            Some(json!({"written": s["spans"].as_array().map_or(0, |a| a.len())}))
        }
        "dev.profile.flush" => { let s = bp_prof::flush_now(); Some(json!({"written": s.is_some(), "dir": bp_prof::dir_of(home)})) }
        _ => None,
    }
}

/// The web client's dev-profile bundle, read once per asset and kept (a dozen files at most): from `BACKPLANE_DEV_WEB_DIST`, else this checkout's
/// web/dist-dev-profile/. None when there is none: the embedded web/dist is served as in any build.
/// Its gzip form and tag are made on that first read (a release has them from build.rs).
pub fn web_asset(path: &str) -> Option<&'static WebAsset> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Option<&'static WebAsset>>>> = std::sync::OnceLock::new();
    let dir = std::env::var_os("BACKPLANE_DEV_WEB_DIST").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/dist-dev-profile")));
    let rel = path.strip_prefix("/assets/").map(|r| format!("assets/{r}"))?;
    if rel.contains("..") { return None }
    let mut c = CACHE.get_or_init(Default::default).lock().unwrap();
    *c.entry(rel.clone()).or_insert_with(|| std::fs::read(dir.join(rel)).ok().map(|plain| {
        use {sha2::Digest, std::io::Write};
        let mut z = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
        let gz = z.write_all(&plain).and_then(|()| z.finish()).unwrap_or_default();
        let etag = format!("W/\"{}\"", hex::encode(&sha2::Sha256::digest(&plain)[..16]));
        &*Box::leak(Box::new(WebAsset { plain, gz, etag }))
    }))
}
pub struct WebAsset { pub plain: Vec<u8>, pub gz: Vec<u8>, pub etag: String }

const USAGE: &str = "usage: backplane-hub dev-profile report [--home DIR] [--json] [--top N] [--traces N] [--commit SHA] [--app hub|gpui] [--prefix rpc.]
       backplane-hub dev-profile diff   [--home DIR] [--json] [--base SHA] [--head SHA] [--app hub|gpui] [--min-samples N] [--rel 0.10] [--abs-ms 0.25] [--fail-on-regress]
       backplane-hub dev-profile commits [--home DIR]
       backplane-hub dev-profile path   [--home DIR]
  DIR defaults to $BACKPLANE_HOME. Snapshots: DIR/dev-profile/{hub,gpui}.jsonl (schema_version 1). diff exits 3 on a regression with --fail-on-regress.
";

/// `backplane-hub dev-profile ...`: reports over the snapshots on disk. Returns the exit code.
pub fn cli(a: &[String]) -> i32 {
    let mut it = a.iter(); let Some(cmd) = it.next() else { eprint!("{USAGE}"); return 2 };
    let (mut home, mut json_out, mut fail) = (std::env::var("BACKPLANE_HOME").ok().map(PathBuf::from), false, false);
    let (mut o, mut d) = (bp_prof::report::Opts::default(), bp_prof::report::DiffOpts::default());
    let (mut base, mut head) = (None::<String>, None::<String>);
    while let Some(k) = it.next() {
        let mut val = || it.next().cloned().ok_or(());
        let ok = match k.as_str() {
            "--home" => val().map(|v| home = Some(PathBuf::from(v))), "--json" => { json_out = true; Ok(()) }, "--fail-on-regress" => { fail = true; Ok(()) }
            "--top" => val().and_then(|v| v.parse().map_err(|_| ())).map(|n: usize| { o.top = n; d.top = n }),
            "--traces" => val().and_then(|v| v.parse().map_err(|_| ())).map(|n| o.traces = n),
            "--commit" => val().map(|v| o.commit = Some(v)), "--prefix" => val().map(|v| o.prefix = Some(v)),
            "--app" => val().map(|v| { o.app = Some(v.clone()); d.app = Some(v) }),
            "--base" => val().map(|v| base = Some(v)), "--head" => val().map(|v| head = Some(v)),
            "--min-samples" => val().and_then(|v| v.parse().map_err(|_| ())).map(|n| d.min_samples = n),
            "--rel" => val().and_then(|v| v.parse().map_err(|_| ())).map(|n| d.rel = n),
            "--abs-ms" => val().and_then(|v| v.parse().map_err(|_| ())).map(|n| d.abs_ms = n),
            _ => Err(()),
        };
        if ok.is_err() { eprint!("{USAGE}"); return 2 }
    }
    let Some(home) = home else { eprintln!("dev-profile: give --home DIR (or set BACKPLANE_HOME)"); return 2 };
    let dir = bp_prof::dir_of(&home);
    let snaps = bp_prof::report::load_dir(&dir);
    let out = |v: &Value, text: String| if json_out { println!("{}", serde_json::to_string_pretty(v).unwrap_or_default()) } else { print!("{text}") };
    match cmd.as_str() {
        "path" => { println!("{}", dir.display()); 0 }
        "commits" => { for c in bp_prof::report::commits(&snaps) { println!("{c}") } 0 }
        "report" => { if snaps.is_empty() { eprintln!("dev-profile: no snapshots in {} (run a dev-profile build: BACKPLANE_DEV_PROFILE=1 scripts/dev-build.sh)", dir.display()); return 1 }
            let r = bp_prof::report::report(&snaps, &o); out(&r, bp_prof::report::text_report(&r)); 0 }
        "diff" => { let r = bp_prof::report::diff(&snaps, base.as_deref(), head.as_deref(), &d); out(&r, bp_prof::report::text_diff(&r)); if fail && r["pass"] != true { 3 } else { 0 } }
        _ => { eprint!("{USAGE}"); 2 }
    }
}
