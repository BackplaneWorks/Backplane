//! Every setting a person can change in Settings, as an assistant may propose it (proposal.rs): its key, the words and the page Settings itself uses,
//! the value an unset one behaves as, what it may be set to, what a change does beyond the value, and whether a paired browser may approve it.
//!
//! This is the one list. A setting that is not here cannot be read or proposed, and one that Settings draws but neither this list nor `EXCLUDED`
//! names fails `every_setting_the_pages_draw_is_registered_or_excluded_with_a_reason`, so a new setting is never left out unnoticed.
//! Credentials, tokens, accounts and the hub's own state are in neither: `blocked` refuses them by name whatever this list says.
//!
//! A value has one form here ("on", "off", "auto", a number), whatever the log keeps for it (`stored`: `web.enabled` is `1` or `0`,
//! `voice.always` is `on` or empty). `effective` reads the log's form, `to_store` writes it.
use super::fallback;
use crate::agents::{budget, quota, sandbox::policy as sandbox};
use serde_json::{json, Value};

/// What a check may consult: the installed models (`{provider: [model]}`) and the providers the proposal leaves.
pub struct Ctx<'a> { pub caps: &'a Value, pub provider: &'a str, pub text_provider: &'a str }

#[derive(Clone, Copy)]
pub enum Kind {
    /// On or off; `On` only where the machine can (`false`: only off is taken).
    Switch(bool),
    /// One of these: the value, and the word Settings shows for it.
    Choice(&'static [(&'static str, &'static str)]),
    /// A whole number, the text after it, and what 0 reads as ("" when 0 is just a number).
    Whole { min: u64, max: u64, unit: &'static str, zero: &'static str },
    /// Anything `ok` takes; `hint` says what that is.
    Text { hint: &'static str, ok: fn(&str, &Ctx) -> bool },
}
/// Where the value lives and how a change is made.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    /// A setting in the hub's log.
    Log,
    /// Something the hub keeps or does elsewhere (outside.rs): Tailscale forwarding, local network listening, Blender's choice, a phone's mute, a shortcut.
    Outside,
}
#[derive(Clone, Copy)]
pub struct Spec {
    pub key: &'static str, pub label: &'static str, pub page: &'static str, pub default: &'static str, pub kind: Kind,
    /// The log's form of a value where it is another one.
    pub stored: &'static [(&'static str, &'static str)],
    /// What a change does, by the proposed value ("*": any): said on the card for a setting that reaches the network, runs code, spends or records.
    pub effect: &'static [(&'static str, &'static str)],
    /// Only a desktop or a phone may approve it: the browsers' policy (data/webpolicy.rs) keeps that change to them, and a proposal is no way round it.
    pub native: bool,
    pub place: Place,
}
const fn spec_of(key: &'static str, label: &'static str, page: &'static str, default: &'static str, kind: Kind) -> Spec {
    Spec { key, label, page, default, kind, stored: &[], effect: &[], native: false, place: Place::Log }
}
const fn switch(key: &'static str, label: &'static str, page: &'static str, default: &'static str) -> Spec { spec_of(key, label, page, default, Kind::Switch(true)) }
const fn choice(key: &'static str, label: &'static str, page: &'static str, default: &'static str, of: &'static [(&'static str, &'static str)]) -> Spec { spec_of(key, label, page, default, Kind::Choice(of)) }
const fn text(key: &'static str, label: &'static str, page: &'static str, default: &'static str, hint: &'static str, ok: fn(&str, &Ctx) -> bool) -> Spec { spec_of(key, label, page, default, Kind::Text { hint, ok }) }
impl Spec {
    const fn kept(self, stored: &'static [(&'static str, &'static str)]) -> Spec { Spec { stored, ..self } }
    const fn does(self, effect: &'static [(&'static str, &'static str)]) -> Spec { Spec { effect, ..self } }
    const fn native(self) -> Spec { Spec { native: true, ..self } }
    const fn outside(self) -> Spec { Spec { place: Place::Outside, ..self } }
}

// ---- what a value must be ----
fn quiet(v: &str, _: &Ctx) -> bool { v == "off" || crate::push::window(v).is_some() }
fn zone(v: &str, _: &Ctx) -> bool { v == "auto" || super::zone::valid(v) }
fn start_page(v: &str, _: &Ctx) -> bool { v == super::browser_start::BLANK || super::browser_start::normalize(v).as_deref() == Ok(v) }
fn dollars(v: &str, _: &Ctx) -> bool { v == "off" || budget::validate_input(v).is_ok_and(|x| x == v && !x.is_empty()) }
fn percent(v: &str, _: &Ctx) -> bool { v == "off" || quota::validate_input(v).is_ok_and(|x| x == v && !x.is_empty()) }
fn model_text(v: &str) -> bool { !v.is_empty() && v.len() <= 120 && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '[' | ']')) }
fn model_for(v: &str, provider: &str) -> bool { v == "default" || (model_text(v) && super::models::model_compatible(provider, v, Some(&super::models::info_value()))) }
fn model(v: &str, c: &Ctx) -> bool { model_for(v, c.provider) }
fn text_model(v: &str, c: &Ctx) -> bool { model_for(v, c.text_provider) }
fn chain(v: &str, c: &Ctx) -> bool { let t = fallback::parse(v); !v.is_empty() && v.chars().count() <= 2000 && t.len() <= 16 && fallback::valid(&t, c.caps) }
fn mouse_2d(v: &str, _: &Ctx) -> bool { crate::mouse::Scheme::parse(crate::mouse::Kind::Plot, v).text(crate::mouse::Kind::Plot) == v }
fn mouse_3d(v: &str, _: &Ctx) -> bool { crate::mouse::Scheme::parse(crate::mouse::Kind::Solid, v).text(crate::mouse::Kind::Solid) == v }
fn line(v: &str) -> bool { !v.is_empty() && v.len() <= 1000 && !v.chars().any(char::is_control) }
fn words(v: &str, _: &Ctx) -> bool { line(v) }
fn jev_model(v: &str, _: &Ctx) -> bool { model_text(v) }
/// A program's place: found by the hub ("auto"), or a whole path. A path relative to nothing would run whatever a folder happens to hold.
fn program(v: &str, _: &Ctx) -> bool { v == "auto" || (line(v) && (std::path::Path::new(v).is_absolute() || v.starts_with("~/"))) }
/// SolidCraft's place may also be its Flatpak's app ID.
fn solidcraft(v: &str, c: &Ctx) -> bool { program(v, c) || crate::solidcraft::flatpak::IDS.contains(&v) }
fn folders(v: &str, _: &Ctx) -> bool { v == "none" || (!v.is_empty() && v.len() <= 8000 && sandbox::validate_setting(sandbox::RW, v, &std::path::PathBuf::from(crate::plat::dirs::home_or_empty())).is_ok()) }
fn lan_ip(v: &str, _: &Ctx) -> bool { v == "off" || v.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| !ip.is_unspecified() && !ip.is_loopback()) }
fn chord(v: &str, _: &Ctx) -> bool { v == "none" || v == "default" || (v.len() <= 60 && line(v) && !v.contains(char::is_whitespace)) }

const G: &str = "General"; const A: &str = "Accounts"; const N: &str = "Notifications"; const AG: &str = "Agents"; const V: &str = "Voice";
const M: &str = "Machines"; const E: &str = "Editors"; const L: &str = "Labs"; const AB: &str = "About";
const PROVIDER_WORDS: &[(&str, &str)] = &[("claude", "Claude"), ("codex", "Codex"), ("antigravity", "Antigravity"), ("grok", "Grok"), ("muse", "Muse"), ("opencode", "OpenCode"), ("pi", "Pi"), ("omp", "Oh My Pi"), ("deepseek", "DeepSeek")];
const TEXT_PROVIDERS: &[(&str, &str)] = &[("claude", "Claude"), ("codex", "Codex"), ("grok", "Grok"), ("muse", "Muse")];
const NORMAL: &[(&str, &str)] = &[("off", "Normal"), ("on", "Inverted")];
const AUTO: &[(&str, &str)] = &[("auto", "")]; const DEFAULT: &[(&str, &str)] = &[("default", "")]; const NONE: &[(&str, &str)] = &[("none", "")]; const OFF: &[(&str, &str)] = &[("off", "")];
const ON_EMPTY: &[(&str, &str)] = &[("on", "")];
const RUNS: &[(&str, &str)] = &[("auto", "The hub looks for the program itself."), ("*", "The hub runs the program at this path on its machine.")];
const PROFILES: &[(&str, &str)] = &[("off", "Off"), ("workspace", "Workspace"), ("strict", "Strict")];
const NO_SANDBOX: (&str, &str) = ("off", "Agents then run without the OS sandbox and can write wherever this account can.");
const FOLDERS: &str = "none, or whole paths one a line (at most 32); system folders and folders with logins or keys are refused";
const WRITES: &[(&str, &str)] = &[("none", "Agents keep only the folders their profile allows."), ("*", "Sandboxed agents may change files in these folders.")];
const READS: &[(&str, &str)] = &[("none", "Agents keep only the folders their profile allows."), ("*", "Sandboxed agents may read files in these folders.")];
const PATH_HINT: &str = "auto, or the program's whole path";

pub const SPECS: &[Spec] = &[
    // General
    choice("ui.theme", "Hub default theme", G, "dark", &[("dark", "Dark"), ("light", "Light")]),
    choice("sidebar.view", "Thread list", G, "projects", &[("projects", "Projects"), ("active", "Active")]),
    switch("sidebar.attention", "Only threads that need attention", G, "on"),
    switch("sidebar.groups", "Group projects", G, "off"),
    text("browser.start", "Start page", G, super::browser_start::DEFAULT, "an http or https address, or blank", start_page).kept(&[(super::browser_start::DEFAULT, "")]).native(),
    choice("thread.env", "New threads work in", G, "auto", &[("auto", "Auto"), ("local", "Local")]),
    switch("tray.enabled", "Show tray icon", G, "on"),
    switch("restart.continue", "Continue after a restart", G, "on"),
    switch(crate::agents::halt_wait::KEY, "Resume after a memory stop", G, "off").does(&[("on", "Stopped threads go on by themselves, which uses your agent allowance.")]),
    spec_of("settle.idle.minutes", "Worker grace (minutes)", G, "15", Kind::Whole { min: 0, max: 1440, unit: " min", zero: "Never" }),
    spec_of("settle.personal.minutes", "Personal grace (minutes)", G, "0", Kind::Whole { min: 0, max: 1440, unit: " min", zero: "Never" }),
    switch("settle.done", "Short grace for read conversations", G, "off"),
    spec_of("files.max.mb", "Largest attachment (MB)", G, "512", Kind::Whole { min: 1, max: 4000, unit: " MB", zero: "" }),
    switch(super::autopush::KEY, "Push commits to the remote automatically", G, "off").does(&[("on", "The hub pushes commits to each project's remote without asking.")]).native(),
    switch(super::offbranch::KEY, "Keep Backplane's commits off my branch", G, "off"),
    choice(crate::mouse::INVERT_KEY, "Zoom direction", G, "off", NORMAL),
    choice(crate::mouse::NAV_KEY, "Back and forward buttons", G, "history", &[("history", "history"), ("threads", "prev / next thread"), ("off", "nothing")]),
    choice(crate::mouse::PAN_INVERT_KEY, "Pan direction", G, "off", NORMAL),
    text("mouse.2d", "Board and schematic", G, "kicad", "kicad or legacy, then ;input=action changes (e.g. kicad;wheel=pan)", mouse_2d),
    text("mouse.3d", "3D and STEP", G, "kicad", "kicad or legacy, then ;input=action changes (e.g. legacy;left=rotate)", mouse_3d),
    switch("privacy.streamer", "Streamer mode", G, "off").does(&[("off", "Phone alerts and widgets show names and projects again.")]).native(),
    // Accounts
    switch(budget::ENABLED_KEY, "Budgets and limits", A, "on").does(&[("off", "Removes every cap on swarms, rooms, tasks and unattended runs.")]),
    text(budget::DEFAULT_KEY, "Default per-task budget (USD)", A, "off", "off, or dollars (e.g. 5 or 2.50)", dollars).kept(OFF).does(&[("off", "Autonomous turns no longer pause at a cost.")]),
    choice(quota::TASK_EFFORT_KEY, "Default subagent effort", A, "inherit", &[("inherit", "Inherit"), ("low", "Low"), ("medium", "Medium"), ("high", "High")]).kept(&[("inherit", "")]),
    text(quota::FIVE_HOUR_KEY, "Unattended 5-hour usage stop (%)", A, "off", "off, or 1..99", percent).kept(OFF),
    text(quota::WEEKLY_KEY, "Unattended weekly usage stop (%)", A, "off", "off, or 1..99", percent).kept(OFF),
    switch("order.enabled", "Ordering", A, "on"),
    switch("order.estimates", "Price estimates", A, "on").does(&[("on", "Sends board size, layers and finish to the order service, never files.")]),
    // the switch and the order are one row in Settings (its On/Off), the order the rows under it
    switch("fallback.on", "Failover order", A, "on"),
    text("fallback.chain", "Failover order", A, fallback::DEFAULT_CHAIN, "comma-separated installed provider or provider/model, at most 16", chain),
    // Notifications
    switch("notify.needs", "Needs me", N, "on"),
    switch("notify.settled", "Settled", N, "on"),
    switch("notify.reminders", "Reminders", N, "on"),
    switch("notify.all", "Everything", N, "off"),
    switch(crate::push::CAT_MAILROOM, "Bot messages", N, "on"),
    switch(crate::push::CAT_TURNS, "Turns finished or failed", N, "off"),
    switch(crate::push::CAT_SWARM, "Swarms finished or paused", N, "on"),
    switch(crate::push::CAT_SYSTEM, "Sign-in & connection errors", N, "on"),
    switch(crate::push::SOUND, "Notification sounds", N, "on"),
    spec_of(crate::push::SOUND_VOLUME, "Notification volume", N, "100", Kind::Whole { min: 0, max: 100, unit: "%", zero: "Muted" }),
    text(crate::push::QUIET, "Quiet hours", N, crate::push::QUIET_DEFAULT, "off, or HH:MM-HH:MM (24 hours)", quiet),
    switch(crate::push::QUIET_URGENT, "Urgent asks come through", N, "off"),
    spec_of(crate::push::DESK_TIMEOUT, "Phone delay while active", N, "60", Kind::Whole { min: 0, max: crate::push::DESK_TIMEOUT_MAX_S, unit: " s", zero: "Off" }),
    text("person.tz", "Time zone", N, "auto", "auto (follows the phone, else this machine), or a zone name like Europe/Helsinki", zone).kept(AUTO),
    // Agents
    choice("agent.provider", "Provider", AG, "claude", PROVIDER_WORDS),
    text("agent.model", "Model", AG, "default", "default, or a model of the default provider (see models)", model).kept(DEFAULT),
    switch("recall.bots", "Bots: infinite context (beta)", AG, "off"),
    switch("agent.thinking", "Show thinking", AG, "off"),
    switch(crate::present::suggest::ON, "Suggest the next prompt", AG, "on"),
    switch("focus.enabled", "Executive Focus (Chief of Staff)", AG, "off"),
    choice("focus.rhythm", "Brief & sweep rhythm", AG, "adaptive", &[("adaptive", "adaptive"), ("manual", "manual")]),
    switch("focus.solo_calendar", "Solo personal calendar blocks", AG, "off").does(&[("on", "Bots may put blocks with no guests in your calendar without asking.")]),
    choice(sandbox::PROFILE, "Sandbox profile", AG, "off", PROFILES).does(&[NO_SANDBOX]),
    switch(sandbox::NET, "Sandbox network", AG, "on").does(&[("on", "Sandboxed agents can reach the network."), ("off", "Sandboxed agents cannot reach the network.")]),
    text(sandbox::RW, "Extra writable folders", AG, "none", FOLDERS, folders).kept(NONE).does(WRITES),
    text(sandbox::RO, "Extra readable folders", AG, "none", FOLDERS, folders).kept(NONE).does(READS),
    switch(crate::mcpx::svc::PCBPARTS_KEY, "pcbparts", AG, "on").does(&[("on", "Agents may send part searches to pcbparts.dev.")]),
    spec_of(crate::agents::mcp::pilot::SETTING, "Code Mode (read-only pilot)", AG, "off", Kind::Switch(crate::agents::mcp::pilot::SUPPORTED)).does(&[("on", "Agents can run sandboxed read-only scripts over files and threads.")]),
    choice("text.provider", "Writing: provider", AG, "claude", TEXT_PROVIDERS),
    text("text.model", "Model for titles, branch names and commit messages", AG, "default", "default, or a model of the writing provider (see models)", text_model).kept(DEFAULT),
    // Voice
    choice("voice.engine", "Speech to text", V, "auto", &[("auto", "Auto"), ("local", "On this machine"), ("cloud", "OpenAI")]).does(&[("cloud", "Dictated speech is sent to OpenAI.")]).native(),
    choice("voice.model", "Local model", V, "parakeet-v2", &[("parakeet-v2", "English"), ("parakeet-v3", "25 languages")]),
    text("voice.device", "Microphone", V, "default", "default, or a microphone's name as Settings lists it", words).kept(DEFAULT),
    switch(crate::voice::AUTO_SEND, "Auto-send dictation", V, "on").kept(ON_EMPTY),
    switch(crate::voice::always::ON, "Always on", V, "off").kept(OFF).does(&[("on", "Keeps the hub machine's microphone open.")]).native(),
    choice(crate::voice::always::WORDS, "Start a message at (words)", V, "1", &[("1", "1 word"), ("2", "2 words"), ("3", "3 words"), ("4", "4 words"), ("5", "5 words")]).kept(&[("1", "")]),
    choice(crate::voice::always::SPEECH_MS, "Start a message at (speech)", V, "off", &[("off", "Off"), ("400", "400 ms of speech")]).kept(OFF),
    switch(crate::voice::always::PAUSE_LOCK, "Pause while the screen is locked", V, "on").kept(ON_EMPTY).does(&[("off", "The microphone stays open while the screen is locked.")]).native(),
    switch(crate::voice::always::PAUSE_CALL, "Pause while another app uses the microphone", V, "on").kept(ON_EMPTY).does(&[("off", "The microphone stays open during calls.")]).native(),
    switch(crate::voice::always::PAUSE_AWAY, "Pause while Backplane is in the background", V, "off").kept(OFF),
    text(crate::voice::always::IGNORE, "Apps that may use the microphone", V, "none", "none, or app names, comma separated", words).kept(NONE),
    switch(crate::voice::always::SPEAKER, "Speaker check", V, "off").kept(OFF).does(&[("on", "Downloads a 40 MB model and learns your voice on this machine.")]).native(),
    choice(crate::voice::always::TARGET, "Messages go to", V, "open", &[("open", "The open thread (else Bub)"), ("bub", "Bub")]).kept(&[("open", "")]),
    switch(crate::voice::eot::ON, "Send when I'm done", V, "on").kept(ON_EMPTY),
    choice(crate::voice::eot::THRESHOLD, "How eager", V, "0.65", &[("0.5", "Eager 0.50"), ("0.6", "0.60"), ("0.65", "Default 0.65"), ("0.75", "0.75"), ("0.85", "Patient 0.85")]).kept(&[("0.65", "")]),
    switch(crate::voice::eot::JEV, "End of turn: Jev (TypeSafe)", V, "off").kept(OFF).does(&[("on", "Each pause sends the current draft to TypeSafe; needs its API key.")]).native(),
    text(crate::voice::eot::MODEL, "End of turn: Jev model", V, crate::voice::eot::MODEL_DEFAULT, "a TypeSafe model id", jev_model).kept(&[(crate::voice::eot::MODEL_DEFAULT, "")]),
    text(crate::voice::cmds::SEND, "Send by voice", V, "default", "default, off, or phrases, comma separated", words).kept(&[("default", ""), ("off", "-")]),
    switch(crate::voice::cmds::SCRATCH, "Voice command: Scratch that", V, "off").kept(OFF),
    switch(crate::voice::cmds::NEWLINE, "Voice command: New line", V, "off").kept(OFF),
    switch(crate::voice::cmds::CANCEL, "Voice command: Cancel message", V, "off").kept(OFF),
    choice(crate::voice::cmds::AUTO, "Send after silence", V, "off", &[("off", "Off"), ("3", "3 s"), ("5", "5 s"), ("10", "10 s")]).kept(OFF),
    // Machines
    switch(WEB, "Browser access", M, "off").kept(&[("on", "1"), ("off", "0")])
        .does(&[("on", "Lets browsers on your tailnet ask to pair. A paired browser can use the terminal."), ("off", "Disconnects every browser and removes the hub's Tailscale forwarding.")]).native(),
    switch(FORWARDING, "Set up private HTTPS forwarding", M, "off").does(&[("on", "Exposes the Web UI on your tailnet via Tailscale HTTPS. Only paired browsers get in.")]).native().outside(),
    text(LAN, "Local network", M, "off", "off, or one of this computer's local network addresses (see lanAddresses)", lan_ip)
        .does(&[("off", "The hub stops answering on the local network."), ("*", "The hub answers over plain HTTP on this network (not encrypted). Every device still has to pair.")]).native().outside(),
    switch(crate::net::alwayson::other::STAYS_ON, "This machine stays on", M, "off").kept(OFF).native(),
    // Editors
    text("kicad.path", "KiCad path", E, "auto", PATH_HINT, program).kept(AUTO).does(RUNS).native(),
    text("freecad.path", "FreeCAD path", E, "auto", PATH_HINT, program).kept(AUTO).does(RUNS).native(),
    text("solidcraft.path", "SolidCraft path", E, "auto", "auto, the program's whole path, or its Flatpak's app ID", solidcraft).kept(AUTO).does(RUNS).native(),
    text("tscircuit.path", "tscircuit CLI path", E, "auto", PATH_HINT, program).kept(AUTO).does(RUNS).native(),
    choice(BLENDER, "Blender", E, "auto", &[("auto", "Auto"), ("system", "System"), ("managed", "Managed")]).native().outside(),
    choice("eda.backend", "EDA backend", E, "auto", EDA),
    switch("kicad.ipc", "KiCad over its API", E, "on"),
    switch(crate::plan::SETTING, "Plan before routing", E, "off"),
    choice("viewer.mech", "Mech tab", E, "solidcraft", &[("solidcraft", "SolidCraft"), ("backplane", "Backplane's viewer")]),
    choice("viewer.board3d", "Board 3D", E, "native", &[("native", "Native"), ("kicad-cli", "kicad-cli")]),
    choice(crate::present::design_mode::SETTING, "Open designs in", E, "auto", &[("auto", "Auto"), ("viewer", "Always viewer"), ("kicad", "Always KiCad")]),
    // Labs
    choice("kicad.engine", "KiCad version", L, "auto", &[("auto", "Automatic (Backplane-eCAD when installed)"), ("blood", "Backplane-eCAD (Experimental)"), ("legacy", "Regular KiCad")])
        .does(&[("blood", "Opens your boards in an experimental KiCad build.")]),
    spec_of(crate::agents::mcp::kicad_code::SETTING, "KiCad Code Mode", L, "off", Kind::Switch(crate::agents::mcp::pilot::SUPPORTED)).does(&[("on", "Beta: agents edit KiCad designs with sandboxed scripts, from the next new thread.")]),
    spec_of(crate::files::kicad::bloodroute::SETTING, "Bloodroute", L, "off", Kind::Switch(true)).does(&[("on", "Beta: downloads and builds a second PCB router on this computer. Agents get it from the next new thread.")]),
    // About
    choice("update.channel", "Update channel", AB, "stable", &[("stable", "Stable"), ("beta", "Beta"), ("nightly", "Nightly")]).native(),
    switch("update.silent.app", "Backplane silent auto-update", AB, "on"),
    switch("update.silent.providers", "Providers silent auto-update", AB, "off"),
    switch("update.silent.peers", "Include paired machines", AB, "on"),
    switch(TELEMETRY, "Share anonymous usage", AB, "on").does(&[("on", "Sends install and usage counts, never code or secrets.")]).native(),
];
const EDA: &[(&str, &str)] = &[("auto", "Either (auto)"), ("kicad", "KiCad"), ("tscircuit", "tscircuit")];
pub const WEB: &str = "web.enabled";
pub const FORWARDING: &str = "web.forwarding";
pub const LAN: &str = "lan.listen";
pub const BLENDER: &str = "blender.runtime";
pub const TELEMETRY: &str = "telemetry.share";

/// What the settings of a family are each of.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Of { Project, Machine, Phone, Shortcut }
/// A setting there is one of per project, linked machine, phone or shortcut: its key is `head` + the id + `tail`.
pub struct Family { pub head: &'static str, pub tail: &'static str, pub of: Of, pub spec: Spec }
const ALLOW: &[(&str, &str)] = &[("ask", "Ask first"), ("allow", "Without asking")];
const ASK: &[(&str, &str)] = &[("ask", "")];
pub const FAMILIES: &[Family] = &[
    Family { head: "sandbox.project.", tail: ".profile", of: Of::Project, spec: choice("sandbox.project.<project>.profile", "Sandbox profile", AG, "default", &[("default", "Default"), ("off", "Off"), ("workspace", "Workspace"), ("strict", "Strict")]).kept(DEFAULT).does(&[NO_SANDBOX]) },
    Family { head: "sandbox.project.", tail: ".net", of: Of::Project, spec: choice("sandbox.project.<project>.net", "Sandbox network", AG, "default", &[("default", "Default"), ("on", "On"), ("off", "Off")]).kept(DEFAULT).does(&[("on", "Sandboxed agents of this project can reach the network.")]) },
    Family { head: "sandbox.project.", tail: ".rw", of: Of::Project, spec: text("sandbox.project.<project>.rw", "Extra writable folders", AG, "none", FOLDERS, folders).kept(NONE).does(WRITES) },
    Family { head: "sandbox.project.", tail: ".ro", of: Of::Project, spec: text("sandbox.project.<project>.ro", "Extra readable folders", AG, "none", FOLDERS, folders).kept(NONE).does(READS) },
    Family { head: crate::files::kicad::project::PROJECT_SETTING_PREFIX, tail: "", of: Of::Project, spec: choice("eda.project.<project>", "EDA backend", E, "auto", EDA) },
    Family { head: "mcp.agents.", tail: "", of: Of::Project, spec: choice("mcp.agents.<project>", "Add tool servers without asking", AG, "ask", ALLOW).kept(ASK).does(&[("allow", "Agents of this project can add tool servers, which run code on this machine, without asking you.")]) },
    Family { head: "skills.agents.", tail: "", of: Of::Project, spec: choice("skills.agents.<project>", "Add scripted skills without asking", AG, "ask", ALLOW).kept(ASK).does(&[("allow", "Agents of this project can add skills with scripts, which run code on this machine, without asking you.")]).native() },
    Family { head: "bot.tools.", tail: "", of: Of::Machine, spec: choice("bot.tools.<machine>", "Bot can run builds and tools", M, "allow", &[("allow", "Allowed"), ("skip", "Not allowed")]).does(&[("allow", "Your bot can run commands on that machine.")]).native() },
    Family { head: "notify.phone.", tail: "", of: Of::Phone, spec: choice("notify.phone.<phone>", "Phone alerts", N, "hears", &[("hears", "Hears alerts"), ("muted", "Muted (urgent asks only)")]).native().outside() },
    Family { head: "shortcut.", tail: "", of: Of::Shortcut, spec: text("shortcut.<shortcut>", "Shortcut", G, "none", "default, none, or keys like ctrl-shift-k", chord).outside() },
];

/// What Settings shows or keeps and no assistant may propose, with why. A name ending in `*` is a prefix.
pub const EXCLUDED: &[(&str, &str)] = &[
    ("push.webhook.*", "a webhook's address and its secret file carry a credential"),
    ("account.*", "which account a thread or provider uses"), ("accounts.*", "which account a thread or provider uses"),
    ("telemetry.reset", "an action (a new anonymous id), not a setting"), ("telemetry.choice.*", "the record of the person's own choice"), ("telemetry.asked", "the record of the person's own choice"), ("telemetry.usage.*", "the record of the person's own choice"), ("telemetry.notice", "the record of the person's own choice"),
    ("fallback.add.*", "a form being filled in; the order itself is fallback.chain"),
    ("models.favorites", "stars given in the model picker"),
    ("voice.e.*", "the dictation dictionary's entries, a list the person keeps"), ("voice.l.*", "fixes dictation learned"), ("voice.eot.learned", "what end of turn learned"),
    ("rule.*", "standing rules: written in Settings, read by every agent"), ("board.*", "the task board: it has its own tools"),
    ("onboard.*", "setup's own progress"), ("keybinds", "each shortcut is shortcut.<id>"),
];

/// Names no assistant may read or propose, whatever the lists above say: credentials, tokens, who is signed in, and the hub's own state.
pub fn blocked(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    const WORDS: &[&str] = &["secret", "token", "password", "passwd", "passphrase", "credential", "apikey", "api_key", "api-key", "private_key", "private-key", "privatekey", "oauth", "cookie", "webhook", "vault", "session", "signin", "bearer"];
    const HEADS: &[&str] = &["account.", "accounts.", "enterprise.", "peer.", "push.", "owner.", "tok.", "run.", "launch.", "launched.", "wake", "import.", "onboard.", "home.", "uber.", "mail.", "google", "device.", "pair", "login", "auth",
        "alert.", "watchdog", "liveness.", "restart.retry", "autosettle.", "telemetry.choice", "telemetry.asked", "telemetry.usage", "telemetry.notice", "telemetry.reset", "tz.rule.", "person.tz.device", "ask.", "thread.tree", "thread.config", "project.link.", "buy.", "failed.", "stopped.", "stop.", "wait.", "ride."];
    WORDS.iter().any(|w| k.contains(w)) || HEADS.iter().any(|h| k.starts_with(h))
}

/// Why Settings has `key` and this list has not.
pub fn why_not(key: &str) -> Option<&'static str> { EXCLUDED.iter().find(|(p, _)| p.strip_suffix('*').map_or(*p == key, |h| key.starts_with(h))).map(|(_, why)| *why) }

/// The setting `key` names, and the id it is of when it is one of a family.
pub fn find(key: &str) -> Option<(&'static Spec, &str, Option<Of>)> {
    if let Some(s) = SPECS.iter().find(|s| s.key == key) { return Some((s, "", None)) }
    if key.len() > 120 || key.chars().any(|c| matches!(c, ',' | '|' | ':') || c.is_whitespace() || c.is_control()) { return None } // it could not travel in an answer
    FAMILIES.iter().find_map(|f| { let id = key.strip_prefix(f.head)?.strip_suffix(f.tail)?; (!id.is_empty()).then_some((&f.spec, id, Some(f.of))) })
}
pub fn spec(key: &str) -> Option<&'static Spec> { find(key).map(|(s, ..)| s) }

/// The key in the hub's log a proposed key is written to. `root`: a project's folder by its id (its EDA backend is kept by folder).
/// None for one kept outside the log, or of a project that is gone.
pub fn log_key(key: &str, root: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let (s, id, _) = find(key)?;
    if s.place == Place::Outside { return None }
    if key.starts_with(crate::files::kicad::project::PROJECT_SETTING_PREFIX) { return Some(format!("{}{}", crate::files::kicad::project::PROJECT_SETTING_PREFIX, root(id)?)) }
    Some(key.to_string())
}
/// The log's settings `now` reads for `key`.
pub fn reads(key: &str, root: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    if key == TELEMETRY { return ["telemetry.share", "telemetry.usage.asked", "onboard.usage"].map(String::from).to_vec() }
    let mut v: Vec<String> = log_key(key, root).into_iter().collect();
    if key.starts_with("bot.tools.") { v.push(crate::present::fleet::prompts::BOT_TOOLS_GATE_KEY.into()) }
    v
}
/// Whether a write of the log's `written` changes what `key` is now.
pub fn touched_by(key: &str, written: &str, root: &dyn Fn(&str) -> Option<String>) -> bool {
    if key == FORWARDING { return written == WEB }
    if key.starts_with("shortcut.") { return written == "keybinds" }
    reads(key, root).iter().any(|k| k == written)
}

/// The value the log's `stored` behaves as: itself in this list's form, or the default when it is unset.
pub fn effective(key: &str, stored: Option<&str>) -> String {
    let Some(s) = spec(key) else { return String::new() };
    if key == "fallback.on" { return if fallback::chain_on(stored) { "on" } else { "off" }.into() }
    if key == budget::ENABLED_KEY { return if budget::enabled(stored.unwrap_or("")) { "on" } else { "off" }.into() }
    let raw = stored.unwrap_or("").trim();
    if raw.is_empty() { return s.default.to_string() }
    if let Some((v, _)) = s.stored.iter().find(|(_, k)| *k == raw) { return v.to_string() }
    match key { budget::DEFAULT_KEY => budget::validate_input(raw).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "off".into()), _ => raw.to_string() }
}
/// What `key` is now, from the log's settings (`get`) and a project's folder (`root`). None for one kept outside the log (outside.rs says).
pub fn now(key: &str, get: &dyn Fn(&str) -> Option<String>, root: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let (s, id, of) = find(key)?;
    if s.place == Place::Outside { return None }
    let text = |k: &str| get(k).unwrap_or_default();
    // two that no single setting says: telemetry is off by any of three, a linked machine's tools follow the gate until answered
    if key == TELEMETRY { return Some(if super::telemetry::off_by(text) { "off" } else { "on" }.into()) }
    if of == Some(Of::Machine) { return Some(if crate::net::machinespage::tools_allowed(&text, id) { "allow" } else { "skip" }.into()) }
    // (a project that is gone has no value: whatever was proposed for it is out of date)
    Some(log_key(key, root).map_or(String::new(), |k| effective(key, get(&k).as_deref())))
}
/// The log's form of a value.
pub fn to_store(s: &Spec, v: &str) -> String { s.stored.iter().find(|(x, _)| *x == v).map_or(v, |(_, k)| k).to_string() }

/// A value as an assistant typed it, in this list's form (`true` is on, `5.00` is 5, a bare host is an https address).
pub fn canon(key: &str, v: &str) -> String {
    let Some(s) = spec(key) else { return v.to_string() };
    let t = v.trim();
    match s.kind {
        Kind::Switch(_) => match t.to_ascii_lowercase().as_str() { "on" | "true" | "1" | "yes" | "enabled" => "on".into(), "off" | "false" | "0" | "no" | "disabled" => "off".into(), _ => t.into() },
        Kind::Whole { .. } => t.parse::<u64>().map_or(t.to_string(), |n| n.to_string()),
        Kind::Choice(_) => if t.is_empty() { s.stored.iter().find(|(_, k)| k.is_empty()).map_or("", |(v, _)| v).to_string() } else { t.to_string() },
        Kind::Text { .. } => {
            // an empty value is how Settings clears one: the word for it here
            if t.is_empty() { return s.stored.iter().find(|(_, k)| k.is_empty()).map_or("", |(v, _)| v).to_string() }
            match key {
                "browser.start" => super::browser_start::normalize(t).unwrap_or_else(|_| t.into()),
                budget::DEFAULT_KEY => budget::validate_input(t).map_or_else(|_| t.into(), |x| if x.is_empty() { "off".into() } else { x }),
                quota::FIVE_HOUR_KEY | quota::WEEKLY_KEY => quota::validate_input(t).map_or_else(|_| t.into(), |x| if x.is_empty() { "off".into() } else { x }),
                "kicad.path" | "freecad.path" | "solidcraft.path" | "tscircuit.path" => crate::files::kicad::ipc::clean_path_input(t),
                k if k.starts_with("sandbox.") && t != "none" => sandbox::lines(t).join("\n"),
                k if k == crate::voice::always::IGNORE => t.split(',').map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", "),
                k if k == crate::voice::cmds::SEND && !matches!(t, "default" | "off") => crate::voice::page::phrases_setting(t).1,
                _ => t.to_string(),
            }
        }
    }
}

/// Whether `v` is one the setting takes.
pub fn takes(key: &str, v: &str, c: &Ctx) -> bool {
    let Some(s) = spec(key) else { return false };
    if key == FORWARDING { return v == "on" } // it stops with Browser access
    match s.kind {
        Kind::Switch(can) => v == "off" || (v == "on" && can),
        Kind::Choice(of) => of.iter().any(|(x, _)| *x == v),
        Kind::Whole { min, max, .. } => v.parse::<u64>().is_ok_and(|n| (min..=max).contains(&n) && n.to_string() == v),
        Kind::Text { ok, .. } => ok(v, c),
    }
}
/// What it takes, as `settings_inspect` says it.
pub fn allowed(s: &Spec) -> Value {
    if s.key == FORWARDING { return json!("on (to stop it, propose web.enabled off)") }
    match s.kind {
        Kind::Switch(true) => json!(["on", "off"]), Kind::Switch(false) => json!(["off"]),
        Kind::Choice(of) => json!(of.iter().map(|(v, _)| *v).collect::<Vec<_>>()),
        Kind::Whole { min, max, .. } => json!(format!("{min}..{max}")),
        Kind::Text { hint, .. } => json!(hint),
    }
}

/// A value as the person reads it.
pub fn shown(key: &str, v: &str) -> String {
    if v.is_empty() { return String::new() }
    let Some(s) = spec(key) else { return v.to_string() };
    match s.kind {
        Kind::Switch(_) => match v { "on" => "On".into(), "off" => "Off".into(), v => v.into() },
        Kind::Choice(of) => of.iter().find(|(x, _)| *x == v).map_or(v, |(_, w)| w).to_string(),
        Kind::Whole { unit, zero, .. } => if v == "0" && !zero.is_empty() { zero.into() } else { format!("{v}{unit}") },
        Kind::Text { .. } => match (key, v) {
            (_, "off") => "Off".into(), (_, "none") => "None".into(),
            ("agent.model" | "text.model", "default") => "Provider default".into(),
            ("person.tz", "auto") => "Automatic".into(), (_, "auto") => "Found automatically".into(), (_, "default") => "Default".into(),
            ("browser.start", "blank") => "Blank page".into(),
            (budget::DEFAULT_KEY, n) => format!("${n}"), (quota::FIVE_HOUR_KEY | quota::WEEKLY_KEY, n) => format!("{n}%"),
            ("mouse.2d" | "mouse.3d", t) => mouse_words(t),
            (crate::push::QUIET, w) => w.replacen('-', "–", 1),
            ("fallback.chain", c) => c.split(',').collect::<Vec<_>>().join(" → "),
            (k, t) if k.starts_with("sandbox.") => t.lines().collect::<Vec<_>>().join(", "),
            (_, t) => t.to_string(),
        },
    }
}
fn mouse_words(t: &str) -> String {
    let mut p = t.split(';'); let base = match p.next() { Some("legacy") => "Legacy", _ => "KiCad" };
    let rest: Vec<String> = p.map(|x| x.replacen('=', ": ", 1)).collect();
    if rest.is_empty() { base.into() } else { format!("{base} ({})", rest.join(", ")) }
}
/// What setting `key` to `v` does beyond the value, "" when that says it all.
pub fn effect(key: &str, v: &str) -> &'static str {
    let Some(s) = spec(key) else { return "" };
    s.effect.iter().find(|(x, _)| *x == v).or_else(|| s.effect.iter().find(|(x, _)| *x == "*")).map_or("", |(_, w)| w)
}
/// A value as an assistant may see it: a start page without the part of its address that may carry a sign-in.
pub fn told(key: &str, v: &str) -> String {
    if key != "browser.start" || !v.contains("://") { return v.to_string() }
    let (scheme, rest) = v.split_once("://").unwrap_or(("https", v));
    let plain = rest.split(['?', '#']).next().unwrap_or("");
    let (host, path) = plain.split_once('/').map_or((plain, None), |(h, p)| (h, Some(p)));
    let host = host.rsplit('@').next().unwrap_or("");
    format!("{scheme}://{host}{}", path.map_or(String::new(), |p| format!("/{p}")))
}
/// A setting's name on the card: what it is of, after it.
pub fn label(key: &str, of: &str) -> String { let l = spec(key).map_or(key, |s| s.label); if of.is_empty() { l.to_string() } else { format!("{l}: {of}") } }

#[cfg(test)]
mod tests {
    use super::*;
    fn caps() -> Value { json!({"claude":["opus","haiku"],"codex":["gpt-5"],"antigravity":["g"],"grok":["g"]}) }
    fn ok(key: &str, v: &str) -> bool { let c = caps(); takes(key, &canon(key, v), &Ctx { caps: &c, provider: "claude", text_provider: "claude" }) }
    fn root(id: &str) -> Option<String> { (id == "p1").then(|| "/srv/alpha".to_string()) }

    #[test] fn every_setting_is_whole_and_its_default_is_a_value_it_takes() {
        let pages: Vec<&str> = crate::present::settings::PAGES.iter().map(|(_, t)| *t).collect();
        let mut seen = std::collections::BTreeSet::new();
        for s in SPECS.iter().chain(FAMILIES.iter().map(|f| &f.spec)) {
            let k = s.key;
            assert!(seen.insert(k), "{k} twice"); assert!(!s.label.is_empty() && pages.contains(&s.page), "{k}: {} is no Settings page", s.page);
            assert!(k == FORWARDING || k == "fallback.chain" || k.starts_with("notify.phone") || ok_spec(s, s.default), "{k} does not take its own default {:?}", s.default);
            assert!(!k.contains([',', '|', ':', ' ']), "{k}: it travels in an answer");
            // each word of the log is one value, and comes back as it
            for (v, kept) in s.stored { assert_eq!(to_store(s, v), *kept, "{k}"); if !k.contains('<') && !kept.is_empty() { assert_eq!(effective(k, Some(kept)), *v, "{k}") } }
            if let Kind::Choice(of) = s.kind { for (v, w) in of { assert!(!w.is_empty(), "{k}={v}"); if !k.contains('<') { assert_eq!(effective(k, Some(&to_store(s, v))), *v, "{k}"); assert_eq!(shown(k, v), *w); } } }
            for (v, w) in s.effect { assert!(w.ends_with('.') && w.len() < 120, "{k}={v}: {w}") }
            if !k.contains('<') { assert_eq!(effective(k, None), s.default, "{k}"); assert!(!shown(k, s.default).is_empty(), "{k}"); }
        }
        for (k, why) in EXCLUDED { assert!(!why.is_empty(), "{k}"); assert!(find(k.trim_end_matches('*')).is_none(), "{k} is excluded and proposable") }
    }
    fn ok_spec(s: &Spec, v: &str) -> bool { let c = caps(); let c = Ctx { caps: &c, provider: "claude", text_provider: "claude" }; match s.kind { Kind::Text { ok, .. } => ok(v, &c), Kind::Choice(of) => of.iter().any(|(x, _)| *x == v), Kind::Whole { min, max, .. } => v.parse::<u64>().is_ok_and(|n| (min..=max).contains(&n)), Kind::Switch(_) => v == "on" || v == "off" } }

    #[test] fn credentials_accounts_and_the_hubs_own_state_are_blocked_and_no_setting_is() {
        for s in SPECS { assert!(!blocked(s.key), "{}", s.key) }
        for f in FAMILIES { let k = format!("{}p1{}", f.head, f.tail); assert!(!blocked(&k), "{k}"); assert_eq!(find(&k).map(|x| x.1), Some("p1"), "{k}") }
        for k in ["push.webhook.secret", "push.webhook.url", "push.ios.token", "account.chosen.t1.claude", "accounts.default.claude", "peer.own.p1", "voice.api_key", "typesafe-api-key", "google.oauth", "enterprise.policy", "session.t1.claude",
            "autosettle.version", "import.v014.ack", "onboard.step", "tok.t.t1", "run.t1", "owner.key", "OPENAI_API_KEY", "vault.x", "telemetry.reset", "device.pair", "web.cookie"] {
            assert!(blocked(k), "{k}");
            assert!(find(k).is_none(), "{k}");
        }
        // a secret's name hidden in one of a family is refused too
        assert!(blocked("shortcut.secret") && blocked("mcp.agents.token"));
        for k in ["", "nope", "sandbox.project..rw", "sandbox.project.p1.nope", "shortcut.a,b", "shortcut.a:b", "shortcut.a b", "ui.theme "] { assert!(find(k).is_none(), "{k:?}") }
    }

    /// A browser approves what it may change, and nothing its policy keeps to the desktop and the phones.
    #[test] fn a_browser_may_approve_what_its_policy_lets_it_change() {
        use crate::data::webpolicy::{policy, Policy};
        for (key, call) in [(WEB, "devices.page.act"), (FORWARDING, "devices.page.act"), (LAN, "devices.page.act"), ("browser.start", "browser.page.act"), ("privacy.streamer", "streamer.set"), ("update.channel", "update.channel"), (TELEMETRY, "telemetry.notice.act"),
            (super::super::autopush::KEY, "viewer.git"), ("voice.engine", "voice.page.act"), (crate::voice::always::ON, "voice.page.act"), (crate::voice::eot::JEV, "voice.page.act"), ("skills.agents.p1", "skill.page.act"), ("bot.tools.m1", "machines.page.act"), ("notify.phone.h1", "notify.page.act"),
            (sandbox::PROFILE, "sandbox.page.act"), ("sandbox.project.p1.rw", "sandbox.page.act"), ("mcp.agents.p1", "mcp.page.act"), (budget::ENABLED_KEY, "limits.set"), ("focus.enabled", "focus.setting.set")] {
            assert_eq!(spec(key).unwrap().native, policy(call, &Value::Null) == Policy::Denied, "{key}: {call} says otherwise");
        }
    }
    #[test] fn values_are_typed() {
        for (k, v) in [("ui.theme", "light"), ("web.enabled", "true"), ("notify.sound.volume", "40"), ("settle.idle.minutes", "0"), ("browser.start", "example.com"), ("task.budget.default_usd", "2.50"), ("task.budget.default_usd", ""),
            ("quota.stop.weekly_pct", "80%"), ("person.tz", "auto"), ("agent.model", "opus"), ("fallback.chain", "claude,codex/gpt-5"), ("mouse.2d", "kicad;wheel=pan"), ("kicad.path", if cfg!(windows) { r"C:\Program Files\KiCad\bin\kicad.exe" } else { "/opt/kicad/bin/kicad" }), ("kicad.path", "auto"), ("solidcraft.path", "io.tangencylabs.solidcraft"), ("solidcraft.path", if cfg!(windows) { r"C:\SolidCraft" } else { "/opt/sc" }),
            ("lan.listen", "192.168.1.4"), ("lan.listen", "off"), ("web.forwarding", "on"), ("notify.quiet", "23:00-06:30"), ("voice.always.words", ""), ("sandbox.profile", "strict"), ("sandbox.rw", "none")] { assert!(ok(k, v), "{k} takes {v:?}") }
        for (k, v) in [("ui.theme", "blue"), ("web.enabled", "maybe"), ("notify.sound.volume", "101"), ("notify.sound.volume", "loud"), ("files.max.mb", "0"), ("files.max.mb", "4001"), ("browser.start", "javascript:alert(1)"), ("task.budget.default_usd", "-1"),
            ("quota.stop.weekly_pct", "100"), ("agent.model", "gpt-5"), ("agent.model", "a b"), ("fallback.chain", ""), ("fallback.chain", "nobody"), ("mouse.2d", "sideways"), ("kicad.path", "bin/kicad"), ("kicad.path", "/a\n/b"), ("kicad.path", "io.tangencylabs.solidcraft"), ("solidcraft.path", "org.example.app"),
            ("lan.listen", "0.0.0.0"), ("lan.listen", "127.0.0.1"), ("lan.listen", "example.com"), ("web.forwarding", "off"), ("notify.quiet", "25:00-06:00"), ("person.tz", "a b"), ("agent.provider", "nobody")] { assert!(!ok(k, v), "{k} refuses {v:?}") }
    }

    #[test] fn a_value_is_read_as_the_hub_behaves() {
        let get = |kv: &'static [(&'static str, &'static str)]| move |k: &str| kv.iter().find(|(x, _)| *x == k).map(|(_, v)| v.to_string());
        let now = |k: &str, kv| now(k, &get(kv), &root);
        assert_eq!(now("web.enabled", &[]).as_deref(), Some("off")); assert_eq!(now("web.enabled", &[("web.enabled", "1")]).as_deref(), Some("on")); assert_eq!(now("web.enabled", &[("web.enabled", "0")]).as_deref(), Some("off"));
        assert_eq!(now("notify.quiet", &[]).as_deref(), Some("22:00-07:00"), "quiet hours are on until they are turned off"); assert_eq!(now("notify.quiet.urgent", &[]).as_deref(), Some("off"));
        assert_eq!(now("telemetry.share", &[("onboard.usage", "off")]).as_deref(), Some("off"));
        assert_eq!(now("eda.project.p1", &[("eda.project./srv/alpha", "tscircuit")]).as_deref(), Some("tscircuit"), "kept by the project's folder");
        assert_eq!(now("eda.project.gone", &[]).as_deref(), Some(""), "a project that is gone has no value");
        assert_eq!(now("mcp.agents.p1", &[]).as_deref(), Some("ask")); assert_eq!(now("mcp.agents.p1", &[("mcp.agents.p1", "allow")]).as_deref(), Some("allow"));
        for k in [FORWARDING, LAN, BLENDER, "notify.phone.h1", "shortcut.send"] { assert_eq!(now(k, &[]), None, "{k}: only the hub's other parts know"); assert_eq!(log_key(k, &root), None) }
    }

    /// The card is drawn from the policy's lean state: a setting it drops, or keeps only the shape of, would look moved.
    #[test] fn the_lean_state_keeps_every_setting_whole() {
        let mut keys: Vec<String> = SPECS.iter().map(|s| s.key.to_string()).collect();
        keys.extend(FAMILIES.iter().map(|f| format!("{}p1{}", f.head, f.tail)));
        let lost: Vec<String> = keys.iter().flat_map(|k| reads(k, &root)).filter(|k| !crate::state::fam::policy::lean_keeps(k)).collect();
        assert!(lost.is_empty(), "{lost:?}");
    }

    #[test] fn an_agent_never_sees_a_sign_in_in_an_address() {
        assert_eq!(told("browser.start", "https://me:pw@example.com/a?key=1#x"), "https://example.com/a"); assert_eq!(told("browser.start", "blank"), "blank"); assert_eq!(told("ui.theme", "dark"), "dark");
    }
}
