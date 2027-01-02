//! backplane-hub: the Backplane hub for native clients (GPUI, SwiftUI, Compose).
//! HTTP + authenticated WebSocket; renderer `mobile`; the picture comes from the presenter.
#[macro_use] #[path = "../../logline.rs"] mod logline;
#[path = "../../build_version.rs"] mod build_version;
#[path = "../../json_budget.rs"] mod json_budget;
mod retained; mod kept;
#[macro_use] mod devprof_macros; #[cfg(feature = "dev-profile")] mod devprof; #[cfg(test)] mod devprof_gate_tests;
mod agents; mod memscope; #[cfg(target_os = "linux")] mod memwatch; mod scopeprobe; mod api; mod enterprise; mod fab; mod plan; mod review; mod google; mod import014; mod auth; mod bots; mod cbor; mod commands; mod data; use bp_plat::copy; mod delta; mod files; mod guard; mod hub; use bp_md as md; mod mcpx; mod skillx; mod machine_label; mod lockorder; mod mirror; mod model; #[allow(dead_code)] mod mouse; mod net; mod paras; use bp_plat::plat; mod present;
mod presenter; use bp_plat::proc; mod restarting; mod push; mod session; mod settings; mod shelf; mod sidebar; mod signal; mod solidcraft; mod stamp; mod state; #[path = "state/host.rs"] mod statehost; mod status_api; mod ckpt; mod ckptrun; mod prefold; #[cfg(test)] mod fold_inputs; #[cfg(test)] mod fold_golden; /* the build scripts it runs are the Linux and macOS build machines' (dev-build.sh), not the Windows hub's */ #[cfg(all(test, unix))] mod oneshot_script_tests; #[cfg(all(test, unix))] mod codex_apikey_tests; mod startup; mod store; mod stuck; mod term; mod tray; mod update; mod voice; mod wire; mod window;

#[cfg(test)] #[path = "../../winres.rs"] mod winres; #[cfg(test)] mod winres_tests; #[cfg(test)] mod web_dist_tests;
/// The test program never runs `main`: a shell's soft limit of 1,024 open files (256 on macOS) failed a dozen unrelated tests a run. Raised as the hub does it, before any test.
/// Also enables `bp_plat::proc`'s test-only process refusals (whose own `cfg!(test)` is false when compiled as a dependency of `backplane-hub`).
#[cfg(all(test, unix))] #[used]
#[cfg_attr(target_os = "macos", link_section = "__DATA,__mod_init_func")] #[cfg_attr(not(target_os = "macos"), link_section = ".init_array")]
static TESTS_RAISE_NOFILE: extern "C" fn() = { extern "C" fn raise() { plat::hub::raise_nofile(); proc::enable_test_mode(); } raise };
#[cfg(all(test, windows))] #[used]
#[link_section = ".CRT$XCU"]
static TESTS_ENABLE_TEST_MODE: extern "C" fn() = { extern "C" fn enable() { proc::enable_test_mode(); } enable };

use anyhow::{Context, Result};
#[cfg(test)] use auth::Req;
#[cfg(test)] use futures_util::StreamExt;
use hub::Hub;
use wire::*;
#[cfg(test)] use serde_json::{json, Value};
use std::{path::PathBuf, sync::Arc, time::Duration};
#[cfg(test)] use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
#[cfg(test)] use tokio::net::TcpStream;
#[cfg(test)] use tokio_tungstenite::tungstenite::Message;

const USAGE: &str = "usage: backplane-hub --home DIR --port N [--host ADDR] [--no-tailscale | --tailscale | --tailscale-https | --tailnet-only] [--foreground] [--headless] [--no-tray]\n       backplane-hub --render MODEL...\n       backplane-hub --harness-audit [--json] [--dump-dir DIR]\n       backplane-hub --dump-tray-icons DIR\n       backplane-hub --help | --version\n";

struct Args { window: Option<PathBuf>, home: PathBuf, port: u16, host: String, version: String, commit: String, tailscale: bool, https: bool }

/// (tailscale, https) from the flags: a hub on a copied log (BACKPLANE_COPY=1) runs neither (no `tailscale serve` on a copy), and
/// `--no-tailscale` turns https off with it.
fn tailnet_flags(no_tailscale: bool, https: bool, copy: bool) -> (bool, bool) { let on = !no_tailscale && !copy; (on, on && https) }

/// `--tailnet-only` (daily use from a phone): the hub listens on loopback and on this machine's Tailscale address, never on a public one, and gives phones
/// an HTTPS address from `tailscale serve`. It refuses a non-loopback `--host`, a copy of a log, and a missing `BACKPLANE_HTTPS_PORT` (the serve port must be chosen:
/// the default 443 may be another hub's). Err is the one line said before exit 2.
fn tailnet_only(host: &str, https_port: Option<&str>, copy: bool) -> std::result::Result<(), &'static str> {
    if copy { return Err("--tailnet-only is for a hub of your own, not a copy of a log") }
    if !matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]") { return Err("--tailnet-only: --host must be loopback; the tailnet address is bound separately, and nothing public is ever bound") }
    match https_port { Some(v) if net::listener::https_port_of(Some(v)).is_some() => Ok(()), _ => Err("--tailnet-only needs BACKPLANE_HTTPS_PORT, the port tailscale serve takes for HTTPS (a free one: 443 may be another hub's)") }
}

/// The commit this hub was built from: set when it was compiled (dev-build.sh, release.yml), so a check of it proves which build runs. The environment counts only for a build compiled without it (a plain `cargo build`).
fn commit_of(built: Option<&str>, env: Option<String>) -> String {
    built.filter(|s| !s.trim().is_empty()).map(|s| s.trim().to_string()).or_else(|| env.filter(|s| !s.trim().is_empty())).unwrap_or_else(|| "unknown".into())
}

fn parse() -> std::result::Result<Args, i32> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (mut home, mut port, mut host, mut window) = (None, None, "127.0.0.1".to_string(), None::<PathBuf>);
    let (mut no_tailscale, mut https, mut only) = (false, false, false);
    let (mut version, mut commit) = (crate::build_version::VERSION.to_string(), commit_of(option_env!("BACKPLANE_COMMIT"), std::env::var("BACKPLANE_COMMIT").ok()));
    let mut i = 0;
    while i < a.len() {
        let value = |i: usize| a.get(i + 1).cloned().ok_or_else(|| { eprint!("{USAGE}"); 2 });
        match a[i].as_str() {
            "--help" | "-h" => { print!("{USAGE}"); return Err(0) }
            "--version" => { println!("backplane-hub {}", crate::build_version::VERSION); return Err(0) }
            "--home" => { home = Some(PathBuf::from(value(i)?)); i += 1 }
            "--port" => { port = Some(value(i)?.parse::<u16>().map_err(|_| { eprint!("{USAGE}"); 2 })?); i += 1 }
            "--host" => { host = value(i)?; i += 1 }
            "--window-bin" => { window = Some(PathBuf::from(value(i)?)); i += 1 }
            "--version-string" => { version = value(i)?; i += 1 }
            "--commit" => { commit = value(i)?; i += 1 }
            "--no-tailscale" => { no_tailscale = true; https = false }
            "--tailscale" => no_tailscale = false,
            "--tailscale-https" => { no_tailscale = false; https = true }
            "--tailnet-only" => { no_tailscale = false; https = true; only = true }
            "--foreground" | "--headless" | "--no-tray" => {}
            _ => { eprint!("{USAGE}"); return Err(2) }
        }
        i += 1;
    }
    if only { if let Err(why) = tailnet_only(&host, std::env::var("BACKPLANE_HTTPS_PORT").ok().as_deref(), copy::on()) { eprintln!("{why}"); return Err(2) } }
    if window.is_none() { window = std::env::var("BACKPLANE_WINDOW_BIN").ok().filter(|p| !p.is_empty()).map(PathBuf::from); }
    // no default home or port: this binary must never land on a live hub's by accident
    match (home, port) { (Some(home), Some(port)) => Ok(Args { window, home, port, host, version, commit, tailscale: tailnet_flags(no_tailscale, https, copy::on()).0, https: tailnet_flags(no_tailscale, https, copy::on()).1 }), _ => { eprint!("{USAGE}"); Err(2) } }
}

/// One hub per home: an exclusive flock on <home>/hub.lock, which says "<pid> <port> flock". The lock is what counts: a disk that is full or read-only keeps the words out, never the hub.
fn take_lock(home: &std::path::Path, port: u16) -> Result<std::fs::File> {
    let path = home.join("hub.lock");
    let f = std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(&path)
        .or_else(|e| if e.raw_os_error() == Some(plat::errno::EROFS) { std::fs::File::open(&path) } else { Err(e) })?;
    if !plat::hub::lock(&f) {
        let said = std::fs::read_to_string(&path).unwrap_or_default();
        let mut it = said.split_whitespace();
        eprintln!("a hub already serves {} (pid {}, port {})", home.display(), it.next().unwrap_or("?"), it.next().unwrap_or("?"));
        std::process::exit(guard::EXIT_MACHINE);
    }
    use std::io::Write;
    let says = format!("{} {} flock\n", std::process::id(), port);
    // over the old words, then the length: cut first, the block would be anybody's on a full disk
    if let Err(e) = (&f).write_all(says.as_bytes()).and_then(|_| f.set_len(says.len() as u64)) { eprintln!("backplane-hub: {} does not name this hub: {e}", path.display()); }
    Ok(f)
}

fn ensure_token(home: &std::path::Path) -> Result<()> {
    let p = home.join("token");
    if !p.exists() {
        let mut b = [0u8; 24]; plat::fs::random(&mut b)?;
        use crate::plat::fs::OpenOptionsExt; use std::io::Write;
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p)?.write_all(hex::encode(b).as_bytes())?;
    }
    Ok(())
}

/// `backplane-hub --render MODEL...` (what the agent prompt tells agents to run): each model's standard views as PNGs beside it
///. Returns the exit code.
fn render_cli() -> i32 {
    let a: Vec<String> = std::env::args().skip(2).collect();
    let ms: Vec<&str> = a.iter().map(String::as_str).collect();
    let cwd = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_else(|_| "/".into());
    let tools = files::kicad::stepglb::machine(std::path::Path::new(&std::env::var("BACKPLANE_HOME").unwrap_or_default()));
    let r = files::kicad::render::run(&ms, &cwd, &tools);
    if !r.out.is_empty() { println!("{}", r.out) }
    r.code
}


/// Configure glibc malloc before spawning worker threads so large temporary buffers
/// (checkpoints, search index builds) return pages to the OS on drop and multi-threaded
/// workloads do not accumulate dozens of 64 MB per-thread arenas.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn tune_allocator() {
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 128 * 1024);
    }
}
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn tune_allocator() {}

/// The signals first, then the runtime: every thread takes the mask of the thread that makes it, and `#[tokio::main]` made tokio's workers
/// before main's first line, so a SIGCHLD the launcher had blocked (macOS's GCD thread in the desktop app, #1456) stayed blocked in all of them.
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--check-release-telemetry") {
        use settings::telemetry_send::{cfg, package_config_ok};
        if !cfg().is_some_and(|c| package_config_ok(c, build_version::VERSION)) {
            std::process::exit(1);
        }
        // Offline only. Match the actual compiled credentials against this run's
        // release secrets, even if a build cache restored a different valid key.
        if std::env::args().nth(2).as_deref() == Some("--match-release-env") {
            let c = cfg().unwrap();
            if std::env::var("TM_KID").as_deref() != Ok(c.kid.as_str())
                || std::env::var("TM_KEY").as_deref() != Ok(c.key.as_str()) {
                std::process::exit(1);
            }
            println!("{} matched {}", env!("BP_TELEMETRY_MARKER"), build_version::VERSION);
            return;
        }
        println!("{}", env!("BP_TELEMETRY_MARKER"));
        return;
    }
    tune_allocator();
    let inherited = plat::hub::reset_inherited_signals();
    // before the runtime: what it restricts itself to must hold for every thread it makes
    if std::env::args().nth(1).as_deref() == Some(prefold::FLAG) { let a: Vec<String> = std::env::args().skip(2).collect(); std::process::exit(prefold::main(&a)) }
    // Cap Tokio worker threads: the hub is I/O-bound, and spawning 32+ worker threads on high-core boxes
    // wastes thread stacks and allocator caches with no throughput gain.
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8));
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(target_os = "macos")]
    {
        if tray::cli_wants_tray(&raw_args) && tray::macos::has_gui_session() {
            tray::macos::run_main_thread(move || {
                hub_runtime(workers, handoff_wanted()).block_on(hub_main(inherited));
                tray::macos::shutdown_appkit();
            });
            return;
        }
    }
    let _ = raw_args;
    hub_runtime(workers, handoff_wanted()).block_on(hub_main(inherited))
}

/// The way back without a new build: `BACKPLANE_DRIVER_HANDOFF=off` leaves the handoff out (`hub_runtime`). Read once, at start.
fn handoff_wanted() -> bool { static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); *ON.get_or_init(|| handoff_from(std::env::var("BACKPLANE_DRIVER_HANDOFF").ok().as_deref())) }
fn handoff_from(v: Option<&str>) -> bool { v.map(str::trim) != Some("off") }
/// The start line in the log. release.yml looks for "driver handoff compiled in" in the program: only a build with the flag has those words, on or off.
#[cfg(tokio_unstable)]
fn handoff_line(on: bool) -> &'static str { if on { "driver handoff compiled in: on" } else { "driver handoff compiled in: off (BACKPLANE_DRIVER_HANDOFF)" } }
#[cfg(not(tokio_unstable))]
fn handoff_line(_: bool) -> &'static str { "no driver handoff: built without --cfg tokio_unstable" }

/// The hub's runtime. One worker at a time watches the sockets and timers. By default it keeps that watch while it runs the task it woke for, so one
/// blocking call froze every client for as long as it took, with the other workers idle. Eager handoff wakes another worker to take the watch first.
/// The switch is unstable tokio (`--cfg tokio_unstable`, set in `.cargo/config.toml`); without the flag, or without `handoff`, this is tokio's default.
/// A tokio that no longer has the call fails to compile here: drop the call, and the hub is as it was before it.
fn hub_runtime(workers: usize, handoff: bool) -> tokio::runtime::Runtime {
    let mut b = tokio::runtime::Builder::new_multi_thread();
    b.worker_threads(workers).enable_all();
    #[cfg(tokio_unstable)]
    if handoff { b.enable_eager_driver_handoff(); }
    #[cfg(not(tokio_unstable))]
    let _ = handoff;
    b.build().expect("the hub's runtime")
}

async fn hub_main(inherited: Option<String>) {
    plat::hub::raise_nofile();
    // Separate, instrumented Linux binary only. Never enable allocator
    // metering in the builds used for the RSS or latency gates.
    #[cfg(all(not(test), feature = "memory-bench", target_os = "linux", target_env = "gnu"))]
    if std::env::var_os("BP_TRACE_HEAP").is_some() {
        tokio::spawn(async {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                let rust = memory_meter::live();
                let info = unsafe { libc::mallinfo2() };
                eprintln!("HEAP rust={rust} arena={} in_use={} free={} mmapped={}",
                    info.arena, info.uordblks, info.fordblks, info.hblkhd);
            }
        });
    }
    if std::env::args().nth(1).as_deref() == Some("--agent-reaper") { std::process::exit(agents::proc::reaper_main()) }
    if std::env::args().nth(1).as_deref() == Some("--mcp-stdio") { std::process::exit(agents::mcp_stdio::main()) }
    // the OS sandbox's inner step (agents/sandbox/exec.rs): this program restricts itself and becomes the agent; before anything else of the hub runs
    if std::env::args().nth(1).as_deref() == Some(agents::sandbox::exec::FLAG) { let a: Vec<String> = std::env::args().skip(2).collect(); std::process::exit(agents::sandbox::exec::main(&a)) }
    if std::env::args().nth(1).as_deref() == Some("--mcp-run") { let a: Vec<String> = std::env::args().skip(2).collect(); std::process::exit(mcpx::run::main(&a)) }
    if std::env::args().nth(1).as_deref() == Some("--mcp-headers") { let a: Vec<String> = std::env::args().skip(2).collect(); std::process::exit(mcpx::run::headers_main(&a)) }
    if std::env::args().nth(1).as_deref() == Some("--render") { std::process::exit(render_cli()) }
    if std::env::args().nth(1).as_deref() == Some("--harness-audit") {
        let a: Vec<String> = std::env::args().skip(2).collect();
        let as_json = a.iter().any(|x| x == "--json");
        let dump_dir = a.windows(2).find(|w| w[0] == "--dump-dir").map(|w| PathBuf::from(&w[1]));
        std::process::exit(agents::harness_guide::run_audit(as_json, dump_dir.as_deref()).await);
    }
    #[cfg(feature = "dev-profile")] if std::env::args().nth(1).as_deref() == Some("dev-profile") { let a: Vec<String> = std::env::args().skip(2).collect(); std::process::exit(devprof::cli(&a)) }
    if std::env::args().nth(1).as_deref() == Some("--dump-tray-icons") { let d = std::env::args().nth(2).unwrap_or_default(); std::process::exit(tray::dump_icons_cli(&d)) }
    let args = match parse() { Ok(a) => a, Err(code) => std::process::exit(code) };
    if let Some(what) = inherited { eprintln!("backplane-hub: started with {what}: reset, so the hub sees its children end (#1456)"); }
    plat::hub::watch_reaping(Duration::from_secs(2));
    plat::hub::exit_on_signals(restarting::on_exit);
    if let Err(e) = run(args).await { eprintln!("backplane-hub: {e:#}"); std::process::exit(exit_code(&e)) }
}

/// A start that cannot go on: the machine's fault (nothing a build can do: the disk, the port) or not. The guard blames a build only for the second.
fn exit_code(e: &anyhow::Error) -> i32 {
    // Rolling back to a build that mistakes an unreadable marker, or an unreadable journal, for absence can lose history. (Lines that cannot be written back stop no start: journal.rs `Debt`.)
    if (e.is::<store::ArchiveAccess>() || e.is::<store::journal::JournalAccess>()) && e.is::<std::io::Error>() { return guard::EXIT_MACHINE }
    let machine = e.chain().any(|c| c.downcast_ref::<std::io::Error>().map_or(false, |io| matches!(io.raw_os_error(), Some(plat::errno::ENOSPC | plat::errno::EDQUOT | plat::errno::EROFS | plat::errno::EACCES | plat::errno::EADDRINUSE | plat::errno::EADDRNOTAVAIL | plat::errno::EMFILE | plat::errno::ENFILE | plat::errno::EIO))));
    if machine { guard::EXIT_MACHINE } else { 1 }
}

/// Create the hub home directory with non-group/world-writable permissions on Unix
/// so Debian/Ubuntu default `umask 002` does not leave `~/.backplane` or `~/.backplane/hub`
/// group-writable (0775).
fn ensure_hub_home_dir(home: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        if let Some(parent) = home.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::DirBuilder::new().recursive(true).mode(0o755).create(parent)?;
        }
        match std::fs::DirBuilder::new().mode(0o700).create(home) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && home.is_dir() => {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                // Only prepare a still-empty directory owned by this account.
                // Set permissions through the open handle, never a replacement path.
                let dir = std::fs::File::open(home)?;
                let meta = dir.metadata()?;
                if meta.uid() == crate::plat::effective_uid() && meta.mode() & 0o777 != 0o700
                    && std::fs::read_dir(home)?.next().is_none() {
                    dir.set_permissions(std::fs::Permissions::from_mode(0o700))?;
                }
                Ok(())
            },
            Err(e) => Err(e),
        }
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(home)
    }
}

async fn run(a: Args) -> Result<()> {
    startup::begin();
    // the safety gate, before the home is touched: a home that looks like a copy of a real hub's data needs BACKPLANE_COPY=1
    if let Err(why) = copy::gate(&a.home, copy::on()) { eprintln!("{why}"); std::process::exit(guard::EXIT_REFUSED); }
    if let Err(why) = copy::side_by_side_gate(copy::on(), copy::side_by_side_requested()) { eprintln!("{why}"); std::process::exit(guard::EXIT_REFUSED); }
    if copy::on() { eprintln!("{}", copy::NOTE); }
    ensure_hub_home_dir(&a.home)?;
    #[cfg(unix)]
    if let Some(warning) = settings::diagnostics::home_warning(&a.home) { eprintln!("backplane-hub: {warning}"); }
    plat::set_hub_home(&a.home);
    guard::begin(&a.home);
    eprintln!("backplane-hub: {}", handoff_line(handoff_wanted()));
    #[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64", not(feature = "memory-bench")))]
    { alloc::begin(); eprintln!("backplane-hub: heap {}", alloc::name()); }
    if guard::safe() { eprintln!("backplane-hub: SAFE MODE: agents, routines, bots and the policies do nothing by themselves"); }
    let _lock = take_lock(&a.home, a.port)?;
    copy::mark(&a.home);
    ensure_token(&a.home)?;
    // macOS: KiCad's documents folder under the hub's KiCad home, for every KiCad it starts (proc::KICAD_DOCUMENTS: no Documents prompt)
    if cfg!(target_os = "macos") {
        let d = a.home.join("kicad").join("documents");
        let _ = std::fs::create_dir_all(&d);
        let _ = proc::KICAD_DOCUMENTS.set(d);
    }
    // Python's bytecode caches for FreeCAD and everything else the hub starts, never inside an installed app (proc::PYCACHE)
    { let d = a.home.join("cache").join("pycache"); let _ = std::fs::create_dir_all(&d); let _ = proc::PYCACHE.set(d); }
    // macOS: and in FreeCAD's Python, which reads no PYTHON* variable but the user base (proc::PYUSERBASE)
    if cfg!(target_os = "macos") { let d = a.home.join("cache").join("pyuser"); if proc::write_userbase(&d).is_ok() { let _ = proc::PYUSERBASE.set(d); } }
    // the port first: a port that is taken must end the start before anything else happens (it used to be bound last, after every interrupted agent had been started again)
    let listen = format!("{}:{}", a.host, a.port);
    let l = TcpListener::bind(&listen).await.with_context(|| format!("bind {listen}"))?;
    guard::listening(&listen);
    startup::mark("listening");
    eprintln!("Backplane listening on http://{listen}");
    // what the listener gives connections to: the start until the hub can take them, then the hub
    let serving: Arc<std::sync::OnceLock<Arc<Hub>>> = Default::default();
    { let serving = serving.clone(); tokio::spawn(async move { loop {
        let (s, _) = match l.accept().await { Ok(x) => x, Err(e) => { eprintln!("backplane-hub: accept: {e}"); tokio::time::sleep(Duration::from_millis(200)).await; continue } }; // out of files, for one: the hub stays
        s.set_nodelay(true).ok();
        match serving.get().cloned() {
            // loopback peers are trusted; a tailnet listener (net lane) passes its whois verdict with serve_with
            Some(h) => { let trusted = s.peer_addr().map_or(false, |p| p.ip().is_loopback()); tokio::spawn(async move { let _ = serve_with(h, s, trusted).await; }); }
            None => { tokio::spawn(guard::answer_early(s)); }
        }
    } }); }
    let presenter: Arc<dyn presenter::Presenter> = Arc::new(present::NotPorted);
    let recent = present::screen::Recent::new();
    let presenter: Arc<dyn presenter::Presenter> = Arc::new(present::Routed::new(presenter, vec![Box::new(recent.clone())], &a.home, false));
    startup::mark("home ready");
    session::composer::mention::set_models(settings::models::all);
    session::composer::mention::set_models_value(settings::models::all_value);
    let hub = Hub::start(hub::Cfg { home: a.home.clone(), version: a.version, commit: a.commit, listen: listen.clone(), os: match std::env::consts::OS { "macos" => "darwin", o => o }.into(), arch: match std::env::consts::ARCH { "x86_64" => "x64", "aarch64" => "arm64", a => a }.into() }, presenter).await?;
    session::composer::mention::set_machines(vec![bots::mesh::local_row(&hub)]);
    startup::mark("hub started");
    prof_only! { devprof::start(&hub); }
    restarting::start(&hub).await;
    ckptrun::start(hub.clone());
    recent.bind(&hub);
    guard::start(&hub);
    status_api::start(&hub);
    session::start(&hub);
    present::fleet::install_rpcs(&hub);
    present::sections::begin_unread(&hub).await; // before the next line's mark
    present::fleet::prompts::grandfather_existing_pairs(&hub).await;
    startup::mark("session started");
    let starting = hub.start_gate.close(); // linked machines reach this hub from the next step on; opened when `starting` goes, however the start ends
    // pairing and the /auth routes, before the listener accepts (net lane)
    let _routes = net::start::start_full(&hub, &a.host, a.port, a.tailscale, a.https);
    startup::mark("net started");
    // each part below may panic or hang without taking the hub, the views or the restart route with it
    guard::step_now("files", || files::start(hub.clone()));
    startup::mark("files started");
    guard::step_now("settings", || settings::open(&hub.cfg.home));
    startup::mark("settings open started");
    guard::step_now("term", || term::start(hub.clone()));
    startup::mark("term started");
    // Start Enterprise before agents::Agents::start so disk-cached policy is loaded
    // synchronously and initial /v1/policy sync begins before agent recovery resumes turns.
    let _enterprise = enterprise::start(&hub); // Backplane Cloud / Enterprise sign-in, settings sync, /oauth/enterprise
    let (agents, late) = match { let h = hub.clone(); guard::step_or_late("agents", guard::step_budget(), async move { agents::Agents::start(h).await }).await } {
        guard::Step::Done(Ok(a)) => (Some(a), None),
        guard::Step::Done(Err(e)) => { guard::degraded("agents", &format!("{e:#}")); (None, None) }
        guard::Step::Failed => (None, None),
        guard::Step::Late(l) => (None, Some(l)),
    };
    hub.register_rpc(std::sync::Arc::new(agents::blender::runtime::Rpc));
    { let h = hub.clone(); tokio::spawn(async move { files::kicad::bloodroute::start(&h).await }); } // Labs: Bloodroute, built when its switch is on and this version has another pin
    fab::start(&hub); // fab profiles: fab.profile
    if let Some(ag) = &agents { agents_up(&hub, ag) }
    startup::mark("agents started");
    let bots = match &agents { Some(ag) => bots_up(&hub, ag).await, None => None };
    { let h = hub.clone(); guard::watch("model", move || { let h = h.clone(); Box::pin(async move { drop(h.model().await); }) }); }
    { let h = hub.clone(); guard::watch("writer", move || { let h = h.clone(); Box::pin(async move { let _ = h.ping_writer().await; }) }); }
    startup::mark("bots started");
    let _voice = voice::session::start(&hub); // bots.voice and /voice/in, before settings::start (which then leaves bots.voice alone)
    guard::step_now("settings-start", || settings::start(hub.clone(), agents));
    settings::models_probe::start(hub.clone()); // the agents' models: last time's at once, the CLIs asked after the window is up
    agents::prices::start(hub.clone()); // the models' API rates for agents that report no cost: OpenRouter's list as kept, read again once a day
    settings::provider_usage::start(hub.clone()); // Antigravity's, Grok's, Muse's and Oh My Pi's remaining usage, read by their own CLIs every 5 minutes (#1337)
    startup::mark("settings start started");
    guard::step_now("commands", || commands::start(hub.clone()));
    let _import = import014::start(&hub); // finds a 0.14 home and offers it in setup; reads nothing more until asked
    startup::mark("commands started");
    if let Some(w) = &a.window { let _ = hub.window_bin.set(w.clone()); }
    // the policies (autosettle, alerts, told, summaries, liveness, star nudge...): keep the Arc, the view lane reads it. Safe mode runs them passive
    let passive = if guard::safe() { Some(true) } else { copy::passive_from(copy::person_turn_allowed()) };
    let _policies = statehost::start_with(hub.clone(), passive);
    present::reflabel::start(&hub);
    if let Some(b) = &bots { let p = _policies.clone(); b.set_star(std::sync::Arc::new(move |msg: &str, now: u64| p.star_prompt(msg, now))); } // the star nudge counts a person's bots.say / bots.post
    let (events, torn) = (hub.store.len(), hub.store.torn_bytes);
    eprintln!("presenter: {}; events: {}; torn tail bytes: {}", hub.presenter.name(), events, torn);
    // the agents' start ran out of time and is still going: the hub serves meanwhile, and what hangs on the agents follows when they are there, as above
    if let Some(l) = late {
        let (h, p) = (hub.clone(), _policies.clone());
        l.end(move |r| async move {
            let _starting = starting; // (until the agents and the bots are there)
            let ag = match r { Ok(a) => a, Err(e) => { guard::degraded("agents", &format!("{e:#}")); return false } };
            agents_up(&h, &ag);
            settings::with_agents(&h, &ag);
            if let Some(b) = bots_up(&h, &ag).await {
                b.set_star(std::sync::Arc::new(move |msg: &str, now: u64| p.star_prompt(msg, now)));
                if events > 0 { b.restarted(guard::carry_wait().max(guard::WAKE_HOLD_S), guard::last_why(&h.cfg.home)); }
            }
            true
        });
    } else { drop(starting) }
    let _ = serving.set(hub.clone());
    tray::start(hub.clone());
    #[cfg(all(test, unix))]
    net::listener::webingress::start_fixture_proxy(&hub)?;
    guard::ready();
    ckpt::trim_heap();
    startup::mark("serving");
    prefold::check_taken(&hub.cfg.home);
    // Periodically return freed heap pages to the OS after post-startup background tasks (feed, probes, checkpoints).
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    tokio::spawn(async {
        for delay in [2, 6, 15] {
            tokio::time::sleep(Duration::from_secs(delay)).await;
            ckpt::trim_heap();
        }
        let mut iv = tokio::time::interval(Duration::from_secs(60));
        iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        iv.tick().await;
        loop { iv.tick().await; ckpt::trim_heap(); }
    });
    // a log that already had a life is a restart: the uberbot is told, once this start has held
    if events > 0 { if let Some(b) = &bots { b.restarted(guard::carry_wait().max(guard::WAKE_HOLD_S), guard::last_why(&hub.cfg.home)); } }
    std::future::pending::<()>().await;
    Ok(())
}

/// What the hub's parts give the agents, and take from them, once `Agents::start` is through: in the start, or after it when that start was late.
fn agents_up(hub: &std::sync::Arc<Hub>, ag: &std::sync::Arc<agents::Agents>) {
    restarting::register_agents(ag);
    settings::order::resume(ag.clone()); // Od.resume: follow every order not yet delivered (a copy follows none)
    files::tools::register(hub, ag);
    files::share::register(hub, ag);
    files::openlink::register(hub, ag); // link_open: one link for the person, now
    solidcraft::mechtab::register(ag); // mech_tab: what the Mechanical tab lists and shows
    // SolidCraft's MCP tools for agents, through the harness (agents/solidcad.rs): the managed program, bridged to the pane's SolidCraft when one runs
    agents::solidcad::register(hub, ag, agents::solidcad::Seam { cli: Box::new(solidcraft::runtime::cli_path), control: Box::new(|root| solidcraft::embed::control(root).map(|c| (c.port, c.token))) });
    fab::tools(hub, ag); // the agents' fab_profile
    review::start(hub, Some(ag)); // the design review: design_review, its runs on save
    plan::start(hub, Some(ag)); // the routing floorplanner: plan_* tools, plan.approve (the person's)
    files::kicad::bomedit::set_agents(ag); // the BOM panel's edits hold the schematic's named lock
    let _mcp = mcpx::svc::start(hub, ag, std::path::PathBuf::from(&ag.host.user_home)); // Settings > MCP: the servers every agent gets, the mcp_ tools, mcp.page
    let _skills = skillx::svc::start(hub, ag, std::path::PathBuf::from(&ag.host.user_home)); // Settings > Skills: custom skills registry, skill_ tools, skill.page
    let a2 = ag.clone(); guard::watch("agents", move || { let a = a2.clone(); Box::pin(async move { drop(a.world().await); }) });
    let a3 = ag.clone(); guard::watch("work_lock", move || { let a = a3.clone(); Box::pin(async move { drop(a.work_lock.lock().await); }) });
}
/// The bots, and what needs both them and the agents.
async fn bots_up(hub: &std::sync::Arc<Hub>, ag: &std::sync::Arc<agents::Agents>) -> Option<std::sync::Arc<bots::Bots>> {
    let bots = { let (h, ag) = (hub.clone(), ag.clone()); guard::step("bots", guard::step_budget(), async move { bots::start(h, ag).await }).await };
    if let Some(b) = &bots {
        let b2 = b.clone(); guard::watch("bots", move || { let b = b2.clone(); Box::pin(async move { drop(b.world_read().await); }) });
        push::start(hub, b.clone()); // phone push: the uberbot's gate (none without bots)
    }
    google::start(hub, ag, bots.clone()); // Gmail and Calendar for bots: the sign-in, the tools, /oauth/google
    bots
}

#[cfg(test)]
mod tests {
    #[test] fn tailnet_only_binds_nothing_public_and_picks_its_serve_port() {
        use super::tailnet_only as t;
        assert_eq!(t("127.0.0.1", Some("8451"), false), Ok(()));
        assert_eq!(t("localhost", Some("8451"), false), Ok(()));
        for h in ["0.0.0.0", "::", "192.168.1.5", "100.64.84.41", ""] { assert!(t(h, Some("8451"), false).unwrap_err().contains("loopback"), "{h:?}") }
        for p in [None, Some(""), Some("0"), Some("x")] { assert!(t("127.0.0.1", p, false).unwrap_err().contains("BACKPLANE_HTTPS_PORT"), "{p:?}") }
        assert!(t("127.0.0.1", Some("8451"), true).unwrap_err().contains("copy"));
    }
    #[test] fn tailnet_flags_follow_the_flags_and_a_copy_runs_neither() {
        use super::tailnet_flags as f;
        assert_eq!(f(false, false, false), (true, false), "default: tailscale on, no https");
        assert_eq!(f(false, true, false), (true, true), "--tailscale-https");
        assert_eq!(f(true, true, false), (false, false), "--no-tailscale turns https off with it");
        assert_eq!(f(false, false, true), (false, false), "a copy: no tailscale");
        assert_eq!(f(false, true, true), (false, false), "a copy: no `tailscale serve` either");
    }
    
}

#[cfg(test)]
mod runtime_tests {
    use std::io::{Read, Write};
    use std::sync::{atomic::{AtomicU32, Ordering::SeqCst}, mpsc, Arc};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test] fn this_build_has_the_driver_handoff() {
        assert!(cfg!(tokio_unstable), "built without `--cfg tokio_unstable`, which native/host/.cargo/config.toml sets. Cargo reads that file only when it runs in native/host \
            (not for `--manifest-path native/host/Cargo.toml` from another folder: cd there), and a RUSTFLAGS in the environment replaces it (add the flag to it)");
    }
    #[test] fn only_off_leaves_the_handoff_out() {
        for v in [None, Some(""), Some("on"), Some("1")] { assert!(super::handoff_from(v), "{v:?}") }
        for v in ["off", " off\n"] { assert!(!super::handoff_from(Some(v)), "{v:?}") }
    }

    /// One worker is blocked by the task its timer woke. A timer and a socket of the same runtime must be served before that block ends: the blocked
    /// task itself looks, so the measure is the block and not a clock. Most rounds of five, for a machine too busy to run a thread for 300 ms.
    #[test] fn a_blocked_worker_leaves_sockets_and_timers_running() {
        let rt = super::hub_runtime(2, true);
        let l = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let mut c = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        rt.spawn(async move { let (mut s, _) = l.accept().await.unwrap(); let mut b = [0u8; 1]; while s.read_exact(&mut b).await.is_ok() { s.write_all(&b).await.unwrap(); } });
        c.write_all(b"x").unwrap(); c.read_exact(&mut [0u8; 1]).unwrap();
        let (mut timers, mut sockets) = (0, 0);
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(50)); // every worker asleep again
            let (timer, socket) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
            let (blocked, on_block) = mpsc::channel(); let (over, on_over) = mpsc::channel();
            let t = timer.clone(); rt.spawn(async move { tokio::time::sleep(Duration::from_millis(120)).await; t.store(1, SeqCst) });
            let (t, s) = (timer.clone(), socket.clone());
            rt.spawn(async move {
                tokio::time::sleep(Duration::from_millis(40)).await;
                blocked.send(()).unwrap(); std::thread::sleep(Duration::from_millis(300));
                over.send((t.load(SeqCst), s.load(SeqCst))).unwrap();
            });
            on_block.recv().unwrap();
            c.write_all(b"x").unwrap(); c.read_exact(&mut [0u8; 1]).unwrap(); socket.store(1, SeqCst);
            let (t, s) = on_over.recv().unwrap(); timers += t; sockets += s;
        }
        assert!(timers >= 3 && sockets >= 3, "during a 300 ms block, of 5 rounds a timer was served in {timers} and a socket in {sockets}");
    }
}

#[cfg(test)]
mod reconnect_tests {
    use super::*;
    use tokio_tungstenite::connect_async;

    type Items = Arc<std::sync::Mutex<Vec<Value>>>;
    struct Probe { items: Items, log_since: Arc<std::sync::Mutex<Option<u64>>>, lives: Arc<std::sync::Mutex<usize>>, task: tokio::task::JoinHandle<()> }

    async fn join(port: u16, since: Option<(usize, String)>) -> Probe {
        let q = since.map(|(s, o)| format!("&since={s}&origin={o}")).unwrap_or_default();
        let (ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?token=tok{q}")).await.unwrap();
        let items: Items = Default::default(); let log_since: Arc<std::sync::Mutex<Option<u64>>> = Default::default(); let lives: Arc<std::sync::Mutex<usize>> = Default::default();
        let (i2, l2, v2) = (items.clone(), log_since.clone(), lives.clone());
        let task = tokio::spawn(async move {
            let (_tx, mut rx) = ws.split();
            while let Some(Ok(m)) = rx.next().await {
                let Message::Binary(b) = m else { continue };
                let v = cbor::decode(&b).unwrap();
                match v["t"].as_str().unwrap_or("") {
                    // only log lines count towards `since`; a `live` frame is a snapshot of streaming text
                    "log" => { *l2.lock().unwrap() = v["since"].as_u64(); i2.lock().unwrap().extend(v["items"].as_array().unwrap().iter().cloned()) }
                    "changes" => i2.lock().unwrap().extend(v["items"].as_array().unwrap().iter().cloned()),
                    "live" => *v2.lock().unwrap() += v["items"].as_array().map_or(0, Vec::len),
                    _ => {}
                }
            }
        });
        Probe { items, log_since, lives, task }
    }
    fn norm(v: &Value) -> String { let mut v = v.clone(); if let Some(k) = v["key"].as_str() { if k.starts_with("fallback.input.") || k.starts_with("launch.input.") { v["value"] = json!(""); } } v.to_string() }

    /// Wait until `f` holds (events, not a clock: the 20 s only bounds a hang), so a loaded runner makes the test slower, not wrong.
    async fn settle(f: impl Fn() -> bool) { for _ in 0..2000 { if f() { return } tokio::time::sleep(Duration::from_millis(10)).await } panic!("never settled") }
    // The JS hub's "dropped link" experiment (RESULTS.md, 20 streaming agents): the reference stream against
    // first + resume(since = items held, origin). Nothing may be missing or repeated, in order.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn reconnect_loses_nothing_under_streaming_load() {
        let dir = crate::plat::tmp::dir("reconnect");
        std::fs::write(dir.join("token"), "tok").unwrap();
        let mut log = String::from("{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"p\",\"root\":\"/x\",\"at\":1}\n");
        for t in 0..20 { log.push_str(&format!("{{\"$\":\"ThreadCreated\",\"id\":\"t{t}\",\"project\":\"p1\",\"title\":\"T{t}\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}}\n")); }
        std::fs::write(dir.join("events.jsonl"), log).unwrap();
        let cfg = hub::Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(presenter::Canned { reply: json!({}) })).await.unwrap();
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
        { let hub = hub.clone(); tokio::spawn(async move { loop { let (s, _) = l.accept().await.unwrap(); let h = hub.clone(); tokio::spawn(async move { let _ = serve(h, s).await; }); } }); }

        let reference = join(port, None).await;
        // 20 streaming agents: live text, then the committed events (a message, a setting whose value the wire blanks)
        let writers: Vec<_> = (0..20).map(|t| { let hub = hub.clone(); tokio::spawn(async move {
            for i in 0..60 {
                hub.live_delta(&format!("t{t}"), "streaming ").await.unwrap();
                hub.commit_many(&[json!({"$":"MessagePosted","thread":format!("t{t}"),"msg":format!("m{t}-{i}"),"role":"assistant","text":"x","at":2}),
                                  json!({"$":"SettingSet","key":format!("fallback.input.t{t}"),"value":format!("long input {i}"),"at":2})]).await.unwrap();
                if i % 7 == 0 { hub.live_end(&format!("t{t}")).await.unwrap(); }
                tokio::time::sleep(Duration::from_millis(1 + (t as u64 % 3))).await;
            } }) }).collect();
        hub.live_delta("tx", "a reply still streaming when the client joins").await.unwrap(); // a live item that is not a log line
        tokio::time::sleep(Duration::from_millis(150)).await;
        let first = join(port, None).await;
        settle(|| !first.items.lock().unwrap().is_empty() && *first.lives.lock().unwrap() > 0).await;   // the join has been sent the log and a live frame
        let held = first.items.lock().unwrap().len();
        let live_seen = *first.lives.lock().unwrap();
        first.task.abort();                                   // the link drops
        tokio::time::sleep(Duration::from_millis(200)).await;
        let resume = join(port, Some((held, wire::origin(&hub)))).await;
        for w in writers { w.await.unwrap(); }
        let total = hub.store.len();
        settle(|| reference.items.lock().unwrap().len() >= total && held + resume.items.lock().unwrap().len() >= total).await;
        assert_eq!(*resume.log_since.lock().unwrap(), Some(held as u64), "the hub honours since for its own origin");
        let r: Vec<String> = reference.items.lock().unwrap().iter().map(norm).collect();
        let mut joined: Vec<String> = first.items.lock().unwrap().iter().take(held).map(norm).collect();
        joined.extend(resume.items.lock().unwrap().iter().map(norm));
        assert_eq!(r.len(), total, "the reference saw every log line once");
        assert_eq!(joined.len(), total, "first + resume hold every log line once (held {held}, live items seen {live_seen})");
        assert_eq!(joined, r, "same items, same order");
        reference.task.abort(); resume.task.abort();
        // and a client with another origin is sent the whole log, not a wrong suffix
        let other = join(port, Some((held, "not-this-log".into()))).await; settle(|| other.items.lock().unwrap().len() >= total).await;
        assert_eq!(*other.log_since.lock().unwrap(), Some(0)); assert_eq!(other.items.lock().unwrap().len(), total); other.task.abort();
        assert!(live_seen > 0, "the join happened while agents were streaming: the live frame carried items that are not log lines");
    }
}

#[cfg(test)]
mod auth_wire_tests {
    use super::*;
    use crate::api::{AuthOutcome, AuthRoute, Fut, HttpHandler, HttpReply, Pairing};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
    use tokio_tungstenite::connect_async;

    const ROOT: &str = "roottoken"; const DEV: &str = "0123456789abcdef0123456789abcdef";
    // net's Registry in miniature: pairing.js resolve answers the credential that holds, the hub token for an empty or unknown one
    struct Reg { revoked: AtomicBool, last: AtomicU64 }
    impl Pairing for Reg {
        fn holds(&self, t: &str) -> bool { t == ROOT || (t == DEV && !self.revoked.load(SeqCst)) }
        fn resolve(&self, t: &str, client: u64, _r: &str) -> String { if t == DEV && !self.revoked.load(SeqCst) { self.last.store(client, SeqCst); t.into() } else { ROOT.into() } }
        fn active(&self, _c: u64) -> bool { !self.revoked.load(SeqCst) }
        fn forget(&self, _c: u64) {}
    }
    struct NoRoutes; impl AuthRoute for NoRoutes { fn handle(&self, _r: &Req, _c: u64) -> Option<AuthOutcome> { None } }
    struct Probe(bool);
    impl HttpHandler for Probe {
        fn routes(&self) -> &'static [&'static str] { if self.0 { &["/open"] } else { &["/closed"] } }
        fn own_auth(&self) -> bool { self.0 }
        fn call<'a>(&'a self, _h: &'a Arc<Hub>, _r: &'a Req) -> Fut<'a, HttpReply> { { let n = _r.body.len(); let p = _r.peer.is_some(); Box::pin(async move { HttpReply::text("200 OK", &format!("ran {n} peer={p}")) }) } }
    }
    async fn up(name: &str) -> (hub::TestHub, u16, Arc<Reg>) {
        let dir = crate::plat::tmp::dir(&format!("authwire-{name}"));
        std::fs::write(dir.join("token"), ROOT).unwrap();
        std::fs::write(dir.join("events.jsonl"), "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"p\",\"root\":\"/x\",\"at\":1}\n").unwrap();
        let cfg = hub::Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(presenter::Canned { reply: json!({"remoteReady":false,"cmds":[],"session":{}}) })).await.unwrap();
        let reg = Arc::new(Reg { revoked: AtomicBool::new(false), last: AtomicU64::new(0) });
        hub.set_pairing(reg.clone(), Arc::new(NoRoutes));
        hub.register_http(Arc::new(Probe(false))); hub.register_http(Arc::new(Probe(true)));
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
        { let hub = hub.clone(); tokio::spawn(async move { loop { let (s, _) = l.accept().await.unwrap(); let h = hub.clone(); tokio::spawn(async move { let _ = serve(h, s).await; }); } }); }
        (hub::TestHub { hub, _tmp: dir }, port, reg)
    }
    async fn post(port: u16, path: &str, head: &str, body: &[u8]) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(format!("POST {path} HTTP/1.1\r\nHost: x\r\n{head}Connection: close\r\n\r\n").as_bytes()).await.unwrap(); s.write_all(body).await.unwrap();
        let mut out = Vec::new(); let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out)).await; String::from_utf8_lossy(&out).into_owned()
    }
    // bodies: only for POSTs to routes that decide for themselves; Content-Length only, capped; the peer address reaches the handler
    #[tokio::test] async fn a_body_is_read_for_own_auth_posts_only_with_a_length_and_under_the_cap() {
        let (_hub, port, _reg) = up("body").await;
        assert!(post(port, "/open", "Content-Length: 5\r\n", b"hello").await.ends_with("ran 5 peer=true"), "body and peer reach the handler");
        assert!(post(port, "/open", "", b"").await.ends_with("ran 0 peer=true"), "no Content-Length and no Transfer-Encoding is an empty body");
        assert!(post(port, "/open", "Transfer-Encoding: chunked\r\n", b"0\r\n\r\n").await.starts_with("HTTP/1.1 411"), "chunked");
        assert!(post(port, "/open", &format!("Content-Length: {}\r\n", (1 << 20) + 1), b"").await.starts_with("HTTP/1.1 413"), "over the cap");
        assert!(post(port, "/closed", "Content-Length: 5\r\n", b"hello").await.starts_with("HTTP/1.1 401"), "a handler that does not opt out gets no body and no credential-free answer");
    }

    struct Up(&'static str);
    impl HttpHandler for Up {
        fn routes(&self) -> &'static [&'static str] { &["/upload"] }
        fn takes_body(&self) -> bool { true }
        fn call<'a>(&'a self, _h: &'a Arc<Hub>, _r: &'a Req) -> Fut<'a, HttpReply> { Box::pin(async { HttpReply::text("200 OK", "get") }) }
        fn call_body<'a>(&'a self, _h: &'a Arc<Hub>, _r: &'a Req, mut body: crate::api::Body<'a>) -> Fut<'a, HttpReply> {
            Box::pin(async move { body.proceed().await.ok(); let mut got = Vec::new(); tokio::io::AsyncReadExt::read_to_end(&mut body, &mut got).await.ok();
                HttpReply::text("200 OK", &format!("got {} of {} ({})", got.len(), body.len, self.0)) })
        }
    }
    // streaming uploads: credential first, length required, exactly Content-Length bytes, 100-continue answered
    #[tokio::test] async fn a_streaming_upload_needs_the_credential_a_length_and_reads_no_more_than_it() {
        let (hub, port, _reg) = up("stream").await; hub.register_http(Arc::new(Up("x")));
        let send = |head: String, body: Vec<u8>| async move { let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            s.write_all(format!("POST /upload HTTP/1.1\r\nHost: x\r\n{head}Connection: close\r\n\r\n").as_bytes()).await.unwrap(); s.write_all(&body).await.unwrap();
            let mut out = Vec::new(); let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out)).await; String::from_utf8_lossy(&out).into_owned() };
        assert!(send("Content-Length: 4\r\n".into(), b"abcd".to_vec()).await.starts_with("HTTP/1.1 401"), "no credential");
        let auth = format!("Authorization: Bearer {ROOT}\r\n");
        assert!(send(format!("{auth}Content-Length: 5\r\n"), b"hello".to_vec()).await.ends_with("got 5 of 5 (x)"));
        assert!(send(format!("{auth}Content-Length: 3\r\n"), b"hello".to_vec()).await.ends_with("got 3 of 3 (x)"), "no more than Content-Length is read");
        assert!(send(auth.clone(), vec![]).await.starts_with("HTTP/1.1 411"), "no length");
        let r = send(format!("{auth}Content-Length: 2\r\nExpect: 100-continue\r\n"), b"hi".to_vec()).await;
        assert!(r.starts_with("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200"), "{r}");
    }

    async fn get(port: u16, path: &str, auth: Option<&str>) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let a = auth.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n{a}Connection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut out = Vec::new(); s.read_to_end(&mut out).await.unwrap(); String::from_utf8_lossy(&out).into_owned()
    }

    // files/share.rs over the real listener: a project's file to a held credential only, streamed and ranged; a share by its token alone, until revoked
    #[tokio::test] async fn project_files_stream_to_paired_clients_and_shares_open_by_their_token() {
        let top = crate::plat::tmp::canonical("authwire-files"); let (dir, proj) = (top.join("home"), top.join("proj")); std::fs::create_dir_all(proj.join("mfg")).unwrap(); std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("token"), ROOT).unwrap();
        std::fs::write(dir.join("events.jsonl"), format!("{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"p\",\"root\":{:?},\"at\":1}}\n", proj.to_string_lossy())).unwrap();
        let data: Vec<u8> = (0..(5u32 << 20)).map(|i| (i % 253) as u8).collect(); std::fs::write(proj.join("mfg/gerbers.zip"), &data).unwrap();
        std::fs::write(proj.join(".env"), b"KEY=1").unwrap(); std::fs::write(top.join("outside.zip"), b"no").unwrap();
        let cfg = hub::Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:1".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(presenter::Canned { reply: json!({"remoteReady":false,"cmds":[],"session":{}}) })).await.unwrap();
        let reg = Arc::new(Reg { revoked: AtomicBool::new(false), last: AtomicU64::new(0) }); hub.set_pairing(reg.clone(), Arc::new(NoRoutes));
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
        { let hub = hub.clone(); tokio::spawn(async move { loop { let (s, _) = l.accept().await.unwrap(); let h = hub.clone(); tokio::spawn(async move { let _ = serve(h, s).await; }); } }); }
        let raw = |path: String, head: String| async move { let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n{head}Connection: close\r\n\r\n").as_bytes()).await.unwrap();
            let mut out = Vec::new(); s.read_to_end(&mut out).await.unwrap(); let i = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            (String::from_utf8_lossy(&out[..i]).into_owned(), out[i + 4..].to_vec()) };
        let enc = |p: &std::path::Path| p.to_string_lossy().replace('/', "%2F");
        let zip = format!("/file?path={}", enc(&proj.join("mfg/gerbers.zip")));
        let (h, _) = raw(zip.clone(), String::new()).await;
        assert!(h.starts_with("HTTP/1.1 401") && h.contains("sandbox") && h.contains("Cross-Origin-Resource-Policy: same-origin") && h.contains("Referrer-Policy: no-referrer") && h.contains("nosniff"), "no credential: a 401 with the file routes' guards: {h}");
        let dev = format!("Authorization: Bearer {DEV}\r\n");
        let (h, b) = raw(zip.clone(), dev.clone()).await; assert!(h.starts_with("HTTP/1.1 200") && b == data, "{h}");
        let tag = h.lines().find_map(|l| l.strip_prefix("ETag: ")).unwrap().to_string();
        let (h, b) = raw(zip.clone(), format!("{dev}Range: bytes=3000000-\r\nIf-Range: {tag}\r\n")).await; assert!(h.starts_with("HTTP/1.1 206") && b == data[3000000..], "a download resumes: {h}");
        assert!(raw(format!("/file?path={}", enc(&proj.join(".env"))), dev.clone()).await.0.starts_with("HTTP/1.1 403"), "a secret");
        assert!(raw(format!("/file?path={}", enc(&top.join("outside.zip"))), dev.clone()).await.0.starts_with("HTTP/1.1 403"), "outside every project");
        assert!(raw(format!("/file?path={}", enc(&proj.join("none.zip"))), dev.clone()).await.0.starts_with("HTTP/1.1 404"));
        let made = crate::files::share::create(&hub, "t1", &json!({"path": proj.join("mfg/gerbers.zip").to_string_lossy(), "expires": "1h"})).await.unwrap();
        let link = made["link"].as_str().unwrap().to_string();
        let (h, b) = raw(link.clone(), String::new()).await; assert!(h.starts_with("HTTP/1.1 200") && b == data, "a share needs no other credential: {h}");
        assert!(raw(format!("/s/{}/x", "0".repeat(48)), String::new()).await.0.starts_with("HTTP/1.1 404"), "an unknown token");
        assert!(crate::files::share::create(&hub, "t1", &json!({"path": proj.join(".env").to_string_lossy()})).await.is_err(), "no share of a secret");
        crate::files::share::sweep(&hub, made["id"].as_str()).await.unwrap();
        assert!(raw(link, String::new()).await.0.starts_with("HTTP/1.1 404"), "revoked");
        reg.revoked.store(true, SeqCst);
        assert!(raw(zip, dev).await.0.starts_with("HTTP/1.1 401"), "a revoked device");
        drop(hub);
    }
    // default-deny: a handler that does not opt out is refused without a credential; only an explicit own_auth skips the check
    #[tokio::test] async fn a_handler_without_own_auth_answers_401_with_no_credential() {
        let (_hub, port, _reg) = up("deny").await;
        assert!(get(port, "/closed", None).await.starts_with("HTTP/1.1 401"), "no credential");
        assert!(get(port, "/closed", Some("wrong")).await.starts_with("HTTP/1.1 401"), "a wrong one");
        assert!(get(port, "/closed", Some("0123456789abcdef0123456789abcdee")).await.starts_with("HTTP/1.1 401"), "a well-formed one nobody holds");
        assert!(get(port, "/closed", Some(DEV)).await.starts_with("HTTP/1.1 200"), "a held device credential");
        assert!(get(port, "/closed", Some(ROOT)).await.starts_with("HTTP/1.1 200"), "the hub token");
        assert!(get(port, "/open", None).await.starts_with("HTTP/1.1 200"), "the opt-out route takes its own decision");
        assert!(get(port, "/nope", None).await.starts_with("HTTP/1.1 404"));
    }
    #[tokio::test] async fn admit_refuses_an_empty_an_unknown_and_a_revoked_token() {
        let (hub, _port, reg) = up("admit").await;
        assert!(hub.admit(7, DEV), "a held device");
        assert!(hub.admit(8, ROOT), "the hub token resolves to itself");
        assert!(!hub.admit(9, ""), "empty resolves to the hub token but is not it");
        assert!(!hub.admit(10, "0123456789abcdef0123456789abcdee"), "unknown");
        reg.revoked.store(true, SeqCst);
        assert!(!hub.admit(11, DEV), "revoked");
    }
    // Out::Close ends the socket: a revoke returns client ids and the hub closes those streams
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn out_close_ends_a_live_stream_and_a_revoke_during_connect_is_not_missed() {
        let (hub, port, reg) = up("close").await;
        let (mut ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?view=1&mobile=1&enc=cbor&token={DEV}")).await.unwrap();
        let first = tokio::time::timeout(Duration::from_secs(3), ws.next()).await.expect("greeting in time");
        assert!(matches!(first, Some(Ok(Message::Binary(_)))), "the greeting");
        let client = reg.last.load(SeqCst); assert!(client != 0, "the connection was resolved for its device");
        assert!(hub.is_attached(client), "attached before anything was published");
        hub.close_clients(&[client]);
        let end = tokio::time::timeout(Duration::from_secs(3), async { loop { match ws.next().await { None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break, _ => {} } } }).await;
        assert!(end.is_ok(), "the stream ended after Out::Close");
        // a connection whose device is revoked before it is admitted never gets a greeting
        reg.revoked.store(true, SeqCst);
        let r = connect_async(format!("ws://127.0.0.1:{port}/ws?view=1&mobile=1&enc=cbor&token={DEV}")).await;
        assert!(r.is_err(), "a revoked credential is refused at the upgrade (Auth::allowed)");
    }
}

#[cfg(test)]
mod wire_private_tests {
    use super::*;
    use tokio_tungstenite::connect_async;
    // join and live: a stored or new token, input and ride value never appears in a frame a client receives
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_stored_token_input_and_ride_value_never_reach_a_client_join_or_live() {
        let dir = crate::plat::tmp::dir("wirepriv");
        std::fs::write(dir.join("token"), "tok").unwrap();
        let log = [r#"{"$":"ProjectCreated","id":"p1","title":"p","root":"/x","at":1}"#,
            r#"{"$":"DeviceRegistered","id":"d1","token":"STORED-PUSH-TOKEN-1","platform":"ios","bundle":"dev.backplane.mobile","name":"Phone","at":2}"#,
            r#"{"$":"SettingSet","key":"launch.input.t1","value":"STORED-INPUT-SECRET","at":3}"#,
            r#"{"$":"SettingSet","key":"ride.t1","value":"STORED-RIDE-MAIL","at":4}"#].join("\n") + "\n";
        std::fs::write(dir.join("events.jsonl"), log).unwrap();
        let cfg = hub::Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(presenter::Canned { reply: json!({}) })).await.unwrap();
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
        { let hub = hub.clone(); tokio::spawn(async move { loop { let (s, _) = l.accept().await.unwrap(); let h = hub.clone(); tokio::spawn(async move { let _ = serve(h, s).await; }); } }); }
        let (ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?token=tok")).await.unwrap();
        let (_tx, mut rx) = ws.split();
        let frames: Arc<std::sync::Mutex<Vec<String>>> = Default::default(); let f2 = frames.clone();
        let task = tokio::spawn(async move { while let Some(Ok(Message::Binary(b))) = rx.next().await { f2.lock().unwrap().push(cbor::decode(&b).unwrap().to_string()); } });
        tokio::time::sleep(Duration::from_millis(300)).await;
        hub.commit_many(&[json!({"$":"DeviceRegistered","id":"d2","token":"LIVE-PUSH-TOKEN-2","platform":"android","bundle":"b","name":"x","at":9}),
            json!({"$":"DeviceDropped","id":"d2","token":"LIVE-PUSH-TOKEN-2","at":10}),
            json!({"$":"SettingSet","key":"fallback.input.t1","value":"LIVE-INPUT-SECRET","at":11}),
            json!({"$":"SettingSet","key":"ride.t2","value":"LIVE-RIDE-MAIL","at":12})]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        task.abort();
        let all = frames.lock().unwrap().join("\n");
        assert!(all.contains("ProjectCreated") && all.contains("DeviceRegistered"), "the frames carried the log (join) and the live batch");
        for s in ["STORED-PUSH-TOKEN-1", "STORED-INPUT-SECRET", "STORED-RIDE-MAIL", "LIVE-PUSH-TOKEN-2", "LIVE-INPUT-SECRET", "LIVE-RIDE-MAIL", "dev.backplane.mobile", "android"] {
            assert!(!all.contains(s), "a frame holds {s}");
        }
    }
    #[cfg(unix)] #[test] fn ensure_hub_home_dir_creates_non_group_writable_dirs() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = crate::plat::tmp::dir("hub-home-mode");
        let bp = scratch.join(".backplane");
        let home = bp.join("hub");
        ensure_hub_home_dir(&home).unwrap();
        assert_eq!(std::fs::metadata(&bp).unwrap().permissions().mode() & 0o022, 0);
        assert_eq!(std::fs::metadata(&home).unwrap().permissions().mode() & 0o777, 0o700);
        // Re-running on an existing directory succeeds idempotently.
        ensure_hub_home_dir(&home).unwrap();
    }
}

// the memory benches count through a global allocator of their own
#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64", not(feature = "memory-bench")))]
mod alloc;
#[cfg(all(feature = "memory-bench", target_os = "linux"))]
#[path = "../../memory_meter.rs"]
mod memory_meter;
#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
mod memory_bench;

#[cfg(unix)]
#[test]
fn r152_only_private_empty_homes_are_prepared() {
    use std::os::unix::fs::PermissionsExt;
    let d = crate::plat::tmp::dir("fresh-home");
    let mode = || std::fs::metadata(d.path()).unwrap().permissions().mode() & 0o777;
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    ensure_hub_home_dir(d.path()).unwrap();
    assert_eq!(mode(), 0o700);
    std::fs::write(d.join("existing"), "keep").unwrap();
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    ensure_hub_home_dir(d.path()).unwrap();
    assert_eq!(mode(), 0o755);
}

#[cfg(unix)]
#[tokio::test]
async fn r152_history_and_uploaded_file_are_private_even_in_an_existing_home() {
    use std::os::unix::fs::PermissionsExt;
    let home = crate::plat::tmp::dir("home-modes");
    let d = home.path();
    std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o755)).unwrap();
    let log = d.join("events.jsonl");
    let _store = crate::store::Store::open(&log).unwrap();
    ensure_hub_home_dir(d).unwrap();
    assert!(settings::diagnostics::home_warning(d).unwrap().contains("chmod 700"));
    let mut bytes = &b"demo"[..];
    let (code, _) = files::attach::receive(d, "t1", "x", "sample", 4, "", 1024, &mut bytes).await;
    assert_eq!(code, "200 OK");
    let mode = |p: &std::path::Path| p.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(d), 0o755);
    assert_eq!(mode(&log), 0o600);
    assert_eq!(mode(&d.join("attachments")), 0o700);
    assert_eq!(mode(&d.join("attachments/t1")), 0o700);
    assert_eq!(mode(&d.join("attachments/t1/x-sample")), 0o600);
    let (_, _, tmp) = crate::store::archive::create_hot_tmp(&log).unwrap();
    assert_eq!(mode(&tmp), 0o600);
}
