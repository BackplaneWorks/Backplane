//! Counts-only screen audit. No hub, helpers, agents or writes; bodies are read one indexed page at a time.
//! Only synthetic logs are accepted; stdout contains counts and fixed refusal labels, never content or ids.
#[macro_use] #[path = "../devprof_macros.rs"] mod devprof_macros;
#[path="../state/mod.rs"] #[allow(dead_code)] mod state;
#[path="../store.rs"] #[allow(dead_code)] mod store;
#[path="../retained.rs"] #[allow(dead_code)] mod retained;
// This program counts full screens and never serves keyed deltas.
// Omit the optional row index while exercising the same packed values.
mod delta {
    pub fn row_keys(_: &[serde_json::Value]) -> Option<Vec<u64>> { None }
}
#[path="../../../json_budget.rs"] #[allow(dead_code)] mod json_budget;
#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
#[path="../../../memory_meter.rs"] mod memory_meter;
#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
mod memory_bench {
    // The standalone screen audit always uses thread-local test caches.
    pub static SHARED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
}
use bp_plat::plat;
/// plat's macOS browser-peer check (plat/mod.rs `macos_browser_peer`) asks netstat through the hub's process gate, which this program
/// does not have. It accepts no connection, so the plain command stands in; without it the macOS build of this program fails.
#[cfg(target_os = "macos")] #[allow(dead_code)] mod proc { pub enum Kind { Local } pub fn std_cmd<S: AsRef<std::ffi::OsStr>>(_: Kind, program: S) -> std::process::Command { std::process::Command::new(program) } }
#[path="../ckpt.rs"] #[allow(dead_code)] mod ckpt;
#[path="../startup.rs"] #[allow(dead_code)] mod startup;
#[path="../model.rs"] #[allow(dead_code)] mod model;
#[path="../stamp.rs"] #[allow(dead_code)] mod stamp;
#[path="../lockorder.rs"] #[allow(dead_code)] mod lockorder; // (no mirrors here)
use bp_md as md;
#[path="../shelf.rs"] #[allow(dead_code)] mod shelf;
#[path="../signal.rs"] #[allow(dead_code)] mod signal;
#[path="../sidebar.rs"] #[allow(dead_code)] mod sidebar;
#[path="../present/swarm_need.rs"] #[allow(dead_code)] pub mod swarm_need;
#[path="../session/slash_args.rs"] #[allow(dead_code)] mod slash_args;
#[path="../session/slash.rs"] #[allow(dead_code)] mod slash;
#[path="../session/composer.rs"] #[allow(dead_code)] pub mod composer;
/// The composer's `/project <address>` asks the hub's clone module, which this program does not have: no address is one here.
mod commands { pub mod clone { pub fn parse_address(_: &str) -> Option<()> { None } } }
#[path="../session/patch.rs"] #[allow(dead_code)] pub mod patch;
#[path="../session/select.rs"] #[allow(dead_code)] pub mod select;
#[path="../session/pages.rs"] #[allow(dead_code)] pub mod pages;
mod session {
    pub use crate::{composer, patch, pages, select};
}
#[path="../present/tokstats.rs"] #[allow(dead_code)] pub mod tokstats;
#[path="../present/tz.rs"] #[allow(dead_code)] mod tz;
#[path="../present/keys.rs"] #[allow(dead_code)] pub mod keys;
#[path="../settings/favorites.rs"] #[allow(dead_code)] mod favorites;
#[path="../settings/order_view.rs"] #[allow(dead_code)] mod order_view;
#[path="../settings/model_compat.rs"] #[allow(dead_code)] mod model_compat;
// the speed dial's table (agents/speed.rs) asks for the detected models; the audit counts screens and detects none
mod settings { pub mod order { pub use crate::order_view::*; } pub mod models {
    pub use crate::favorites::{FAVORITES_KEY, parse_favorite_keys};
    pub fn info_value() -> std::sync::Arc<serde_json::Value> { std::sync::Arc::new(serde_json::Value::Null) }
    pub use crate::model_compat::sanitize_model;
}
    // the name of the goal an edit began from (settings/fab.rs): the audit saves none, the text stands for itself
    pub mod fab { pub fn intent_base(intent: &str) -> String { intent.trim().into() } }
    // the dialog's picture of a settings proposal (settings/proposal.rs) needs the hub: the audit draws the plain card
    pub mod proposal { pub const TOOL: &str = "settings_proposal"; pub fn card_of(_: &str, _: &str, _: &dyn Fn(&str) -> Option<String>) -> Option<serde_json::Value> { None }
        pub fn invalidate(_: &[serde_json::Value], _: &[(&str, &str)], _: &dyn Fn(&str) -> Option<String>, _: u64) -> Vec<serde_json::Value> { vec![] }
        pub fn pending_after(_: &[(String, String)], _: &[serde_json::Value], _: u64) -> Vec<serde_json::Value> { vec![] } }
    pub mod registry { pub fn now(_: &str, _: &dyn Fn(&str) -> Option<String>, _: &dyn Fn(&str) -> Option<String>) -> Option<String> { None } }
}
#[path="../present/suggest.rs"] #[allow(dead_code)] mod suggest;
#[path="../present/thread.rs"] #[allow(dead_code)] pub mod thread;
#[path="../present/spelling.rs"] #[allow(dead_code)] mod spelling;
/// Threads, projects and rooms are named from the running hub and its mirrors (present/reflabel.rs): the audit has neither, so a reference stays as written.
#[allow(dead_code)] mod reflabel {
    use crate::{md::refs::Ref, state::State};
    use serde_json::Value;
    #[derive(Clone, Debug, PartialEq, Eq)] pub struct Label;
    pub struct Names<'a> { pub local: &'a State, pub far: &'a [(String, &'a State)], pub here: &'a str }
    impl Names<'_> { pub fn label(&self, _: &Ref, _: &str) -> Option<Label> { None } }
    pub fn here() -> String { String::new() }
    pub fn here_gen() -> u64 { 0 }
    pub fn may(_: &str) -> bool { false }
    pub fn apply(_: &mut [Value], _: &mut dyn FnMut(&Ref) -> Option<Label>) {}
    pub fn links_with(_: &str, _: &mut dyn FnMut(&Ref) -> Option<Label>) -> Vec<Value> { vec![] }
    #[cfg(test)] pub fn as_recorded(_: &mut Value) {}
}
#[path="../present/badge.rs"] #[allow(dead_code)] mod badge;
#[path="../present/launched.rs"] #[allow(dead_code)] pub mod launched;
#[path="../present/replyref.rs"] #[allow(dead_code)] pub mod replyref;
#[path="../present/mailpush.rs"] #[allow(dead_code)] mod mailpush;
#[path="../present/pushtext.rs"] #[allow(dead_code)] mod pushtext;
#[path="../present/window.rs"] #[allow(dead_code)] mod window;
#[path="../present/audit_files.rs"] #[allow(dead_code)] mod files;
#[path="../present/design_mode.rs"] #[allow(dead_code)] mod design_mode;
#[path="../present/layout.rs"] #[allow(dead_code)] mod layout;
#[path="../present/rail.rs"] #[allow(dead_code)] mod rail;
#[path="../present/viewer.rs"] #[allow(dead_code)] mod viewer;
#[path="../present/offdisk.rs"] #[allow(dead_code)] mod offdisk;
// Mech's catalog (viewer.rs mech_json), with the extension checks it asks of its parent
#[path = "../solidcraft/catalog.rs"] #[allow(dead_code)] pub mod sc_catalog;
mod solidcraft {
    pub use crate::sc_catalog as catalog;
    /// The audit's projects have no list of their own for the Mechanical tab.
    pub mod mechtab {
        use serde_json::Value;
        pub fn generation() -> u64 { 0 }
        pub fn over(_: &str, config: Value) -> Value { config }
        pub fn extras(_: &str, _: impl Fn(&str) -> bool) -> Vec<String> { vec![] }
        pub fn keeps(_: &str, _: &str) -> bool { true }
    }
    fn ends(p: &str, exts: &[&str]) -> bool { let l = p.to_ascii_lowercase(); exts.iter().any(|e| l.len() > e.len() && l.ends_with(e)) }
    pub fn is_cad(p: &str) -> bool { crate::files::fm::is_cad(p) }
    pub fn is_design(p: &str) -> bool { ends(p, &[".sc", ".solidcraft"]) }
}
#[path="../present/panels.rs"] #[allow(dead_code)] mod panels;
#[path="../present/ready.rs"] #[allow(dead_code)] pub mod ready;
mod identity_context {
    use serde_json::Value;
    pub fn facts(_: &crate::state::State, _: &Value, _: &str, local_docs: &Value) -> Value { local_docs.clone() }
    pub fn browser(_: &Value, _: &str) -> (String, String) { Default::default() }
    pub fn far_exists(_: &str, _: &str) -> Option<bool> { None }
}
mod present { pub use crate::{keys, launched, ready, replyref, swarm_need, tokstats}; pub(crate) use crate::spelling; #[cfg(any(all(target_os = "linux", target_env = "gnu"), test))] pub use crate::thread; }
// the issue links' repository (present/thread.rs): the audit reads no project's git config, so it links nothing
mod mirror { pub fn origin_of_root(_: &str) -> String { String::new() } }
/// kicad/follow.rs keeps the hub to redraw the views after a follow; the audit has none.
#[allow(dead_code)] mod hub { pub struct Hub; impl Hub { pub fn bump_views(&self) {} } }
#[path="../skillx/model.rs"] #[allow(dead_code)] pub mod skillx_model_;
mod skillx { pub use crate::skillx_model_ as model; }
#[path="../agents/bg.rs"] #[allow(dead_code)] pub mod bg_;
#[path="../agents/inputs.rs"] #[allow(dead_code)] pub mod inputs_;
#[path="../agents/skills.rs"] #[allow(dead_code)] pub mod skills_;
#[path="../agents/lockrec.rs"] #[allow(dead_code)] pub mod lockrec_;
#[path="../agents/halt_view.rs"] #[allow(dead_code)] pub mod halt_;
#[path="../agents/review_mode.rs"] #[allow(dead_code)] pub mod review_mode_;
#[path="../agents/unanswered.rs"] #[allow(dead_code)] pub mod unanswered_;
#[path="../agents/budget.rs"] #[allow(dead_code)] pub mod budget_;
// (agents/quota.rs names its sibling `super::budget`; its parent here is this file)
pub use budget_ as budget;
#[path="../agents/quota.rs"] #[allow(dead_code)] pub mod quota_;
#[path="../agents/speed.rs"] #[allow(dead_code)] pub mod speed_;
#[path="../agents/ask.rs"] #[allow(dead_code)] pub mod ask_;
// (the audit draws this machine's threads only: a project on another machine has no listing here)
mod net { pub mod farfiles { pub fn listing(_: &str, _: &str) -> Option<Result<String, String>> { None } pub fn copy(_: &str, _: &str) -> Option<Result<String, String>> { None } } }
/// Synthetic log audits have no live Enterprise account or policy store.
#[allow(dead_code)]
mod enterprise {
    pub mod policy {
        use serde_json::Value;
        use std::path::Path;
        pub enum Capability { ToolsSkillsRun }
        pub struct PolicyState;
        impl PolicyState {
            pub fn is_enforced(&self) -> bool { false }
            pub fn check_capability(&self, _: Capability) -> Result<(), String> { Ok(()) }
            pub fn check_skill_run(&self, _: &str, _: bool) -> Result<(), String> { Ok(()) }
        }
        pub fn from_state(_: &crate::state::State) -> PolicyState { PolicyState }
        pub fn from_state_cached(_: &crate::state::State) -> std::sync::Arc<PolicyState> { std::sync::Arc::new(PolicyState) }
        pub fn state_for(_: &Path) -> PolicyState { PolicyState }
        pub fn apply_to_picker(p: Value, _: &PolicyState, _: &str) -> Value { p }
    }
}
mod agents { /* the thread's sandbox (present/thread.rs sandbox_of): the audit starts no agent and shows no shield */ pub mod sandbox { pub mod view { pub fn header(_: &dyn Fn(&str) -> String, _: (&str, &str), _: &str, _: &serde_json::Value) -> Option<serde_json::Value> { None } } } pub use crate::bg_ as bg; pub use crate::inputs_ as inputs; pub use crate::skills_ as skills; pub use crate::lockrec_ as lockrec; pub use crate::halt_ as halt; pub use crate::budget_ as budget; pub use crate::quota_ as quota; pub use crate::review_mode_ as review_mode; pub use crate::speed_ as speed; pub use crate::ask_ as ask; pub mod prices { pub fn estimate(_: &str, _: u64, _: u64, _: u64, _: u64) -> Option<u64> { None } } }
use serde_json::json;
use std::{collections::{BTreeMap,HashSet},path::Path};
fn main() -> anyhow::Result<()> {
    let path=std::env::args().nth(1).ok_or_else(||anyhow::anyhow!("usage: screen-audit SYNTHETIC_LOG"))?;
    let path=Path::new(&path);
    anyhow::ensure!(path.file_name().and_then(|s|s.to_str()).map_or(false,|s|s.starts_with("synthetic-")),"synthetic log required");
    let store=store::Store::open(path)?;
    let model=model::Model::build(&store)?;
    let mut st=state::State::new(); st.lean=true;
    for at in (0..store.len()).step_by(2000) { for line in store.range(at,at+2000)? { st.apply_line(&line); } }
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
    let open=HashSet::new();
    let opts=sidebar::Opts{hub:"audit",now,selected:"",open:&open,older_open:false,query:""};
    let plan=sidebar::plan(&st,&opts); let visible:HashSet<&str>=plan.ids().into_iter().collect();
    let mut reasons:BTreeMap<&str,usize>=BTreeMap::new(); let mut selected_matches=0; let mut selected_reason="thread.not-found"; let mut requested_775_utc_gate_count=0;
    for (id,t) in &st.threads {
        let reason=if let Some(reason)=thread::metadata_refusal(&st,id) { reason } else {
            match model.page(&store,id,0,32) {
                Err(_)=>"page.read",
                Ok(page)=>{
                    let mut p=json!({"target":{"kind":"thread","id":id},"now":now*1000,"session":{"drafts":{},"info":{}},"page":{"thread":id,"rows":page.rows.iter().map(model::Row::json).collect::<Vec<_>>()}});
                    match window::window(&page,&[],"audit",0,&p) {
                        None=>"window.unsupported",
                        Some(w)=>{p["window"]=w; match thread::thread_object_checked(&st,"audit",id,&p,"") {
                            Err(reason)=>reason,
                            Ok(_)=>if st.settings.get("sidebar.view").map_or(false,|v|v=="active") {"sidebar.active-mode"} else if !t.project.is_empty()&&!visible.contains(t.project.as_str()) {"sidebar.selected-project-hidden"}else{"supported"},
                        }}
                    }
                }
            }
        };
        *reasons.entry(reason).or_default()+=1;
        if t.title=="Thread 12415" { selected_matches+=1; selected_reason=reason;
            // Historical 77542a24de accepted only these UTC strings for all three zone settings.
            // Fixed counters expose that old gate without printing zone names or any setting values.
            requested_775_utc_gate_count+=["person.tz","person.tz.device","tz.machine"].iter().filter(|k|st.settings.get(**k).map_or(false,|v|!matches!(v.trim(),""|"UTC"|"Etc/UTC"))).count(); }
    }
    println!("{}",json!({"events":store.len(),"threads":st.threads.len(),"first_reason_histogram":reasons,"requested_thread_matches":selected_matches,"requested_thread_reason":selected_reason,"requested_775_non_utc_zone_gate_count":requested_775_utc_gate_count}));
    Ok(())
}
