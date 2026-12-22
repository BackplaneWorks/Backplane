//! The Settings dialog's rows and the actions that drive it
//! (`flag settings`, `settings-page`, `setting k=v`, `hook-url`, `hook-secret`). A page is a pure function of the state's settings and the session's drafts, listed in `PAGES`
//! only once ported: the menu offers exactly those, so no row is a promise the hub cannot keep. Buttons are the same `{label, action, value, on}` the window draws
//! (screens/settings.rs): a chip is a `setting` action with `key=value`, which sends `setting.set` (settings/set.rs).
use crate::state::State;
use serde_json::{json, Value};
use std::sync::OnceLock;

static VERSION: OnceLock<String> = OnceLock::new();
/// The hub's version, said on the About page (set once when the presenter binds to the hub).
pub fn set_version(v: &str) { let _ = VERSION.set(v.to_string()); }
pub fn version() -> &'static str { VERSION.get().map(String::as_str).unwrap_or("") }

/// The canonical Settings pages (1:1 across GPUI, Web, iOS, Android): single-noun nav labels, full headers on each page.
pub const PAGES: &[(&str, &str)] = &[
    ("general", "General"),
    ("accounts", "Accounts"),
    ("enterprise", "Enterprise"),
    ("notifications", "Notifications"),
    ("agents", "Agents"),
    ("voice", "Voice"),
    ("machines", "Machines"),
    ("editors", "Editors"),
    ("labs", "Labs"),
    ("about", "About"),
];
/// The menu's 3 clean groups, preserving section order.
pub const GROUPS: &[(&str, &[&str])] = &[
    ("App", &["general", "accounts", "enterprise", "notifications"]),
    ("Workspace", &["agents", "voice", "machines", "editors"]),
    ("System", &["labs", "about"]),
];
/// Other names a page is found by in a client's search (`aka` on its menu row, one a line).
const AKA: &[(&str, &[&str])] = &[
    ("general", &["Appearance", "Theme", "Dark", "Light", "Font", "Font size", "Scale", "Text size", "Sidebar", "Thread list", "Tray", "System tray", "Menu bar", "Menu bar icon", "Threads", "Threads and git", "Git", "Worktrees", "Attachments", "Mouse", "Trackpad", "Zoom", "Pan", "Scroll", "Browser", "Start page", "Keyboard", "Shortcuts"]),
    ("accounts", &["AI providers", "Providers", "API keys", "API key", "Token", "Secret", "Secrets", "Credentials", "Usage", "Budget", "Limits", "Spend limit", "Cost cap", "Quota", "Usage reserve", "Ordering", "Buy it", "Order", "Prices", "Failover", "Fallback"]),
    ("enterprise", &["Cloud", "SSO", "Hubs", "Remote hub", "Sync", "Autolink", "Sign in"]),
    ("notifications", &["Time zone", "Webhook", "Quiet hours", "Do not disturb", "DND", "Sleep", "Mute", "Alerts", "Sound"]),
    ("agents", &["Writing", "Model", "Provider", "Thinking", "Titles and commit messages", "Permissions", "Approvals", "Grants", "MCP", "MCP servers", "Skills", "Custom skills", "SKILL.md", "Rules", "Task board", "Assistant", "Bots", "Executive Focus", "Chief of Staff", "Morning Brief", "End-of-Day Sweep", "Focus"]),
    ("voice", &["Ring", "Ring & recordings", "Pebble", "Dictation", "Microphone", "Mic", "Audio", "Speech", "Transcribe"]),
    ("machines", &["Devices", "Web UI", "Phone", "Pair a phone", "QR code", "Browser access", "Paired devices", "Shared files", "Web address", "Proxy", "LAN", "Network", "Tailscale", "Home"]),
    ("editors", &["CAD", "Hardware", "KiCad", "FreeCAD", "SolidCraft", "Mech", "3D", "Viewer", "PCB", "Schematic", "Board", "EDA"]),
    ("labs", &["KiCad Code Mode", "Beta", "Experimental", "Scripts"]),
    ("about", &["About and updates", "Updates", "Version", "Licences", "Privacy", "Telemetry", "Anonymous usage", "Setup", "Developer", "Import from 0.14", "First run", "Network", "Tailscale", "Proxy", "VPN", "Offline", "Firewall"]),
];
fn aka(id: &str) -> String { AKA.iter().find(|(p, _)| *p == id).map_or(String::new(), |(_, a)| a.join("\n")) }
/// The pages for a client's command palette (Ctrl+K "phone", "usage"…): id, title and other names (`aka`), in the menu's order.
pub fn palette_pages() -> Value {
    static CACHED: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        Value::Array(PAGES.iter().map(|(id, title)| json!({"id": id, "title": title, "aka": AKA.iter().find(|(p, _)| p == id).map_or(&[][..], |(_, a)| *a)})).collect())
    });
    CACHED.clone()
}
pub fn group_of(id: &str) -> &'static str { GROUPS.iter().find(|(_, ps)| ps.contains(&id)).map_or("", |(g, _)| *g) }
/// Map any legacy page id to its canonical slug so saved sessions, deep links, and palette shortcuts never break.
pub fn canon(id: &str) -> &str {
    match id {
        "appearance" | "threads" | "mouse" | "git" | "browser" => "general",
        "keys" | "usage" | "ordering" | "limits" | "providers" => "accounts",
        "hubs" => "enterprise",
        "timezone" => "notifications",
        "writing" | "mcp" | "skills" | "rules" | "permissions" => "agents",
        "ring" => "voice",
        "devices" | "web" | "home" => "machines",
        "cad" | "hardware" => "editors",
        "setup" | "privacy" | "network" | "import" | "developer" => "about",
        o => o,
    }
}

pub struct Out { pub patch: Value, pub cmds: Vec<Value> }

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn draft<'a>(session: &'a Value, k: &str) -> &'a str { s(&session["drafts"], k) }
fn set<'a>(st: &'a State, k: &str, dflt: &'a str) -> &'a str { st.settings.get(k).map(String::as_str).unwrap_or(dflt) }
pub fn is_open(session: &Value) -> bool { session["open"]["settings"].as_bool().unwrap_or(false) }
pub fn page(session: &Value) -> &str { let p = canon(draft(session, "@settings.page")); if PAGES.iter().any(|(id, _)| *id == p) { p } else { "" } }

// ---- rows ----
fn btn(label: &str, action: &str, value: &str, on: bool) -> Value { json!({"label": label, "action": action, "value": value, "on": on}) }
fn row(label: &str, note: &str, buttons: Vec<Value>) -> Value {
    let mut r = json!({"label": label, "note": note, "buttons": buttons});
    // a note that is a value (a path, an id, a link, a commit: md/copy.rs) has a copy button in every client
    if crate::md::copy::inline_kind(note).is_some() { r["copy"] = json!(note) }
    r
}
fn row_f(label: &str, note: &str, fields: Vec<Value>, buttons: Vec<Value>) -> Value { json!({"label": label, "note": note, "fields": fields, "buttons": buttons}) }
fn field(name: &str, hint: &str, value: &str) -> Value { json!({"name": name, "hint": hint, "secret": false, "value": value}) }
/// A field for a short value (a time, a code): `w` is about how many characters it holds. The desktop draws a row whose fields all say it on one
/// line, each box that wide, its buttons after them (a row with one long box keeps that box above, the short one beside the buttons); the phones ignore it.
pub fn field_w(name: &str, hint: &str, value: &str, chars: u32) -> Value { let mut f = field(name, hint, value); f["w"] = json!(chars); f }
/// A paragraph that opens a group of rows (what they are about), not a setting: the clients draw it as a heading with its words under it.
fn intro(label: &str, note: &str) -> Value { let mut r = row(label, note, vec![]); r["intro"] = json!(true); r }
/// Mob.set.chips: one button per value, `setting key=value`, lit when it is the current one; the label is the value as VLabel.choice says it ("" is "default",
/// on and off are "On" and "Off" as on every other switch).
fn chips(values: &[&str], cur: &str, key: &str) -> Vec<Value> {
    values.iter().map(|v| btn(match *v { "" => "default", "on" => "On", "off" => "Off", v => chip_word(v) }, "setting", &format!("{key}={v}"), *v == cur)).collect()
}
/// A choice's word as a chip says it, capitalised as "Dark" and "On" beside it are; a program's name ("kicad-cli") or a number as it is.
fn chip_word(v: &str) -> &str {
    match v { "projects" => "Projects", "active" => "Active", "auto" => "Auto", "local" => "Local", "stable" => "Stable", "beta" => "Beta", "nightly" => "Nightly", "native" => "Native", v => v }
}
fn onoff(on: bool) -> &'static str { if on { "on" } else { "off" } }

/// The channel a stored value means, by the rule the updater itself follows (`update::rel::channel`): the unknown is stable.
fn update_channel(raw: &str) -> &'static str { crate::update::rel::channel(raw) }
/// What to say about updates, and whether Check now is offered, from info `update.status` (`update/svc.rs`). One sentence for every client: the phones get it in `update.status`.
pub fn update_line(status: &str) -> (String, bool) {
    let v: Value = serde_json::from_str(status).unwrap_or_default();
    let g = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let (avail, note) = (g("available"), g("note"));
    match g("state").as_str() {
        "" | "package" => ("Updated by its package.".to_string(), false),
        "off" => ("Updates are off on this machine.".to_string(), false),
        "checking" => ("Checking for updates.".to_string(), false),
        "downloading" => (format!("Downloading {avail}."), false),
        "waiting" => (format!("{avail} installs when running turns finish."), false),
        "installing" => (format!("Installing {avail}. Backplane restarts once it is ready."), false),
        "failed" => (if note.is_empty() { "The last update failed.".to_string() } else { note }, true),
        _ => (if note.is_empty() { "Up to date, checked hourly.".to_string() } else { note }, true),
    }
}
fn update_row(version: &str, status: &str) -> Value {
    let (line, check) = update_line(status);
    // waiting on running turns: Update now goes ahead anyway (update.now; the turns continue after the restart)
    let waiting = serde_json::from_str::<Value>(status).map_or(false, |v| v["state"] == "waiting");
    let mut b = if check { vec![btn("Check now", "update-check", "", false)] } else { vec![] };
    if waiting { b.push(btn("Update now", "update-now", "", false)); }
    // "Hub": a desktop client puts its own version beside this row (native/gpui selfupdate.rs), and the two can differ
    row(&format!("Hub: Backplane {version}"), &line, b)
}

/// Settings › Browser: the start page a new or empty Browser tab opens (settings/browser_start.rs, the phones draw the same rows from `browser.page`).
fn browser(st: &State, session: &Value) -> Vec<Value> {
    let typed = session["drafts"]["@f.bstart"].as_str();
    crate::settings::browser_start::rows(set(st, crate::settings::browser_start::KEY, ""), typed, draft(session, "@bstart.err"))
}

fn appearance(st: &State) -> Vec<Value> {
    vec![
        row("Hub default theme", "For the web and devices that follow the hub.", { let cur = set(st, "ui.theme", ""); vec![btn("Dark", "setting", "ui.theme=dark", cur == "dark"), btn("Light", "setting", "ui.theme=light", cur == "light")] }),
        row("Thread list", "", chips(&["projects", "active"], if set(st, "sidebar.view", "") == "active" { "active" } else { "projects" }, "sidebar.view")),
    ]
}

/// Att.mb: files.max.mb clamped to 1..=4000, default 512
fn files_mb(st: &State) -> u64 { set(st, "files.max.mb", "").trim().parse::<u64>().ok().map_or(512, |n| n.clamp(1, 4000)) }
fn url_ok(u: &str) -> bool { (u.starts_with("http://") || u.starts_with("https://")) && u.len() <= 2000 && !u.chars().any(|c| c.is_whitespace() || c.is_control()) }

/// Opt-in Executive Focus / Chief-of-Staff settings (Uberbot extension; off by default).
fn focus_rows(st: &State) -> Vec<Value> {
    prof!("present.settings.focus");
    let enabled = set(st, crate::bots::focus::SETTING_ENABLED, "off") == "on";
    let mut r = vec![row(
        "Executive Focus (Chief of Staff)",
        "Briefs, commitments and an end-of-day sweep from your activity.",
        chips(&["on", "off"], onoff(enabled), crate::bots::focus::SETTING_ENABLED),
    )];
    if enabled {
        let rhythm = match set(st, crate::bots::focus::SETTING_RHYTHM, "adaptive") {
            "manual" => "manual",
            _ => "adaptive",
        };
        let solo = set(st, crate::bots::focus::SETTING_SOLO_CALENDAR, "off") == "on";
        r.push(row(
            "Brief & sweep rhythm",
            "Adaptive follows your activity. Manual runs when asked.",
            chips(&["adaptive", "manual"], rhythm, crate::bots::focus::SETTING_RHYTHM),
        ));
        r.push(row(
            "Solo personal calendar blocks",
            "Blocks with no guests. Email and invites still ask.",
            chips(&["on", "off"], onoff(solo), crate::bots::focus::SETTING_SOLO_CALENDAR),
        ));
    }
    r
}

/// Core thread settings shown on General.
fn threads_core(st: &State) -> Vec<Value> {
    vec![
        row("New threads work in", "Auto gives each thread its own git worktree.",
            chips(&["auto", "local"], if set(st, "thread.env", "auto") == "local" { "local" } else { "auto" }, "thread.env")),
        row("Only threads that need attention", "", chips(&["on", "off"], onoff(crate::present::sections::attention_only(st)), crate::present::sections::ATTENTION)),
        row("Group projects", "", chips(&["on", "off"], onoff(crate::present::sections::groups_on(st)), crate::present::sections::GROUPS)),
        row("Show tray icon", "", chips(&["on", "off"], onoff(set(st, "tray.enabled", "on") != "off"), "tray.enabled")),
        row("Continue after a restart", "", chips(&["on", "off"], onoff(set(st, "restart.continue", "on") != "off"), "restart.continue")),
    ]
}

/// Shared one-click Plan guardrails preset row (Settings > Accounts).
fn plan_guardrails_row(st: &State) -> Value {
    use crate::agents::{budget, quota};
    let q5 = set(st, quota::FIVE_HOUR_KEY, "");
    let qw = set(st, quota::WEEKLY_KEY, "");
    let bdg = set(st, budget::DEFAULT_KEY, "");
    let eff = set(st, quota::TASK_EFFORT_KEY, "");
    let active = quota::active_preset(q5, qw, bdg, eff);
    let btns = vec![
        btn("Small plan (80% · $2 · med)", quota::PRESET_ACTION, "small", active == "small"),
        btn("Balanced (90% · $5 · med)", quota::PRESET_ACTION, "balanced", active == "balanced"),
        btn("Off", quota::PRESET_ACTION, "off", active == "off"),
    ];
    row("Plan guardrails", &quota::guardrails_summary(q5, qw, bdg, eff), btns)
}

/// Power-user thread timers and attachment limits (folded under Advanced on General).
fn threads_adv(st: &State) -> Vec<Value> {
    let idle = set(st, "settle.idle.minutes", "15");
    vec![
        row("Worker grace (minutes)", "Idle workers settle. 0 is never.", chips(&["0", "5", "10", "15", "30", "60"], idle, "settle.idle.minutes")),
        row("Personal grace (minutes)", "Idle personal threads settle. 0 is never.", chips(&["0", "60", "120", "240", "480"], set(st, "settle.personal.minutes", "0"), "settle.personal.minutes")),
        row("Short grace for read conversations", "Read replies use the worker grace.", chips(&["on", "off"], onoff(set(st, "settle.done", "off") == "on"), "settle.done")),
        row("Largest attachment (MB)", "",
            chips(&["128", "512", "1024", "2048", "4000"], &files_mb(st).to_string(), "files.max.mb")),
    ]
}

/// Spend budgets and unattended usage limits (shown on Accounts).
fn limits_rows(st: &State, session: &Value) -> Vec<Value> {
    use crate::agents::{budget, quota};
    let limits_on_row = row(
        "Budgets and limits",
        "Caps swarms, rooms, tasks and unattended runs. Off removes every cap.",
        chips(&["on", "off"], onoff(budget::enabled(set(st, budget::ENABLED_KEY, ""))), budget::ENABLED_KEY),
    );
    let stored_budget = set(st, budget::DEFAULT_KEY, "");
    let cur_budget = budget::parse_usd_nano(stored_budget).map(budget::canonical_usd).unwrap_or_default();
    let typed_budget = if session["drafts"]["@f.tbudget"].is_string() { draft(session, "@f.tbudget") } else { cur_budget.as_str() };
    let budget_err = draft(session, "@tbudget.err");
    let mut budget_row = row_f(
        "Default per-task budget (USD)",
        if budget_err.is_empty() { "Autonomous turns pause here." } else { budget_err },
        vec![field(budget::FIELD, "Off (unlimited)", typed_budget)],
        vec![
            btn("Save", budget::ACTION, "save", false),
            btn("Off", budget::ACTION, "off", cur_budget.is_empty()),
            btn("$5", budget::ACTION, "5", cur_budget == "5"),
            btn("$10", budget::ACTION, "10", cur_budget == "10"),
            btn("$25", budget::ACTION, "25", cur_budget == "25"),
            btn("$50", budget::ACTION, "50", cur_budget == "50"),
        ],
    );
    if !budget_err.is_empty() { budget_row["tone"] = json!("bad"); }
    let cur_task_effort = quota::stored_task_effort(set(st, quota::TASK_EFFORT_KEY, ""));
    let task_effort_row = row(
        "Default subagent effort",
        "When a task names none.",
        vec![
            btn("Inherit", "setting", &format!("{}=", quota::TASK_EFFORT_KEY), cur_task_effort.is_empty()),
            btn("Low", "setting", &format!("{}=low", quota::TASK_EFFORT_KEY), cur_task_effort == "low"),
            btn("Medium", "setting", &format!("{}=medium", quota::TASK_EFFORT_KEY), cur_task_effort == "medium"),
            btn("High", "setting", &format!("{}=high", quota::TASK_EFFORT_KEY), cur_task_effort == "high"),
        ],
    );
    let quota_row = |label: &str, note: &str, key: &str, fld: &str, err_k: &str, act: &str| {
        let cur = quota::parse_pct_stored(set(st, key, "")).map(|n| n.to_string()).unwrap_or_default();
        let fk = format!("@f.{fld}");
        let typed = if session["drafts"][&fk].is_string() { draft(session, &fk) } else { cur.as_str() };
        let err = draft(session, err_k);
        let mut r = row_f(
            label,
            if err.is_empty() { note } else { err },
            vec![field(fld, "Off", typed)],
            vec![
                btn("Save", act, "save", false),
                btn("Off", act, "off", cur.is_empty()),
                btn("50%", act, "50", cur == "50"),
                btn("75%", act, "75", cur == "75"),
                btn("80%", act, "80", cur == "80"),
                btn("90%", act, "90", cur == "90"),
            ],
        );
        if !err.is_empty() { r["tone"] = json!("bad"); }
        r
    };
    let q5h_row = quota_row(
        "Unattended 5-hour usage stop (%)",
        "",
        quota::FIVE_HOUR_KEY,
        quota::FIVE_HOUR_FIELD,
        "@q5h.err",
        quota::FIVE_HOUR_ACTION,
    );
    let qwk_row = quota_row(
        "Unattended weekly usage stop (%)",
        "",
        quota::WEEKLY_KEY,
        quota::WEEKLY_FIELD,
        "@qwk.err",
        quota::WEEKLY_ACTION,
    );
    // what is set by hand, said on the shut fold: the budget, then the two stops
    let pct = |k: &str| quota::parse_pct_stored(set(st, k, "")).map(|n| format!("{n}%"));
    let mut sum: Vec<String> = budget::parse_usd_nano(stored_budget).map(budget::format_cap).into_iter().collect();
    sum.extend(pct(quota::FIVE_HOUR_KEY)); sum.extend(pct(quota::WEEKLY_KEY));
    vec![limits_on_row, plan_guardrails_row(st), fold("Custom limits", &if sum.is_empty() { "Off".to_string() } else { sum.join(" · ") }), adv(budget_row), adv(task_effort_row), adv(q5h_row), adv(qwk_row)]
}
/// Settings > Notifications' webhook (under Advanced).
fn webhook(st: &State, session: &Value) -> Vec<Value> {
    let url = if session["drafts"]["@f.whurl"].is_string() { draft(session, "@f.whurl") } else { set(st, "push.webhook.url", "") };
    let sec = if session["drafts"]["@f.whsec"].is_string() { draft(session, "@f.whsec") } else { set(st, "push.webhook.secret", "") };
    let bad = draft(session, "@hook.err") == "bad";
    vec![
        fold("Webhook", if set(st, "push.webhook.url", "").is_empty() { "Off" } else { "On" }),
        { let mut r = row_f("Address", if bad { "Enter an http or https URL." } else { "Empty is off." }, vec![field("whurl", "https://example.com/hook", url)], vec![btn("Save", "hook-url", "", false)]); if bad { r["tone"] = json!("bad") } r },
        row_f("Secret file", "Signs each request. Empty uses the default.", vec![field("whsec", "Path to the secret file", sec)], vec![btn("Save", "hook-secret", "", false)]),
    ]
}

/// Git design-commit settings (under Advanced on General).
fn git(st: &State) -> Vec<Value> {
    vec![row("Push commits to the remote automatically", "",
        chips(&["on", "off"], onoff(crate::settings::autopush::on(set(st, crate::settings::autopush::KEY, ""))), crate::settings::autopush::KEY)),
        row("Keep Backplane's commits off my branch", "They go to refs/backplane.",
        chips(&["on", "off"], onoff(crate::settings::offbranch::on(set(st, crate::settings::offbranch::KEY, ""))), crate::settings::offbranch::KEY))]
}

/// The quiet window's two ends as `(from, to)`: the setting's own, else the default; None when quiet hours are off.
pub fn quiet_ends(st: &State) -> Option<(String, String)> { quiet_ends_of(set(st, crate::push::QUIET, "")) }
/// `quiet_ends` from the setting's value `raw` (empty: the default).
fn quiet_ends_of(raw: &str) -> Option<(String, String)> {
    let raw = raw.trim();
    let spec = if raw.is_empty() { crate::push::QUIET_DEFAULT } else { raw };
    let (a, b) = spec.split_once('-')?; crate::push::window(spec)?; Some((a.trim().to_string(), b.trim().to_string()))
}
/// What Save on quiet hours writes from the two boxes as sent, `saved` being the setting `notify.quiet` now: a box sent empty is as it is
/// (the saved end, else the default's: a client sends the box the person did not touch empty), and both empty change nothing (`Ok(None)`).
/// Err, in the person's words, when a typed time is not HH:MM, 24 hours, or the two ends are the same.
pub fn quiet_save(saved: &str, from: &str, to: &str) -> Result<Option<String>, &'static str> {
    const BAD: &str = "Quiet hours are HH:MM to HH:MM, 24 hours, and not the same time twice.";
    let (from, to) = (from.trim(), to.trim());
    if from.is_empty() && to.is_empty() { return Ok(None) }
    let (a, b) = quiet_ends_of(saved).or_else(|| quiet_ends_of("")).ok_or(BAD)?;
    quiet_spec(if from.is_empty() { &a } else { from }, if to.is_empty() { &b } else { to }).map(Some).ok_or(BAD)
}
/// What `notify.quiet` may become from two typed times: `HH:MM-HH:MM` the push gate reads, else None (the page says so).
pub fn quiet_spec(from: &str, to: &str) -> Option<String> {
    let ok = |t: &str| t.len() == 5 && t.as_bytes()[2] == b':';
    let (from, to) = (from.trim(), to.trim());
    (ok(from) && ok(to)).then(|| format!("{from}-{to}")).filter(|s| crate::push::window(s).is_some())
}

/// Settings > Notifications: which alerts reach the person (the hub decides each one: `state/turnend.rs`), and what the phones' push may do: quiet hours, whether an
/// urgent ask passes them, and each phone's mute. `info["push.devices"]` is the hub's list of phones that hear a push (`push::devices_info`): `[{h, name, mute}]`, `h` a
/// handle that is not the token. Every client draws these rows (the desktop through the presenter, the phones through `notify.page`).
pub fn notifications(st: &State, session: &Value, info: &Value) -> Vec<Value> {
    let mut v = vec![head("Notify me for")];
    for (kind, name, note) in [("needs", "Needs me", "Approvals and questions."),
        ("settled", "Settled", "Done, failed or merged."),
        ("reminders", "Reminders", ""), ("all", "Everything", "Every turn that ends.")] {
        let on = match set(st, &format!("notify.{kind}"), "") { "on" => true, "off" => false, _ => kind != "all" };
        v.push(row(name, note, chips(&["on", "off"], onoff(on), &format!("notify.{kind}"))));
    }
    let sound = crate::push::sound_on(st.settings.get(crate::push::SOUND).map(String::as_str));
    let mut sound_btns = chips(&["on", "off"], onoff(sound), crate::push::SOUND);
    sound_btns.push(btn("Test sound", "notify-sound-test", "", false));
    v.push(row("Notification sounds", "", sound_btns));
    v.push(row("Phones", "Push alerts pause while the thread is open.", vec![]));
    let ends = quiet_ends(st);
    v.push(row("Quiet hours", "",
        vec![btn("On", "notify-quiet", "on", ends.is_some()), btn("Off", "notify-quiet", "off", ends.is_none())]));
    if let Some((from, to)) = ends {
        let f = if session["drafts"]["@f.qfrom"].is_string() { draft(session, "@f.qfrom").to_string() } else { from };
        let t = if session["drafts"]["@f.qto"].is_string() { draft(session, "@f.qto").to_string() } else { to };
        let bad = draft(session, "@quiet.err").split_once('\u{1f}').map_or(false, |(a, b)| quiet_save(set(st, crate::push::QUIET, ""), a, b).is_err());
        let mut r = row_f("Quiet from and until", if bad { "Use 24-hour HH:MM (start and end must differ)." } else { "" }, vec![field_w("qfrom", "From, 22:00", &f, 6), field_w("qto", "Until, 07:00", &t, 6)], vec![btn("Save", "notify-quiet", "save", false)]);
        if bad { r["tone"] = json!("bad") }
        v.push(r);
    }
    let urgent = set(st, crate::push::QUIET_URGENT, "") == "on";
    v.push(row("Urgent asks come through", "Approvals that block an agent.", chips(&["on", "off"], onoff(urgent), crate::push::QUIET_URGENT)));
    let devices = info["push.devices"].as_str().and_then(|d| serde_json::from_str::<Vec<Value>>(d).ok()).unwrap_or_default();
    if devices.is_empty() { v.push(row("iPhones that hear a push", "None registered yet.", vec![])) }
    for d in &devices {
        let (h, mute) = (s(d, "h"), d["mute"] == true);
        v.push(row(s(d, "name"), if mute { "Muted (urgent asks only)." } else { "Hears alerts." },
            vec![btn("hears", "notify-mute", &format!("{h}=off"), !mute), btn("muted", "notify-mute", &format!("{h}=on"), mute)]));
    }
    v
}

/// Settings > Setup, its Developer section (under Advanced): replay what a new person sees. Both act on the hub's settings, so every client sees the result.
fn developer(st: &State) -> Vec<Value> {
    vec![row("Replay first run", "Clears setup's progress and starts it again.", vec![btn("Replay setup", "ob-replay", "", true)]),
         row("Star suggestion", &crate::state::fam::star::standing(set(st, crate::state::fam::star::KEY, "")), vec![btn("Show it now", "dev-star", "", false)])]
}
/// Settings > About and updates, after the updates: what this window's Browser tab is and where the open-source notices are (the update row
/// above says the hub's version).
fn about(info: &Value) -> Vec<Value> {
    let mut r = vec![];
    // what this window's Browser tab is (a desktop client says; a phone says nothing)
    match info["client"]["browser"].as_str() {
        Some("frames") => r.push(adv(row("Browser", "Frame mode: hub browser renders pages.", vec![]))),
        Some("cef") => r.push(adv(row("Browser", "Embedded Chromium in this window.", vec![]))),
        _ => {}
    }
    // where the third-party notices are (licenses/ beside the programs, in every release archive): a desktop client names its own and opens it;
    // any other client is told the hub's
    match info["client"]["licenses"].as_str().filter(|p| !p.is_empty()) {
        Some(p) => r.push(row("Open-source notices", "", vec![btn("Open folder", "open-licenses", "", false)])),
        None => if let Some(p) = licenses_dir() { r.push(row("Open-source notices", &format!("In {} on the hub's machine.", p.display()), vec![])) },
    }
    r
}
/// licenses/ beside the hub's own program, when this install has it (every release archive does; a dev build may not)
fn licenses_dir() -> Option<std::path::PathBuf> {
    let me = std::env::current_exe().ok()?; let me = std::fs::canonicalize(&me).unwrap_or(me);
    let d = me.parent()?.join("licenses"); d.join("README.md").is_file().then_some(d)
}

/// Settings > Agents > Sandbox: the OS sandbox agent CLIs start in (agents/sandbox/view.rs decides every row; `sandbox.page` gives the phones and the web client the same).
/// What this machine can enforce is the probe's answer in the hub's info (`sandbox.caps`); until it is there the page says it is checking.
fn sandbox(st: &State, session: &Value, info: &Value) -> Vec<Value> {
    use crate::agents::sandbox::view;
    let caps = info[view::INFO].as_str().and_then(|t| serde_json::from_str::<Value>(t).ok()).and_then(|v| view::caps_from(&v));
    let home = std::path::PathBuf::from(crate::plat::dirs::home_or_empty());
    let mut projects: Vec<(String, String)> = st.projects.iter().filter(|(_, p)| !p.removed).map(|(id, p)| (id.clone(), p.title.clone())).collect();
    projects.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));
    let get = |k: &str| set(st, k, "").to_string();
    let typed = |k: &str| if k.ends_with(".err") { String::new() } else { draft(session, &format!("@f.{k}")).to_string() };
    view::rows(&get, &view::Page { caps: caps.as_ref(), projects: &projects, home: &home, draft: &typed })
}

const PROVIDERS: &[&str] = &["claude", "codex", "grok", "muse", "antigravity", "opencode", "pi", "omp"];
/// Collect all model ids for `prov` (default sentinel first, deduplicated, no artificial truncation cap),
/// keeping `current` in the list when `keep_current` is true.
fn model_ids<'a>(models: &'a Value, prov: &str, default_val: &'a str, current: &'a str, keep_current: bool) -> Vec<&'a str> {
    let mut ids: Vec<&'a str> = vec![default_val];
    for id in models[prov].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !id.is_empty() && id != "default" && !ids.contains(&id) {
            ids.push(id);
        }
    }
    if keep_current && !current.is_empty() && !ids.contains(&current) {
        ids.push(current);
    }
    ids
}
/// Searchable dropdown metadata (`select`) for a Settings model row so large provider catalogs (e.g. Pi) are
/// scrollable and filterable without rendering a wall of chips.
fn model_select(id: &str, key: &str, current: &str, ids: &[&str], labels: &Value) -> Value {
    let current_label = if current.is_empty() { "default" } else { current };
    let options: Vec<Value> = ids.iter().map(|&m| {
        let lbl = if m.is_empty() { "default" } else { m };
        let note = labels[lbl].as_str().unwrap_or("");
        let mut o = json!({"value": format!("{key}={m}"), "label": lbl});
        if !note.is_empty() && note != lbl { o["note"] = json!(note); }
        o
    }).collect();
    json!({
        "id": id,
        "action": "setting",
        "current": format!("{key}={current}"),
        "currentLabel": current_label,
        "placeholder": "Search models",
        "options": options,
    })
}
/// Settings > Agents, as far as the hub knows it: the default provider and model for new threads and thinking. The page adds the failover order (`fallback`) and the writing model (`writing`) under it, both under Advanced.
fn agents(st: &State, info: &Value) -> Vec<Value> {
    let models: Value = info["models"].as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null);
    let prov = set(st, "agent.provider", "claude");
    let cli = models["about"][prov]["cli"].as_str().unwrap_or("");
    let raw_model = set(st, "agent.model", "");
    let model_clean = crate::settings::models::sanitize_model(prov, raw_model, models.is_object().then_some(&models));
    let model = model_clean.as_str();
    let updates = agent_updates(&models, info);
    let ids = model_ids(&models, prov, "", model, true);
    let labels = &models["about"][prov]["labels"];
    let label = labels[if model.is_empty() { "default" } else { model }].as_str().unwrap_or("");
    let mut model_row = row("Model", if label == model { "" } else { label }, chips(&ids, model, "agent.model"));
    model_row["select"] = model_select("agent-model", "agent.model", model, &ids, labels);
    vec![
        head("New threads"),
        row("Provider", &if !super::keys::is_installed(&models, prov) { format!("{prov} is not installed") } else if cli.contains("--version failed") || cli.starts_with('/') { String::new() } else { cli.to_string() }, chips(PROVIDERS, prov, "agent.provider")),
        model_row,
    ].into_iter().chain(updates).chain([
        row("Bots: infinite context (beta)", "", chips(&["on", "off"], onoff(set(st, "recall.bots", "off") == "on"), "recall.bots")),
        row("Show thinking", "", chips(&["on", "off"], set(st, "agent.thinking", "off"), "agent.thinking")),
    ]).collect()
}
/// Settings > Agents: a row for each installed agent CLI older than Backplane supports (settings/agent_versions.rs), with its Update button (the CLI's own updater,
/// run as setup's installs are: `onboard.install {tool: "update:<agent>"}`) and how the update goes.
fn agent_updates(models: &Value, info: &Value) -> Vec<Value> {
    let installs: Value = info["onboard.installs"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
    crate::settings::agent_versions::TABLE.iter().filter_map(|t| {
        let sup = &models["about"][t.id]["support"];
        let key = format!("update:{}", t.id); let run = &installs[key.as_str()]; let state = run["state"].as_str().unwrap_or("");
        if sup["state"] != "old" && state != "done" && state != "running" { return None }
        let label = format!("Update {}", t.title);
        Some(match state {
            "running" => row(&label, &format!("Updating. {}", run["note"].as_str().filter(|n| !n.is_empty()).unwrap_or("Starting.")), vec![]),
            "failed" => { let mut r = row(&label, &format!("The update did not finish: {}.", run["note"].as_str().unwrap_or("").trim_end_matches('.')), vec![btn("Try again", "agent-update", t.id, true)]); r["tone"] = json!("warn"); r }
            "done" if sup["state"] != "old" => row(&label, "Updated.", vec![]),
            _ => { let mut r = row(&label, &format!("{} {} is installed; Backplane needs {} or newer.", t.title, sup["version"].as_str().unwrap_or(""), t.min), vec![btn("Update", "agent-update", t.id, true)]); r["tone"] = json!("warn"); r }
        })
    }).collect()
}

fn ordering(st: &State) -> Vec<Value> {
    let enabled = set(st, "order.enabled", "on") != "off";
    let mut v = vec![
        row("Ordering", "", chips(&["on", "off"], onoff(enabled), "order.enabled")),
    ];
    // telemetry off: no estimate is sent whatever the switch says (settings/fab.rs), so the row shows it off, as it does without Ordering
    let tel_off = crate::settings::telemetry::off_by(|k| set(st, k, "").to_string());
    if !enabled { v.push(row("Price estimates", "Requires Ordering.", vec![])); }
    else if tel_off { v.push(row("Price estimates", "Off while telemetry is off.", vec![])); }
    else { v.push(row("Price estimates", "Sends size, layers and finish, never files.", chips(&["on", "off"], onoff(set(st, "order.estimates", "on") != "off"), "order.estimates"))); }
    v
}

/// Settings > About and updates, its first rows: the hub's version with what its updater is doing (Check now, Update now), the channel it follows,
/// the one-click fleet update card, and the silent idle-safe background auto-update toggles + status log.
fn updates(st: &State, info: &Value) -> Vec<Value> {
    let version = VERSION.get().map(String::as_str).unwrap_or("");
    let mut r = vec![
        update_row(version, info["update.status"].as_str().unwrap_or("")),
        row("Update channel", "", chips(&["stable", "beta", "nightly"], update_channel(set(st, "update.channel", "stable")), "update.channel")),
    ];
    let fleet_snap: Value = info["fleet.update"].as_str().and_then(|raw| serde_json::from_str(raw).ok()).unwrap_or(Value::Null);
    let running = fleet_snap["running"].as_bool().unwrap_or(false);
    let fleet_summary = &fleet_snap["summary"];
    let fleet_note = if running {
        let done = fleet_summary["doneItems"].as_u64().unwrap_or(0);
        let total = fleet_summary["totalItems"].as_u64().unwrap_or(0);
        if total > 0 { format!("Updating fleet ({done} of {total} done)…") } else { "Updating fleet…".into() }
    } else if fleet_snap["finishedAt"].as_u64().unwrap_or(0) > 0 {
        let mut parts = Vec::new();
        let u = fleet_summary["updated"].as_u64().unwrap_or(0);
        let ok = fleet_summary["upToDate"].as_u64().unwrap_or(0);
        let off = fleet_summary["offlineMachines"].as_u64().unwrap_or(0);
        let fail = fleet_summary["failed"].as_u64().unwrap_or(0);
        if u > 0 { parts.push(format!("{u} updated")); }
        if ok > 0 { parts.push(format!("{ok} up to date")); }
        if off > 0 { parts.push(format!("{off} offline")); }
        if fail > 0 { parts.push(format!("{fail} failed")); }
        if parts.is_empty() { "Last fleet update finished.".into() } else { format!("Last run: {}.", parts.join(" · ")) }
    } else {
        "Backplane and agent CLIs, on every paired machine.".into()
    };
    r.push(row(
        "Fleet updates",
        &fleet_note,
        if running {
            vec![btn("Open Machines", "settings-page", "machines", false), btn("Cancel", "fleet-update-cancel", "", false)]
        } else {
            vec![btn("Update all machines & providers", "fleet-update-start", "", false), btn("Open Machines", "settings-page", "machines", false)]
        },
    ));

    r.push(head("Silent background auto-updates"));
    let app_on = crate::update::fleet::silent_app_on(set(st, crate::update::fleet::SETTING_SILENT_APP, "on"));
    let prov_on = crate::update::fleet::silent_providers_on(set(st, crate::update::fleet::SETTING_SILENT_PROVIDERS, "off"));
    let peers_on = crate::update::fleet::silent_peers_on(set(st, crate::update::fleet::SETTING_SILENT_PEERS, "on"));
    r.push(row(
        "Backplane silent auto-update",
        "Restarts only when idle.",
        chips(&["on", "off"], onoff(app_on), crate::update::fleet::SETTING_SILENT_APP),
    ));
    r.push(row(
        "Providers silent auto-update",
        "Agent CLIs, when idle.",
        chips(&["on", "off"], onoff(prov_on), crate::update::fleet::SETTING_SILENT_PROVIDERS),
    ));
    r.push(if prov_on {
        row(
            "Include paired machines",
            "",
            chips(&["on", "off"], onoff(peers_on), crate::update::fleet::SETTING_SILENT_PEERS),
        )
    } else {
        row(
            "Include paired machines",
            "Requires Providers silent auto-update.",
            vec![],
        )
    });
    let summary_line = fleet_snap["silent"]["summaryLine"].as_str().unwrap_or("").to_string();
    let has_hist = fleet_snap["silent"]["history"].as_array().is_some_and(|a| !a.is_empty());
    let last_chk = fleet_snap["silent"]["lastCheckedAt"].as_u64().unwrap_or(0);
    let mut status_lines = vec![if has_hist && last_chk > 0 {
        format!(
            "Last checked {} · next check in ~6 h",
            crate::update::fleet::format_ago(crate::hub::now_ms() / 1000, last_chk)
        )
    } else if !summary_line.is_empty() {
        summary_line
    } else if !app_on && !prov_on {
        "Silent background auto-updates are off.".to_string()
    } else {
        "Enabled · waiting for first idle check.".to_string()
    }];
    let fmt_v = |v: &str| {
        let t = v.trim();
        if t.is_empty() { String::new() } else if t.starts_with('v') || !t.chars().next().is_some_and(|c| c.is_ascii_digit()) { t.to_string() } else { format!("v{t}") }
    };
    if let Some(hist) = fleet_snap["silent"]["history"].as_array() {
        for h in hist.iter().take(4) {
            let outcome = match h["outcome"].as_str().unwrap_or("") {
                "updated" => "Updated",
                "deferred" => "Deferred",
                "failed" => "Failed",
                _ => "Checked",
            };
            let target = h["target"].as_str().unwrap_or("");
            let ov = fmt_v(h["oldVersion"].as_str().unwrap_or(""));
            let nv = fmt_v(h["newVersion"].as_str().unwrap_or(""));
            let delta = if !ov.is_empty() && !nv.is_empty() && ov != nv { format!(" {ov} → {nv}") } else { String::new() };
            let where_m = h["machine"].as_str().filter(|s| !s.is_empty()).map(|m| format!(" · {m}")).unwrap_or_default();
            let extra = h["note"].as_str().filter(|n| !n.is_empty() && matches!(outcome, "Deferred" | "Failed")).map(|n| format!(" — {n}")).unwrap_or_default();
            status_lines.push(format!("{outcome} · {target}{delta}{where_m}{extra}"));
        }
    }
    let first = if status_lines.len() > 1 { status_lines.remove(0) } else { String::new() };
    if !first.is_empty() { r.push(fold("Update log", &first)); }
    let mut status_row = row("Silent update log", &status_lines.join("\n"), vec![]);
    if !first.is_empty() { status_row = adv(status_row); }
    if fleet_snap["silent"]["history"].as_array().is_some_and(|a| !a.is_empty()) {
        status_row["silentHistory"] = fleet_snap["silent"]["history"].clone();
    }
    r.push(status_row);
    r
}
/// Settings > About and updates, its Network section: what the hub reports of Tailscale, the pairing link, and what the always-on Boat hub costs.
fn net(info: &Value) -> Vec<Value> {
    let i = |k: &str| info[k].as_str().unwrap_or("");
    let told = if !i("tailscale").is_empty() { i("tailscale") } else if i("tailnet") == "off" || i("tailnet").is_empty() { "off" } else if i("pair").is_empty() { "unavailable" } else { "reachable" };
    let state = match told { "reachable" => i("tailnet"), "unavailable" => "not connected", t => t };
    let note = match told {
        "off" => format!("Listening on {} only: started with --no-tailscale.", i("listen")),
        "reachable" => "Also on your tailnet: your own devices get in, others need the pairing token.".to_string(),
        "unavailable" => format!("Listening on {} only. Sign in to Tailscale, then restart Backplane.", i("listen")),
        _ => "Looking for Tailscale.".to_string(),
    };
    let link = i("pair");
    let mut rows = vec![
        row(&format!("Tailscale: {state}"), &note, vec![]),
        // no tailnet link: pairing still works on the local network or this computer, from Devices (where the links are made since 0.15)
        if link.is_empty() { row("Pairing link", PAIR_ELSEWHERE, vec![btn("Devices", "settings-page", "devices", false)]) } else { row("Pairing link", link, vec![]) },
    ];
    rows.extend(tailscale_serve_401_rows(info));
    rows.extend(boat_hub_rows(i("boathub.cost"), crate::hub::now_ms() / 1000));
    rows
}

fn hours(h: f64) -> String { let n = h.round() as i64; if n.abs() >= 1000 { format!("{},{:03}", n / 1000, (n % 1000).abs()) } else if h < 10.0 { format!("{h:.1}") } else { n.to_string() } }
fn ago(s: u64) -> String { match s { 0..=89 => "just now".into(), 90..=5399 => format!("{} min ago", (s + 30) / 60), 5400..=129_599 => format!("{} h ago", (s + 1800) / 3600), _ => format!("{} days ago", (s + 43_200) / 86_400) } }
/// Settings, About and updates, its Network section: what the always-on Boat hub costs (info `boathub.cost`, one JSON line from `scripts/boat-hub.sh cost --save`, docs/BOAT-HUB.md),
/// and a warning when the plan's hours will not last to the period's end at this rate: `warn` below twice what the box still needs (or a tenth
/// of the plan), `bad` below what it needs; a measurement over a day old says so. No line, no rows.
pub fn boat_hub_rows(raw: &str, now_s: u64) -> Vec<Value> {
    let Ok(c) = serde_json::from_str::<Value>(raw) else { return vec![] };
    let f = |k: &str| c[k].as_f64().unwrap_or(0.0);
    let (rate, left, plan, mult) = (f("rate_hour"), f("plan_hours_left"), f("plan_hours"), if f("multiplier") > 0.0 { f("multiplier") } else { 1.0 });
    let (end, measured) = (c["period_end_s"].as_u64().unwrap_or(0), c["measured"].as_u64().unwrap_or(0));
    let mut note = format!("${rate:.3} an hour, ${:.2} a month around the clock. {} h so far (${:.2}).", rate * 720.0, hours(f("used_hours")), f("used_dollars"));
    if plan > 0.0 { note.push_str(&format!(" Plan: {} of {} h left.", hours(left), hours(plan))); }
    if measured > 0 { note.push_str(&format!(" Measured {}.", ago(now_s.saturating_sub(measured)))); }
    let name = c["box"].as_str().unwrap_or("Cloud VM");
    let kind = c["type"].as_str().unwrap_or("");
    let mut v = vec![row(&format!("Always-on hub: {name}{}", if kind.is_empty() { String::new() } else { format!(" ({kind})") }), &note, vec![])];
    // what the box still needs this period, in plan hours (a small box counts half)
    let need = if end > now_s { (end - now_s) as f64 / 3600.0 * mult } else { 0.0 };
    if plan > 0.0 {
        if left < need { v.push(row_tone("Hosting plan hours run out", &format!("{} h left, the always-on hub needs {} h to the end of the period. Add hours or the hub stops when they run out.", hours(left), hours(need)), "bad")) }
        else if left < (need * 2.0).max(plan * 0.1) { v.push(row_tone("Hosting plan hours running low", &format!("{} h left; the always-on hub needs {} h to the end of the period, and builds use the same hours.", hours(left), hours(need)), "warn")) }
    }
    if measured > 0 && now_s.saturating_sub(measured) > 26 * 3600 { v.push(row_tone("Cloud VM cost not measured", &format!("Last measured {}. Refresh from desktop.", ago(now_s - measured)), "warn")) }
    v
}

/// The pairing row (About and updates, Network) when the hub has no tailnet link: where links are made now.
pub const PAIR_ELSEWHERE: &str = "Create a pairing link for tailnet, local network, or this computer.";
/// What a device invitation says when every address it names is this computer's own (`localOnly`): a phone that scans it opens 127.0.0.1 on itself.
pub const LOCAL_DEVICE: &str = "This link names only this computer (127.0.0.1): a phone or another computer cannot reach it. Start the hub with Tailscale on, or on an address they can reach, then make a new link.";
/// The same for a machine invite (`bp1:<url>:<peer>:<secret>`) whose address is this computer's own.
pub const LOCAL_MACHINE: &str = "This invite names only this computer (127.0.0.1): another computer cannot reach it. Start the hub with Tailscale on, or set BACKPLANE_URL to an address the other machine can reach, then make a new invite.";
/// An http(s) origin on this computer only: localhost, 127.x, [::1].
pub fn loopback(url: &str) -> bool {
    let r = url.trim().strip_prefix("http://").or_else(|| url.trim().strip_prefix("https://")).unwrap_or("");
    r.starts_with("localhost") || r.starts_with("127.") || r.starts_with("[::1]")
}
/// A machine invite whose address is loopback: the url is what `bp1:` holds before its last two fields (peer, secret).
pub fn loopback_invite(invite: &str) -> bool {
    invite.strip_prefix("bp1:").and_then(|r| r.rsplitn(3, ':').nth(2)).map_or(false, loopback)
}
fn row_tone(label: &str, note: &str, tone: &str) -> Value { let mut r = row(label, note, vec![]); r["tone"] = json!(tone); r }

fn tailscale_serve_401_rows(info: &Value) -> Vec<Value> {
    let raw = info["tailscale.serve401"].as_str().unwrap_or("");
    if raw.is_empty() { return vec![] }
    let Ok(v) = serde_json::from_str::<Value>(raw) else { return vec![] };
    if v["blocked"] != true { return vec![] }
    let labels = |key: &str| -> Vec<String> {
        v[key].as_array().into_iter().flatten()
            .filter_map(|x| x["label"].as_str().map(str::to_owned))
            .collect()
    };
    let legacy = labels("backplaneLegacy");
    let third = labels("thirdParty");
    let cleanup = v["cleanupCommand"].as_str().filter(|s| !s.is_empty()).unwrap_or("sudo tailscale serve --https=<port> off");
    let mut parts = vec!["Tailscale 1.106+ blocks non-root HTTPS updates while a filesystem path or unix: handler exists.".to_string()];
    if !legacy.is_empty() { parts.push(format!("Backplane legacy: {}.", legacy.join(", "))); }
    if !third.is_empty() { parts.push(format!("Other handler(s): {}.", third.join(", "))); }
    if let Some(err) = v["lastError"].as_str().filter(|s| !s.trim().is_empty()) {
        parts.push(format!("Last attempt: {}.", err.trim()));
    }
    let mut buttons = Vec::new();
    if !legacy.is_empty() && third.is_empty() {
        buttons.push(btn("Fix Tailscale HTTPS", "device-tailscale-fix", "legacy", false));
    } else if !legacy.is_empty() && !third.is_empty() {
        buttons.push(btn("Fix Backplane legacy", "device-tailscale-fix", "legacy", false));
        buttons.push(btn("Clear all & fix HTTPS", "device-tailscale-fix", "all", false));
    } else if !third.is_empty() {
        buttons.push(btn("Clear all & fix HTTPS", "device-tailscale-fix", "all", false));
    }
    buttons.push(btn("Copy command", "copy", cleanup, false));
    let mut r = row("Tailscale HTTPS blocked (401)", &parts.join(" "), buttons);
    r["tone"] = json!("warn");
    vec![r]
}

fn web_ui(st: &State, info: &Value) -> Vec<Value> {
    let status: Value = info["web.status"].as_str().and_then(|v| serde_json::from_str(v).ok()).unwrap_or(Value::Null);
    let enabled = set(st, "web.enabled", "") == "1";
    let mut rows = tailscale_serve_401_rows(info);
    let reason = status["reason"].as_str().unwrap_or("Browser access requires a verified Tailscale HTTPS connection.");
    let available = status["available"] == true;
    let buttons = if enabled || available || status["canEnable"] == true {
        vec![btn(if enabled { "Turn off" } else { "Turn on" }, "device-web-access", if enabled { "0" } else { "1" }, false)]
    } else { vec![] };
    rows.push(row("Browser access", if available { "Pair a browser over HTTPS on your tailnet. A paired browser can use the terminal." } else { reason }, buttons));
    if status["operatorRequired"] == true {
        let command = status["operatorCommand"].as_str().unwrap_or(r#"sudo tailscale set --operator="$(id -un)""#);
        let note = status["operatorNote"].as_str().unwrap_or("This user can manage Tailscale on this computer without sudo.");
        rows.push(row("Run once in your terminal", command, vec![btn("Copy", "copy", command, false)]));
        rows.push(row("Operator permission", note, vec![]));
    }
    if enabled && !available {
        if let Some(command) = status["command"].as_str() {
            rows.push(row("Set up private HTTPS forwarding", command, vec![btn("Set up forwarding", "device-web-setup", command, false)]));
        }
    }
    if enabled && available {
        if let Some(address) = status["address"].as_str() {
            let mut link = row("Web address", address, vec![]);
            link["qr"] = json!(crate::net::qr::text(address).lines().collect::<Vec<_>>());
            rows.push(link);
        }
    }
    rows
}

/// Settings → Devices: Add a device, the paired devices, the local network addresses the hub was let answer on, and the pairing
/// links (net/pairing.rs `Registry::list` with `lan` and `host`, put in `info.devices` by the presenter's caller: `routes::AuthRoutes::devices`).
/// An invitation made here (`device-invite`, kept in the draft `@invite`) carries every address it can be shown with (net/plan.rs): the
/// person picks Tailscale, Local network or This computer (`device-addr`, the draft `@pair.url`), and the page shows that address's own link,
/// its QR code and the short code beside the hub address. A local network address the hub does not answer on yet offers to let it answer
/// there (`device-lan-on`), and one it answers on because the person let it offers to stop (`device-lan-off`). The phones draw the same rows
/// (`devices.page`, net/devicespage.rs).
fn devices_inner(st: &State, session: &Value, info: &Value, with_headings: bool) -> Vec<Value> {
    let inv: Value = serde_json::from_str(draft(session, "@invite")).unwrap_or(Value::Null);
    let list = &info["devices"];
    let now = info["now"].as_u64().unwrap_or_else(|| crate::hub::now_ms());
    let mut r = vec![];
    if let Some(link) = inv["link"].as_str() {
        let at = inv["expiresAt"].as_u64().unwrap_or(0);
        let until = crate::agents::rules::when(&zone_of(st).0, at / 1000, now / 1000);
        // the registry says when it was used or revoked meanwhile (by a device that scanned it, or from another screen)
        let rec = list["invitations"].as_array().into_iter().flatten().find(|i| !s(&inv, "id").is_empty() && s(i, "id") == s(&inv, "id"));
        let done = match rec.map(|i| s(i, "state")) {
            Some("used") => Some(format!("Used{}. Each link pairs one device.", rec.map(|i| s(i, "deviceName")).filter(|n| !n.is_empty()).map_or(String::new(), |n| format!(" by {n}")))),
            Some("revoked") => Some("Revoked.".to_string()),
            _ => None,
        };
        if let Some(d) = done { r.push(row("Pairing link", &d, vec![btn("Add a device", "device-invite", "", false)])) }
        else if at > now { r.extend(invitation(&inv, link, &until, draft(session, "@pair.url"), list)) }
        else { r.push(row("Pairing link", &format!("Expired at {until}. Each link works for ten minutes."), vec![btn("Add a device", "device-invite", "", false)])) }
    } else if let Some(e) = inv["error"].as_str() { r.push(row("Add a device", &format!("Could not make an invitation: {e}."), vec![btn("Try again", "device-invite", "", false)])) }
    else { r.push(row("Add a device", "Generate a one-time link, QR code, and short code (valid 10 min).", vec![btn("Add a device", "device-invite", "", false)])) }
    let enabled = set(st, "web.enabled", "") == "1";
    if with_headings { r.push(head("Web UI")); }
    let mut web = web_ui(st, info);
    // Keep the Browser access switch visible whatever the hub knows of its web status.
    if let Some(ba) = web.iter_mut().find(|w| w["label"] == "Browser access") {
        if ba["buttons"].as_array().map_or(true, Vec::is_empty) {
            ba["buttons"] = json!([btn(if enabled { "Turn off" } else { "Turn on" }, "device-web-access", if enabled { "0" } else { "1" }, false)]);
        }
    }
    r.extend(web);
    if enabled {
        for req in list["browserPending"].as_array().into_iter().flatten() {
            let code = s(req, "code");
            let grouped = if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) {
                format!("{} {}", &code[..3], &code[3..])
            } else { code.to_owned() };
            r.push(row(s(req, "name"), &format!("{} · Compare {grouped} with the code in your browser.", s(req, "login")),
                vec![btn("Approve", "device-web-approve", s(req, "id"), false), btn("Deny", "device-web-deny", s(req, "id"), false)]));
        }
    }
    let mut rest = vec![];
    let e = draft(session, "@lan.err");
    if !e.is_empty() { rest.push(row_tone("Local network", e, "bad")) }
    // the paired devices (a revoked one is kept in the registry, and would only bury these)
    for d in list["devices"].as_array().into_iter().flatten() {
        let name = if s(d, "name").is_empty() { s(d, "id") } else { s(d, "name") };
        if d["revoked"].as_bool().unwrap_or(false) || s(d, "revoked") == "true" { continue }
        let mut buttons = vec![btn("Revoke", "device-revoke", s(d, "id"), false)];
        let detail = if d["kind"] == "browser" {
            let allowed = d["machineSetup"] == true;
            let (label, action) = if allowed { ("Remove Machines access", "device-machine-deny") } else { ("Allow Machines setup", "device-machine-allow") };
            buttons.push(btn(label, action, s(d, "id"), false));
            if allowed { "Paired browser · Can pair machines, sign in agents and move Uberbot" } else { "Paired browser" }
        } else { "" }; // (listed under Paired devices)
        // of several with one name, the day each was last here tells which to revoke
        // (and the start of its id when that is one day too)
        let day = |x: &Value| crate::state::fam::day_of((x["lastSeen"].as_f64().unwrap_or(0.) / 1000.) as u64);
        let twins: Vec<String> = list["devices"].as_array().into_iter().flatten().filter(|x| x["name"] == d["name"] && x["revoked"] != true && s(x, "revoked") != "true").map(day).collect();
        let seen = (twins.len() > 1).then(|| { let at = day(d); let same = twins.iter().filter(|x| **x == at).count() > 1;
            if same { format!("Last seen {at} · {}", s(d, "id").chars().take(6).collect::<String>()) } else { format!("Last seen {at}") } });
        rest.push(row(name, &[Some(detail.to_string()).filter(|x| !x.is_empty()), seen].into_iter().flatten().collect::<Vec<_>>().join(" · "), buttons));
    }
    for x in list["lan"].as_array().into_iter().flatten() {
        let note = if x["listening"] == true { "The hub also answers here: plain HTTP on that network, not encrypted. Every device still has to pair." } else { "Kept, but this computer does not have this address now." };
        rest.push(row(&format!("Local network · {}", s(x, "url")), note, vec![btn("Stop answering here", "device-lan-off", s(x, "ip"), false)]));
    }
    // the links that still mean something: open ones, and used ones whose device is still paired (revoking one revokes its device);
    // the registry keeps a hundred closed ones, which would only bury these
    for i in list["invitations"].as_array().into_iter().flatten() {
        let (state, kind) = (s(i, "state"), s(i, "kind"));
        if kind == "machine" { continue } // a machine invite is Bots' (linking a machine)
        let live = state == "open" || (state == "used" && i["deviceRevoked"] != true);
        if !live { continue }
        // its device's own row is above, by id: revoking either revokes both
        if state == "used" && list["devices"].as_array().into_iter().flatten().any(|d| !s(i, "device").is_empty() && d["id"] == i["device"] && d["revoked"] != true && s(d, "revoked") != "true") { continue }
        let who = if s(i, "deviceName").is_empty() { String::new() } else { format!(" · {}", s(i, "deviceName")) };
        rest.push(row(&format!("Pairing link · {state}{who}"), "", vec![btn("Revoke", "device-uninvite", s(i, "id"), false)]));
    }
    // the files agents shared (files/share.rs, `file_share`): each works without pairing until it expires or is revoked here
    let e = draft(session, "@share.err");
    if !e.is_empty() { rest.push(row_tone("Shared files", e, "bad")) }
    for sh in info["shares"].as_array().into_iter().flatten() {
        let until = crate::agents::rules::when(&zone_of(st).0, sh["expires"].as_u64().unwrap_or(0), now / 1000);
        let tail = if s(sh, "url").is_empty() { String::new() } else { format!(" · also on the tailnet: {}", s(sh, "url")) };
        rest.push(row(&format!("Shared file · {}", s(sh, "name")), &format!("{} · until {until}{tail}", s(sh, "path")), vec![btn("Revoke", "device-share-revoke", s(sh, "id"), false)]));
    }
    if with_headings {
        let shared = |x: &Value| x["label"].as_str().map_or(false, |l| l.starts_with("Shared file · ") || l == "Shared files");
        if rest.iter().any(|x| !shared(x)) { r.push(head("Paired devices")); }
        for x in rest {
            if shared(&x) && !r.iter().any(|h| h["label"] == "Shared files" && h["note"] == "") { r.push(head("Shared files")); }
            r.push(x);
        }
    } else {
        r.extend(rest);
    }
    r
}

pub fn devices(st: &State, session: &Value, info: &Value) -> Vec<Value> {
    devices_inner(st, session, info, false)
}
/// What each kind of address is called on the choice.
fn kind_word(k: &str) -> &'static str { match k { "tailnet" => "Tailscale", "lan" => "Local network", _ => "This computer" } }
fn host_of(url: &str) -> &str {
    let r = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://")).unwrap_or(url);
    let a = r.split(|c| c == '/' || c == '?' || c == '#').next().unwrap_or("");
    a.rsplit_once(':').map_or(a, |(h, _)| h)
}
/// The addresses of an invitation (an invitation made before addresses existed has its one link), each answering as the hub answers now:
/// a local network address answers when the main listener covers it or the person let the hub answer there (`info.devices.lan`, `.host`).
fn addresses(inv: &Value, list: &Value) -> Vec<Value> {
    let mut xs: Vec<Value> = inv["addresses"].as_array().cloned().unwrap_or_default();
    if xs.is_empty() { xs.push(json!({"kind": if inv["localOnly"] == true { "local" } else { "" }, "url": inv["routes"][0].as_str().unwrap_or(""), "link": inv["link"], "listening": true})) }
    if let Some(host) = list["host"].as_str() {
        for x in xs.iter_mut().filter(|x| x["kind"] == "lan") {
            let ip = host_of(s(x, "url")).to_string();
            let let_on = list["lan"].as_array().into_iter().flatten().any(|l| s(l, "ip") == ip && l["listening"] == true);
            x["listening"] = json!(host == "0.0.0.0" || host == ip || let_on);
        }
    }
    xs
}
/// The invitation's rows: the address choice, then the shown address's link, QR code and code (or the offer to answer there).
fn invitation(inv: &Value, default_link: &str, until: &str, want: &str, list: &Value) -> Vec<Value> {
    let xs = addresses(inv, list);
    let kinds: Vec<&str> = ["tailnet", "lan", "local"].into_iter().filter(|k| xs.iter().any(|x| x["kind"] == *k)).collect();
    let lans: Vec<&Value> = xs.iter().filter(|x| x["kind"] == "lan").collect();
    // the one asked for; else Tailscale, the local network (the first that answers) or this computer, in that order; else the default link's
    let shown = xs.iter().find(|x| !want.is_empty() && s(x, "url") == want)
        .or_else(|| match kinds.first() { Some(&"lan") => lans.iter().find(|x| x["listening"] == true).or(lans.first()).copied(), Some(k) => xs.iter().find(|x| x["kind"] == *k), None => None })
        .or_else(|| xs.iter().find(|x| s(x, "link") == default_link)).or(xs.first()).cloned().unwrap_or(Value::Null);
    let kind = s(&shown, "kind");
    let mut r = vec![];
    let note = match kind {
        "tailnet" => "Over your tailnet: the other device needs Tailscale, signed in to the same tailnet.",
        "lan" if shown["listening"] == true => "Plain HTTP on this network: the traffic is not encrypted, though every device still has to pair. Prefer Tailscale on a network you do not trust.",
        _ => "",
    };
    if kinds.len() > 1 {
        let pick = |k: &str| { let to = if k == "lan" { lans.iter().find(|x| x["listening"] == true).or(lans.first()).map_or("", |x| s(x, "url")) } else { xs.iter().find(|x| x["kind"] == k).map_or("", |x| s(x, "url")) }; btn(kind_word(k), "device-addr", to, k == kind) };
        r.push(row("Reach this hub by", note, kinds.iter().map(|k| pick(k)).collect()));
    } else if !note.is_empty() { r.push(row(kind_word(kind), note, vec![])) }
    if kind == "lan" && lans.len() > 1 { r.push(row("Local network address", "", lans.iter().map(|x| btn(s(x, "url"), "device-addr", s(x, "url"), s(x, "url") == s(&shown, "url"))).collect())) }
    let ip = host_of(s(&shown, "url")).to_string();
    if shown["listening"] == true {
        let link = s(&shown, "link");
        let code = s(inv, "code");
        let mut row_l = row("Pairing link", link, vec![btn("Copy link", "copy", link, false), btn("Copy code", "copy", code, false), btn("Add another", "device-invite", "", false)]);
        // the app's own link (backplane://pair?url=...): a phone's camera opens the app, never the hub's page in a browser
        row_l["qr"] = json!(crate::net::qr::text(&crate::net::qr::link(link)).lines().map(str::to_string).collect::<Vec<_>>());
        let hub = s(&shown, "url").trim_start_matches("http://").trim_start_matches("https://");
        row_l["qrnote"] = json!(format!("Code {code} · hub {hub} · works once, until {until}"));
        r.push(row_l);
    } else {
        r.push(row("Local network", &format!("The hub does not answer at {} yet: it listens only on this computer. Letting it answer there opens plain HTTP on this network (not encrypted); every device still has to pair, and you can turn it off here or under Devices.", s(&shown, "url")),
            vec![btn("Let the hub answer on the local network", "device-lan-on", &ip, false)]));
    }
    if kind == "local" || (kind.is_empty() && inv["localOnly"] == true) {
        let other: Vec<&str> = kinds.iter().filter(|k| **k != "local").map(|k| kind_word(k)).collect();
        r.push(row_tone("Only this computer", &if other.is_empty() { LOCAL_DEVICE.to_string() } else { format!("This link works only on this computer. Choose {} to pair another device.", other.join(" or ")) }, "warn"));
    }
    r
}

/// Settings → Devices' presses (the desktop's view actions and the phones' `devices.page.act`): the session patch. The registry is the hub's
/// own, the one /auth/invitations uses; local network listening is `net::lan`'s. None for another action.
pub fn device_act(action: &str, value: &str) -> Option<Value> {
    if !matches!(action, "device-invite" | "device-addr" | "device-lan-on" | "device-lan-off" | "device-revoke" | "device-uninvite" | "device-share-revoke") {
        return None;
    }
    let Some(routes) = crate::net::start::routes() else { return Some(json!({"drafts": {"@invite": json!({"error": "no_registry"}).to_string()}})) };
    Some(match action {
        "device-invite" => json!({"drafts": {"@invite": routes.invite().to_string(), "@pair.url": "", "@lan.err": ""}}),
        "device-addr" => json!({"drafts": {"@pair.url": value, "@lan.err": ""}}),
        "device-lan-on" | "device-lan-off" => {
            let j = routes.lan_set(value, action == "device-lan-on");
            let err = match j["error"].as_str() {
                None => String::new(),
                Some("lan_unknown") => format!("{value} is not one of this computer's local network addresses now."),
                Some("copy") => "A hub on a copied log does not listen on the network.".into(),
                Some(_) => format!("The hub could not listen on {value}: the port may be taken there."),
            };
            json!({"drafts": {"@lan.err": err}})
        }
        "device-revoke" => { crate::net::start::revoke("revoke", value); json!({}) }
        "device-uninvite" => { crate::net::start::revoke("uninvite", value); json!({}) }
        "device-share-revoke" => json!({"drafts": {"@share.err": crate::files::share::revoke_now(value).err().map_or(String::new(), |e| format!("Could not revoke that share: {e}."))}}),
        _ => return None,
    })
}

/// Zone.person's source: a zone chosen here, else the phone's, else this machine's
fn zone_of(st: &State) -> (String, &'static str) {
    for (k, src) in [("person.tz", "set"), ("person.tz.device", "phone"), ("tz.machine", "machine")] {
        let v = set(st, k, ""); if !v.is_empty() { return (v.to_string(), src) }
    }
    ("UTC".to_string(), "none")
}
/// Zone.valid, as far as a name can be told from its text: Area/City words, or UTC/GMT; the hub checks the zone itself
fn zone_ok(z: &str) -> bool {
    !z.is_empty() && z.len() <= 64 && z.chars().all(|c| c.is_ascii_alphanumeric() || "/_-+".contains(c)) && (z.contains('/') || matches!(z, "UTC" | "GMT" | "Etc"))
}
/// The records of a settings family (`rule.<id>`, `board.<id>`), oldest first: the agents' side reads the same ones (agents/rules.rs, bots/ledger.rs).
fn family(st: &State, pre: &str) -> Vec<Value> {
    let mut v: Vec<Value> = st.settings_prefix(pre).filter(|(_, x)| !x.is_empty()).filter_map(|(k, x)| {
        let mut o: Value = serde_json::from_str(x).ok()?; if !o.is_object() { return None }
        if s(&o, "id").is_empty() { o["id"] = json!(&k[pre.len()..]); } Some(o) }).collect();
    v.sort_by(|a, b| (a["at"].as_u64().unwrap_or(0), s(a, "id")).cmp(&(b["at"].as_u64().unwrap_or(0), s(b, "id")))); v
}
/// Rules and task board: what the person wants always or never done (`rules.set`, `rules.drop`), and the shared list of what is to be done (`board.set`, `board.drop`).
fn rules(st: &State, session: &Value) -> Vec<Value> {
    let mut v = vec![intro("Standing rules", "Sent with every agent turn.")];
    for r in family(st, "rule.") {
        let on = r["on"].as_bool().unwrap_or(true); let (tool, word) = (s(&r, "tool"), s(&r, "word"));
        let mut note = vec![if on { "On" } else { "Off" }.to_string()];
        if !tool.is_empty() { note.push(if r["enforce"] == true { if word.is_empty() { format!("refuses {tool}") } else { format!("refuses {tool} unless you say \"{word}\"") } } else { format!("when using {tool}") }); }
        v.push(row(s(&r, "text"), &note.join(" · "), vec![btn(if on { "Turn off" } else { "Turn on" }, "rule-on", &format!("{}={}", s(&r, "id"), !on), false), btn("Remove", "rule-drop", s(&r, "id"), false)]));
    }
    v.push(row_f("New rule", "", vec![field("rtext", "e.g. Never push to main", draft(session, "@f.rtext"))], vec![btn("Add rule", "rule-add", "", true)]));
    v.push(intro("Task board", "Agents in every thread read and update it."));
    let mut items = family(st, "board.");
    let rank = |x: &str| match x { "doing" => 0, "blocked" => 1, "todo" => 2, "done" => 3, _ => 4 };
    items.sort_by_key(|i| rank(s(i, "status")));
    let mut done = vec![];
    for i in items.iter().filter(|i| rank(s(i, "status")) < 4) {
        let st_ = s(i, "status"); let due = s(i, "due");
        let note = if due.is_empty() { st_.to_string() } else { format!("{st_} · due {due}") };
        let mut b = vec![]; if st_ != "done" { b.push(btn("Done", "board-done", s(i, "id"), false)); }
        b.push(btn("Remove", "board-drop", s(i, "id"), false));
        if st_ == "done" { done.push(adv(row(s(i, "title"), if due.is_empty() { "" } else { &note }, b))) } else { v.push(row(s(i, "title"), &note, b)) }
    }
    v.push(row_f("New item", "", vec![field("btitle", "e.g. Order the boards", draft(session, "@f.btitle"))], vec![btn("Add item", "board-add", "", true)]));
    if !done.is_empty() { v.push(fold("Done tasks", &done.len().to_string())); v.extend(done); }
    v
}

fn timezone(st: &State, session: &Value, info: &Value) -> Vec<Value> {
    let zone = zone_of(st).0;
    let auto = !set(st, "person.tz", "").is_empty();
    let from = if !set(st, "person.tz.device", "").is_empty() { "phone" } else if !set(st, "tz.machine", "").is_empty() { "machine" } else { "utc" };
    let tip = match (auto, from) {
        (true, "phone") => "Follow your phone's time zone again", (true, "machine") => "Follow this machine's time zone again", (true, _) => "Go back to UTC until your phone or this machine reports a time zone",
        (false, "phone") => "Automatic: following your phone's time zone", (false, "machine") => "Automatic: following this machine's time zone", (false, _) => "Automatic: UTC until your phone or this machine reports a time zone",
    };
    let now_secs = info["now"].as_u64().map(|ms| ms / 1000).unwrap_or_else(|| crate::hub::now_ms() / 1000);
    let options: Vec<Value> = crate::settings::zone::options_at(now_secs).into_iter().map(|o| {
        json!({"value": o.name, "label": o.label, "offset": o.offset, "abbr": o.abbr})
    }).collect();
    let current_label = crate::settings::zone::option_label_at(&zone, now_secs);
    // automatic (nothing set by hand): what that means is the zone's own note, on a line of its own; set by hand, a row offers going back to it
    let note = if auto { "" } else { tip };
    let mut tz_row = row("Time zone", note, vec![]);
    tz_row["select"] = json!({
        "id": "tzname",
        "action": "tz-set",
        "current": zone,
        "currentLabel": current_label,
        "placeholder": "Search time zones…",
        "options": options,
    });
    let mut v = vec![tz_row];
    if auto { v.push(row("Automatic", tip, vec![btn("Automatic", "tz-auto", "", false)])); }
    if draft(session, "@tz.err") == "bad" { v.push(row_tone("", "That is not a time zone name (like Europe/Helsinki)", "bad")); }
    v
}

/// The preferences the page shows, bound into the On button: `setting.set` cannot re-enable telemetry (settings/telemetry.rs `reserved`), only a `telemetry.choice` carrying this token can.
fn tm_token(st: &State) -> String {
    crate::settings::telemetry::of(st).token()
}

fn privacy(st: &State, info: &Value) -> Vec<Value> {
    let on = !crate::settings::telemetry::off(set(st, "telemetry.share", ""), set(st, "telemetry.usage.asked", ""), set(st, "onboard.usage", ""));
    let id = if on { info["telemetry.id"].as_str().unwrap_or("") } else { "" };
    let mut note = "Install and usage counts, never code or secrets.".to_string();
    if !id.is_empty() { note.push_str(&format!(" ID: {id}")); }
    let n = set(st, "telemetry.reset", "").parse::<u64>().unwrap_or(0) + 1;
    vec![
        row("Share anonymous usage", &note, vec![btn("On", "telemetry-on", &tm_token(st), on), btn("Off", "setting", "telemetry.share=off", !on)]),
        row("Privacy & support", "", vec![
            btn("Reset id", "setting", &format!("telemetry.reset={n}"), false),
            btn("Privacy", "open-url", "https://backplane.works/privacy", false),
            btn("Report an issue", "open-url", &bug_url(info), false),
        ]),
    ]
}

/// Settings > Mouse and trackpad: the bindings of the built-in viewers (mouse.rs), a section for the flat views and one for the 3D views.
/// Every button is the generic `setting key=value`, carrying the whole text its press makes.
fn mouse(st: &State) -> Vec<Value> {
    use crate::mouse::{self as m, Kind, Scheme};
    let mut v = vec![row("Zoom direction", "Wheel and pinch, in every viewer.", vec![btn("Normal", "setting", &format!("{}=off", m::INVERT_KEY), !m::inverted(set(st, m::INVERT_KEY, ""))), btn("Inverted", "setting", &format!("{}=on", m::INVERT_KEY), m::inverted(set(st, m::INVERT_KEY, "")))])];
    let nav = m::Nav::parse(set(st, m::NAV_KEY, ""));
    v.push(row("Back and forward buttons", "A web page keeps its own.", m::Nav::ALL.iter().map(|n| btn(n.label(), "setting", &format!("{}={}", m::NAV_KEY, n.name()), *n == nav)).collect()));
    let nat = m::natural_scroll(set(st, m::NATURAL_SCROLL_KEY, ""));
    v.push(row("Trackpad natural scroll", "", vec![btn("On", "setting", &format!("{}=on", m::NATURAL_SCROLL_KEY), nat), btn("Off", "setting", &format!("{}=off", m::NATURAL_SCROLL_KEY), !nat)]));
    for (kind, title) in [(Kind::Plot, "Board and schematic"), (Kind::Solid, "3D and STEP")] {
        let text = set(st, kind.key(), "");
        let s = Scheme::parse(kind, text);
        let key = kind.key();
        let custom = s.custom(kind);
        v.push(row(title, if custom { "Changed from its preset." } else { "" },
            vec![btn("KiCad", "setting", &format!("{key}=kicad"), !custom && s.base == m::Preset::Kicad), btn("Legacy", "setting", &format!("{key}=legacy"), !custom && s.base == m::Preset::Legacy)]));
        for (input, cur, acts) in m::rows(kind, text) {
            let label = match input { "left" => "Left drag", "middle" => "Middle drag", "right" => "Right drag", "shift-left" => "Shift + left drag", "ctrl-left" => "Ctrl + left drag", "alt-left" => "Alt + left drag", "wheel" => "Wheel", "shift-wheel" => "Shift + wheel", "ctrl-wheel" => "Ctrl + wheel", _ => "Alt + wheel" };
            let mut r = row(label, "", acts.iter().map(|(a, t)| btn(a.label(), "setting", &format!("{key}={t}"), *a == cur)).collect());
            // one line an input: a list of what it can do, not a line of chips
            r["select"] = json!({"id": format!("{key}.{input}"), "action": "setting", "current": acts.iter().find(|(a, _)| *a == cur).map_or(String::new(), |(_, t)| format!("{key}={t}")), "currentLabel": cur.label(), "placeholder": "",
                "options": acts.iter().map(|(a, t)| json!({"value": format!("{key}={t}"), "label": a.label()})).collect::<Vec<_>>()});
            v.push(r);
        }
        let edit = |k: &str, val: &str| format!("{key}={}", Scheme::edited(kind, text, k, val));
        v.push(row("Select", "Click with no key held.", ["left", "middle", "right", "none"].iter().map(|b| btn(match *b { "left" => "left button", "middle" => "middle button", "right" => "right button", _ => "nothing" }, "setting", &edit("select", b), s.select.map_or("none", |x| match x { m::Button::Left => "left", m::Button::Middle => "middle", m::Button::Right => "right" }) == *b)).collect()));
        v.push(row("Two-finger scroll", "With Ctrl it zooms.", vec![btn("pans", "setting", &edit("scroll", "pan"), s.scroll_pans), btn("is the wheel", "setting", &edit("scroll", "wheel"), !s.scroll_pans)]));
        v.push(row("Pinch", "", vec![btn("zooms", "setting", &edit("pinch", "zoom"), s.pinch), btn("off", "setting", &edit("pinch", "off"), !s.pinch)]));
        for a in s.unreachable(kind) { v.push(row(&format!("Nothing is set to {}", a.label()), "Choose an input for it above.", vec![])); }
    }
    v
}

/// Settings > Agents, its writing rows (TextGen, under Advanced): the small model that titles threads, names branches and writes commit messages: `text.provider` (claude, codex, grok or muse) and `text.model` ("" is the provider's light model).
fn writing(st: &State, info: &Value) -> Vec<Value> {
    const TEXT: &[&str] = &["claude", "codex", "grok", "muse"];
    let models: Value = info["models"].as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null);
    let prov = { let p = set(st, "text.provider", "claude").trim(); if TEXT.contains(&p) { p } else { "claude" } };
    let raw_model = set(st, "text.model", "").trim();
    let model_clean = crate::settings::models::sanitize_model(prov, raw_model, models.is_object().then_some(&models));
    let model = model_clean.as_str();
    let ids = model_ids(&models, prov, "", model, true);
    let labels = &models["about"][prov]["labels"];
    let mut model_row = row("Model for titles, branch names and commit messages", if model.is_empty() { "The provider's light model." } else { "" }, chips(&ids, model, "text.model"));
    model_row["select"] = model_select("text-model", "text.model", model, &ids, labels);
    vec![
        row("Writing: provider", "", chips(TEXT, prov, "text.provider")),
        model_row,
    ]
}

pub fn tsci_status(status: &str, info: &Value) -> String {
    match info["tscircuit.install"].as_str().filter(|s| !s.is_empty()) {
        Some(note) if status.starts_with("No CLI") => note.to_string(),
        Some(note) => format!("{status} · {note}"),
        None => status.to_string(),
    }
}

/// Settings > CAD's Install KiCad row (0.14's `kicad-install`), only while no KiCad is found: what it would install and from where, the consent
/// step (Install, Cancel), its progress and its failure, from info `kicad.install` (kicad/install.rs). None while KiCad is found or still looked for.
pub fn install_row(session: &Value, info: &Value, pkg: Option<&crate::files::kicad::install::Package>) -> Option<Value> {
    use crate::files::kicad::install::FROM;
    let i = |k: &str| info[k].as_str().unwrap_or("");
    if i("kicad.status") == "checking" { return None }
    let st: Value = serde_json::from_str(i("kicad.install")).unwrap_or_default();
    let (state, note) = (st["state"].as_str().unwrap_or(""), st["note"].as_str().unwrap_or(""));
    // a KiCad found that is no Backplane KiCad (stock, too old, one that does not run): the install is offered beside it, as setup offers it
    // (install::decide's Offer). It was offered nowhere after setup: a person with the system's KiCad pressed Open in KiCad, got KiCad's own
    // windows, and Settings said only "version 10.0.7" with nothing to press
    let beside = !i("kicad.cli").is_empty() && matches!(i("kicad.status"), "stock" | "old" | "broken");
    // a Backplane KiCad found: the row only while it is an older build of the published one (the update), or while that update runs
    if !i("kicad.cli").is_empty() && !beside {
        let Some(p) = pkg.filter(|p| i("kicad.status") == "ok" && crate::files::kicad::install::older(i("kicad.version"), p)) else { return None };
        return Some(match state {
            "running" => running_row(&format!("Updating to Backplane KiCad {}", p.version), &st, p.version, note),
            // what the update adds over this runtime, not a fixed sentence (bp.12.1 to bp.12.2 brings the plan view's keys, not the editor)
            _ if draft(session, "@kinstall") == "ask" => row("Update Backplane KiCad?", &format!("Downloads Backplane KiCad {} ({}) from {FROM} and puts it beside {}, which stays.{}", p.version, crate::files::kicad::install::size_words(p), i("kicad.version"),
                crate::files::kicad::install::update_reason(&i("kicad.caps").split(',').filter(|c| !c.is_empty()).collect::<Vec<_>>(), i("kicad.version")).map_or(String::new(), |w| format!(" {w}"))),
                vec![btn("Update", "kicad-install", "", true), btn("Cancel", "kicad-install-cancel", "", false)]),
            "failed" => row("Update Backplane KiCad", &format!("{note}."), vec![btn("Try again", "kicad-install-ask", "", true)]),
            _ => { let have: Vec<&str> = i("kicad.caps").split(',').filter(|c| !c.is_empty()).collect();
                let why = crate::files::kicad::install::update_reason(&have, i("kicad.version")).map_or(String::new(), |w| format!(" {w}"));
                row("Update Backplane KiCad", &format!("Backplane KiCad {} is out; this computer has {}.{why}", p.version, i("kicad.version")), vec![btn("Update KiCad", "kicad-install-ask", "", true)]) }
        });
    }
    // nothing is published for this computer: the KiCad it has stays, with nothing to say
    if beside && pkg.is_none() { return None }
    let Some(p) = pkg else { return Some(row("Install KiCad", &format!("{}. Install KiCad from kicad.org, then set its path above.", crate::files::kicad::install::none_here()), vec![])) };
    let home = i("home"); let into = if home.is_empty() { "Backplane's own folder".to_string() } else { format!("{home}/kicad") };
    Some(match state {
        "running" => running_row(&format!("Installing Backplane KiCad {}", p.version), &st, p.version, note),
        _ if draft(session, "@kinstall") == "ask" => row("Install Backplane KiCad?", &format!("Downloads Backplane KiCad {} ({}) from {FROM}, checks its checksum and unpacks it into {into}. It needs no administrator password and changes nothing else on this computer.", p.version, crate::files::kicad::install::size_words(p)),
            vec![btn("Install", "kicad-install", "", true), btn("Cancel", "kicad-install-cancel", "", false)]),
        "failed" => row("Install KiCad", &format!("{note}."), vec![btn("Try again", "kicad-install-ask", "", true)]),
        // why, in what the person sees with the KiCad they have: its own windows, and no agent in it
        _ if i("kicad.status") == "stock" => row("Install Backplane KiCad", &format!("This computer's KiCad is stock KiCad{}. It can open in windows of its own, and agents cannot edit in it. Backplane KiCad {}, from {FROM}, goes beside it and opens inside Backplane.", if i("kicad.version").is_empty() { String::new() } else { format!(" {}", i("kicad.version")) }, p.version),
            vec![btn("Install Backplane KiCad", "kicad-install-ask", "", true)]),
        _ => row("Install KiCad", &format!("Backplane KiCad {} for this computer, from {FROM}. Agents edit boards with it, and it runs the checks and exports.", p.version), vec![btn("Install KiCad", "kicad-install-ask", "", true)]),
    })
}

/// What a press on Install FreeCAD would do on this computer (settings/tools_install.rs `plan`): FreeCAD's own release on Linux and macOS,
/// winget on Windows, else its pinned installer there; a download page where none of those is.
fn freecad_plan(st: &State) -> Option<crate::settings::tools_install::Plan> {
    let os = match std::env::consts::OS { "macos" => "darwin", o => o };
    let arch = match std::env::consts::ARCH { "x86_64" => "x64", "aarch64" => "arm64", a => a };
    let winget = serde_json::from_str::<Value>(set(st, "onboard.checks", "")).map_or(false, |c| c["winget"] == true);
    crate::settings::tools_install::plan("freecad", os, arch, winget, false)
}
/// Settings > CAD's Install FreeCAD row, only while no FreeCAD is found: what it downloads and where it goes, the consent step, how it
/// goes (info `onboard.installs`, the same install setup's button runs) and its failure. `here`: `freecad_plan`.
pub fn freecad_install_row(session: &Value, info: &Value, here: Option<crate::settings::tools_install::Plan>) -> Option<Value> {
    use crate::settings::tools_install::Plan;
    let i = |k: &str| info[k].as_str().unwrap_or("");
    if !i("freecad").is_empty() { return None }
    let st: Value = serde_json::from_str(i("onboard.installs")).unwrap_or_default();
    let (state, note) = (st["freecad"]["state"].as_str().unwrap_or(""), st["freecad"]["note"].as_str().unwrap_or(""));
    let home = i("home"); let into = if home.is_empty() { "Backplane's own folder".to_string() } else { format!("{home}/freecad") };
    let here = here?;
    Some(match (&here, state) {
        (Plan::Link(_), _) => row("Install FreeCAD", "Download FreeCAD from freecad.org, then set its path above.", vec![]),
        (_, "running") => { let mut r = row("Installing FreeCAD", &format!("{}.", note.trim_end_matches('.')), vec![]); if let Some(b) = st["freecad"]["progress"].as_f64() { r["progress"] = json!(b); } r }
        (_, _) if draft(session, "@finstall") == "ask" => row("Install FreeCAD?", &match &here {
                Plan::Winget(_) => "Installs FreeCAD with winget. Windows may ask for permission once.".to_string(),
                Plan::Direct(p) => format!("Downloads FreeCAD {}'s Windows installer (about {} MB) from github.com/FreeCAD/FreeCAD, checks it against its pinned checksum and installs it for this Windows user only, in %LOCALAPPDATA%\\Programs. It needs no administrator password.", p.version, (p.size + (1 << 19)) >> 20),
                _ => format!("Downloads the latest FreeCAD (about 800 MB, 3 GB unpacked) from github.com/FreeCAD/FreeCAD, checks its checksum and unpacks it into {into}. It needs no administrator password and changes nothing else on this computer."),
            },
            vec![btn("Install", "freecad-install", "", true), btn("Cancel", "freecad-install-cancel", "", false)]),
        (_, "failed") => row("Install FreeCAD", &format!("{}.", note.trim_end_matches('.')), vec![btn("Try again", "freecad-install-ask", "", true)]),
        _ => row("Install FreeCAD", "FreeCAD's own release for this computer. Agents make mechanical parts with it.", vec![btn("Install FreeCAD", "freecad-install-ask", "", true)]),
    })
}

/// Settings > CAD's SolidCraft rows: what this computer has (info `solidcraft.runtime`) with the folder of one the person has
/// (`solidcraft.path`, this machine's alone), and its install while the window program is missing: what it downloads and where it
/// goes, the consent step, how it goes (info `solidcraft.install`) and its failure.
pub fn solidcraft_rows(st: &State, session: &Value, info: &Value) -> Vec<Value> {
    let read = |k: &str| serde_json::from_str::<Value>(info[k].as_str().unwrap_or("")).unwrap_or(Value::Null);
    let (rt, inst) = (read("solidcraft.runtime"), read("solidcraft.install"));
    let g = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let (gui, cli, version, source) = (g(&rt, "gui"), g(&rt, "cli"), g(&rt, "version"), g(&rt, "source"));
    let saved = set(st, "solidcraft.path", "");
    let by = match source.as_str() { "managed" => " · installed by Backplane", "set" => " · the folder set here", "env" => " · BACKPLANE_SOLIDCRAFT", _ => "" };
    let ver = if version.is_empty() { "found".to_string() } else { format!("version {version}") };
    let status = if !gui.is_empty() { format!("{ver} · {gui}{by}") }
        else if !cli.is_empty() { format!("command line only · {cli}{by}. Agents model and render with it; the 3D pane needs its window program.") }
        else if rt.is_null() { "checking".to_string() }
        else if !saved.trim().is_empty() { "SolidCraft was not found in that folder.".to_string() }
        else { "Not found. Install below or set a custom folder.".to_string() };
    let status = if !saved.trim().is_empty() && source != "set" && (!gui.is_empty() || !cli.is_empty()) { format!("{status}. Nothing runs in {}, so this one is used.", saved.trim()) } else { status };
    let path = if session["drafts"]["@f.scpath"].is_string() { draft(session, "@f.scpath") } else { saved };
    let mut v = vec![row_f("SolidCraft", &status, vec![field("scpath", "SolidCraft's folder", path)], vec![btn("Set", "solidcraft-path", "", false)])];
    let offer = &rt["offer"];
    let ov = g(offer, "version");
    let upgrade = offer["available"] == true && source == "managed" && crate::solidcraft::runtime::version_older(&version, &ov);
    let can = offer["available"] == true && (upgrade || (gui.is_empty() && (offer["window"] == true || cli.is_empty())));
    let (state, note) = (g(&inst, "state"), g(&inst, "note"));
    let mb = |b: u64| (b + (1 << 19)) >> 20;
    if state == "running" {
        let (done, total) = (inst["done"].as_u64().unwrap_or(0), inst["total"].as_u64().unwrap_or(0));
        let step = if total > 0 && matches!(note.as_str(), "" | "Downloading") { format!("Downloading: {} of {} MB.", mb(done.min(total)), mb(total)) } else if note.is_empty() { "Starting.".to_string() } else { format!("{note}.") };
        let mut r = row(&format!("Installing SolidCraft {}", g(&inst, "version")), &step, vec![]);
        if total > 0 { r["progress"] = json!((done as f64 / total as f64).min(1.)); }
        v.push(r);
    } else if can {
        let verb = if upgrade { "Update" } else { "Install" };
        v.push(if draft(session, "@scinstall") == "ask" {
            row(&format!("{verb} SolidCraft?"), &format!("Downloads SolidCraft {ov} (about {} MB) from {}, checks its checksum and unpacks it into {}. It needs no administrator password and changes nothing else on this computer.", mb(offer["size"].as_u64().unwrap_or(0)), g(offer, "from"), g(offer, "folder")),
                vec![btn(verb, "solidcraft-install", "", true), btn("Cancel", "solidcraft-install-cancel", "", false)])
        } else if state == "failed" {
            row(&format!("{verb} SolidCraft"), &format!("{}.", note.trim_end_matches('.')), vec![btn("Try again", "solidcraft-install-ask", "", true)])
        } else {
            row(&format!("{verb} SolidCraft"), &format!("SolidCraft {ov}: 3D CAD viewer and modeler for mechanical parts."), vec![btn(&format!("{verb} SolidCraft"), "solidcraft-install-ask", "", true)])
        });
    } else if gui.is_empty() && cli.is_empty() && !rt.is_null() && offer["available"] != true {
        v.push(row("Install SolidCraft", "No SolidCraft download is published for this computer. Install it from github.com/tangency-labs/solidcraft, then set its folder above.", vec![]));
    }
    let web = read("solidcraft.web.install");
    let note = g(&web, "note");
    if !note.is_empty() {
        let mut r = row(&format!("SolidCraft Web {}", g(&web, "version")), &note, vec![]);
        if web["state"] == "running" {
            if let Some(total) = web["total"].as_u64().filter(|n| *n > 0) {
                r["progress"] = json!((web["done"].as_u64().unwrap_or(0) as f64 / total as f64).min(1.));
            }
        }
        v.push(r);
    }
    v
}

/// The install row while it runs: setup's words and bar (`onboard::install_progress`).
fn running_row(label: &str, st: &Value, version: &str, note: &str) -> Value {
    let (words, bar) = super::onboard::install_progress(st, &format!(" {version}"), note);
    // the label names it already: the note is the step alone
    let step = words.split_once(&format!("KiCad {version}. ")).map(|(_, w)| w.to_string()).or_else(|| words.split_once(&format!("KiCad {version}: ")).map(|(_, w)| format!("Downloading: {w}"))).unwrap_or(words);
    let mut r = row(label, &step, vec![]); if let Some(b) = bar { r["progress"] = json!(b); } r
}
/// Settings > CAD: the KiCad the hub found (what it told: `kicad.*`), Install KiCad while none is, the path field, the IPC switch, and FreeCAD.
fn cad(st: &State, session: &Value, info: &Value) -> Vec<Value> { cad_with(st, session, info, crate::files::kicad::install::package(), freecad_plan(st)) }
fn cad_with(st: &State, session: &Value, info: &Value, pkg: Option<&crate::files::kicad::install::Package>, fc_here: Option<crate::settings::tools_install::Plan>) -> Vec<Value> {
    let i = |k: &str| info[k].as_str().unwrap_or("");
    let kicad = match (i("kicad.status"), i("kicad.version"), i("kicad.cli")) {
        ("stock", v, c) if !c.is_empty() => if v.is_empty() { "Stock KiCad".to_string() } else { format!("Stock KiCad {v}") },
        (_, v, c) if !c.is_empty() => format!("{}{}", if v.is_empty() { "Found".to_string() } else { format!("Version {v}") },
            if i("kicad.library").is_empty() { String::new() } else { format!(" · library {}", i("kicad.library").split(' ').next().unwrap_or("")) }),
        ("checking", _, _) => "Checking…".to_string(),
        _ => "Not found. Install below or set a custom path.".to_string(),
    };
    let done: Value = serde_json::from_str(i("kicad.install")).unwrap_or_default();
    let kicad = if done["state"] == "done" && !i("kicad.cli").is_empty() { format!("{kicad}. Installed by Backplane just now.") } else { kicad };
    // a path set below that holds no KiCad is passed over for the next one found (kicad/ipc.rs `runtime`): say so, as FreeCAD's row does
    let kset = set(st, "kicad.path", "").trim().trim_end_matches('/');
    let kicad = if !kset.is_empty() && !i("kicad.cli").is_empty() && !i("kicad.cli").starts_with(kset) { format!("{kicad}. Nothing runs at {kset}, so this one is used.") } else { kicad };
    let path = if session["drafts"]["@f.kpath"].is_string() { draft(session, "@f.kpath") } else { set(st, "kicad.path", "") };
    let free = if i("freecad").is_empty() { if set(st, "freecad.path", "").is_empty() { "FreeCAD was not found. Mechanical parts are made with it.".to_string() } else { "FreeCAD was not found at that path.".to_string() } } else { i("freecad").to_string() };
    let fpath = if session["drafts"]["@f.fpath"].is_string() { draft(session, "@f.fpath") } else { set(st, "freecad.path", "") };
    let mut v = vec![row_f("KiCad", &kicad, vec![field("kpath", "Path to kicad-cli", path)], vec![btn("Set", "kicad-path", "", false)])];
    v.extend(install_row(session, info, pkg));
    v.push(row_f("FreeCAD", &free, vec![field("fpath", "Path to freecadcmd", fpath)], vec![btn("Set", "freecad-path", "", false)]));
    v.extend(freecad_install_row(session, info, fc_here));
    v.extend(solidcraft_rows(st, session, info));
    let blender: Value = serde_json::from_str(i("blender.runtime")).unwrap_or_default();
    let runtime = blender["selection"].as_str().unwrap_or("auto");
    let mut buttons = vec![btn("Check", "blender-check", "", false)];
    let note = if blender["running"] == true {
        buttons.clear();
        if blender["extracting"] == true { "Unpacking Blender…".into() }
        else { format!("Downloading and verifying · {} MB", blender["download_bytes"].as_u64().unwrap_or(0) / 1_000_000) }
    } else if draft(session, "@blender") == "ask" {
        buttons = vec![btn("Install", "blender-install", "", true), btn("Cancel", "blender-cancel", "", false)];
        "Download Blender 4.5.10 LTS from Blender or a release mirror, verify SHA-256 and install in Backplane’s home?".into()
    } else {
        if blender["managed"] == true {
            for (label, mode) in [("Auto","auto"), ("System","system"), ("Managed","managed")] {
                buttons.push(btn(label,"blender-select",mode,runtime==mode));
            }
        } else { buttons.push(btn("Install LTS", "blender-ask", "", false)) }
        if let Some(version) = blender["version"].as_str() {
            format!("{version} · {}", blender["path"].as_str().unwrap_or(""))
        } else { blender["error"].as_str().or(blender["unavailable"].as_str()).unwrap_or("Optional Cycles product renders").to_owned() }
    };
    v.push(row("Blender", &note, buttons));
    let path = session["drafts"]["@f.tsci"].as_str().unwrap_or_else(|| set(st, "tscircuit.path", ""));
    let project = session["sel"].as_str().and_then(|id| st.threads.get(id)).map_or("", |thread| thread.project.as_str());
    let statuses: Value = serde_json::from_str(info["tscircuit.runtime"].as_str().unwrap_or("")).unwrap_or(Value::Null);
    let status = statuses[project].as_str().or_else(|| statuses[""].as_str()).unwrap_or("Checking…");
    v.push(row_f("tscircuit CLI", &tsci_status(status, info),
        vec![field("tsci", "Path to tsci", path)], vec![btn("Set", "tscircuit-path", "", false)]));
    v.push(head("Editor preferences"));
    let backend = set(st, "eda.backend", "auto");
    v.push(row("EDA backend", "",
        [("auto", "Either (auto)"), ("kicad", "KiCad"), ("tscircuit", "tscircuit")].iter()
            .map(|(key, name)| btn(name, "setting", &format!("eda.backend={key}"), backend == *key)).collect()));
    v.extend([
        row("KiCad over its API", "Edits the board open in KiCad.", chips(&["on", "off"], set(st, "kicad.ipc", "on"), "kicad.ipc")),
        row("Plan before routing", "Complex boards ask first.", chips(&["on", "off"], onoff(crate::plan::is_on(set(st, crate::plan::SETTING, ""))), crate::plan::SETTING)),
        row("Mech tab", "", { let cur = super::thread::mech_view(st); vec![btn("SolidCraft", "setting", "viewer.mech=solidcraft", cur == "solidcraft"), btn("Backplane's viewer", "setting", "viewer.mech=backplane", cur == "backplane")] }),
        row("Board 3D", "", chips(&["native", "kicad-cli"], set(st, "viewer.board3d", "native"), "viewer.board3d")),
    ]);
    let key = super::design_mode::SETTING;
    let preference = super::design_mode::Preference::read(set(st, key, "auto"));
    let options = [("auto", "Auto"), ("viewer", "Always viewer"), ("kicad", "Always KiCad")];
    v.push(row("Open designs in", "",
        options.iter().map(|(value, label)| btn(label, "setting", &format!("{key}={value}"),
            super::design_mode::Preference::read(value) == preference)).collect()));
    v
}

/// The API keys the hub keeps by name (never a value): a list with Forget (asks once), and a form: a name and the key, saved straight to the hub (the key is a vault field, never an action).
fn keys(st: &State, session: &Value, info: &Value) -> Vec<Value> {
    let _ = st;
    let home = info["home"].as_str().unwrap_or("");
    let text = if home.is_empty() { String::new() } else { crate::settings::keys::names_kept(std::path::Path::new(home)) };
    let names: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    let arming = draft(session, "@keys.rm");
    let mut v = vec![head("API keys")];
    for n in &names {
        let ask = arming == *n;
        v.push(row(n, if ask { "Press again to forget it." } else { "" }, vec![btn(if ask { "Forget it" } else { "Forget" }, "key-del", n, ask)]));
    }
    let err = draft(session, "@key.err");
    let name = draft(session, "@f.kname");
    let mut form = row_f("New key", if err.is_empty() { "Kept in this hub's vault." } else { err },
        vec![field("kname", "OPENAI_API_KEY", name), json!({"name": "kval", "hint": "Key", "secret": true, "vault": true, "value": ""})],
        vec![btn("Save", "secret-save", &format!("@apikey\u{1f}{name}"), true)]);
    if !err.is_empty() { form["tone"] = json!("bad"); }
    v.push(form);
    v
}

/// The failover order (Fallbackv.rows): one ordered list of providers (or provider/model) per hub, on unless turned off, Claude, Codex, Antigravity and Grok until the person
/// sets one. Edited with `setting fallback.chain=...` (Move up, Move down, Remove, Add, Default order).
fn fallback(st: &State, info: &Value) -> Vec<Value> {
    use crate::settings::fallback as fb;
    let caps: Value = info["models"].as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null);
    let chain = fb::chain_of(st.settings.get("fallback.chain").map(String::as_str));
    let on = fb::chain_on(st.settings.get("fallback.on").map(String::as_str));
    let inv: Value = serde_json::from_str(set(st, "accounts.inventory", "")).unwrap_or(Value::Null);
    let accounts = |p: &str| inv["profiles"].as_array().map_or(0, |a| a.iter().filter(|x| x["provider"] == p && x["state"] == "connected").count());
    let mut v = vec![row("Failover order", "When a usage limit is hit.",
        vec![btn("On", "setting", "fallback.on=on", on), btn("Off", "setting", "fallback.on=off", !on)])];
    let down = |key: &str| { let mut r = chain.clone(); r.reverse(); let mut r = fb::up(&r, key); r.reverse(); r };
    for (i, t) in chain.iter().enumerate() {
        let key = t.key();
        let name = if t.model.is_empty() { fb::provider_name(&t.provider) } else { format!("{} {}", fb::provider_name(&t.provider), t.model) };
        let n = accounts(&t.provider);
        let note = if !fb::caps_valid(&caps, t) && !(t.model.is_empty() && n > 0) { "Not installed, skipped".to_string() }
            else if n == 0 { "CLI login".to_string() } else if n == 1 { "1 account".to_string() } else { format!("{n} accounts") };
        // (the first cannot go up, nor the last down)
        let mut b = vec![];
        if i > 0 { b.push(btn("Move up", "setting", &format!("fallback.chain={}", fb::show(&fb::up(&chain, &key))), false)); }
        if i + 1 < chain.len() { b.push(btn("Move down", "setting", &format!("fallback.chain={}", fb::show(&down(&key))), false)); }
        b.push(btn("Remove", "setting", &format!("fallback.chain={}", fb::show(&fb::remove(&chain, &key))), false));
        v.push(row(&format!("{}. {name}", i + 1), &note, b));
    }
    if fb::show(&chain) != fb::DEFAULT_CHAIN { v.push(row("Default order", "", vec![btn("Use the default order", "setting", &format!("fallback.chain={}", fb::DEFAULT_CHAIN), false)])) }
    let providers: Vec<&str> = PROVIDERS.iter().copied().filter(|p| caps[p].as_array().map_or(false, |a| !a.is_empty()) || accounts(p) > 0).collect();
    let ap = { let p = set(st, "fallback.add.provider", "codex"); if providers.contains(&p) { p } else { providers.first().copied().unwrap_or("codex") } };
    let models = model_ids(&caps, ap, "default", "default", false);
    let am = { let m = set(st, "fallback.add.model", "default"); if models.contains(&m) { m } else { "default" } };
    if !providers.is_empty() {
        v.push(row("Add a provider", "", chips(&providers, ap, "fallback.add.provider")));
        let mut add_model_row = row("Add a model", "", chips(&models, am, "fallback.add.model"));
        add_model_row["select"] = model_select("fallback-add-model", "fallback.add.model", am, &models, &caps["about"][ap]["labels"]);
        v.push(add_model_row);
        let target = fb::Target { provider: ap.to_string(), model: if am == "default" { String::new() } else { am.to_string() } };
        let mut next = chain.clone(); next.push(target.clone());
        let there = fb::has(&chain, &target.key());
        let addable = (fb::caps_valid(&caps, &target) || (target.model.is_empty() && accounts(ap) > 0)) && !there;
        // what cannot be added says why, rather than a name with nothing under it
        let why = if addable { "" } else if there { "Already in the order." } else { "Not installed on this machine." };
        v.push(row(&target.label(), why, if addable { vec![btn("Add to the order", "setting", &format!("fallback.chain={}", fb::show(&next)), false)] } else { vec![] }));
    }
    v
}

/// The Privacy page's links: the privacy policy, and the issue form carrying the version, OS and architecture.
fn bug_url(info: &Value) -> String {
    let enc = |s: &str| -> String { s.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') { (b as char).to_string() } else { format!("%{b:02X}") }).collect() };
    let v = VERSION.get().map(String::as_str).filter(|v| !v.is_empty()).unwrap_or("unknown");
    let known = |k: &str, ok: &[&str]| { let s = info[k].as_str().unwrap_or(""); if ok.contains(&s) { s.to_string() } else { "unknown".to_string() } };
    format!("https://github.com/BackplaneWorks/Backplane/issues/new?body={}", enc(&format!("Version: {v}\nOS: {} {}\n\nWhat happened:\n", known("os", &["linux", "darwin", "windows"]), known("arch", &["x64", "arm64"]))))
}

/// Settings > Voice: the same rows the phones get (voice/page.rs), with the Add a term field as typed here.
fn voice(st: &State, session: &Value, info: &Value) -> Vec<Value> {
    let p: crate::voice::page::Prefs = st.settings_prefix("voice.").filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k.clone(), v.clone())).collect();
    let mut rows = crate::voice::page::rows(&p, info, draft(session, "@f.vterm"), draft(session, "@key.err"));
    for r in rows.iter_mut().filter(|r| r["label"] == "Send by voice") { r["fields"][0]["value"] = json!(draft(session, "@f.vphrase")); }
    for r in rows.iter_mut().filter(|r| r["label"] == "End of turn: Jev (TypeSafe)") { let d = draft(session, "@f.vjevmodel"); if !d.is_empty() { r["fields"][1]["value"] = json!(d); } }
    rows
}

/// Parse up to 8 `/`-separated `u64` fields on the stack (zero heap allocation).
#[inline]
fn parse_n8(v: &str) -> [u64; 8] {
    let mut out = [0u64; 8];
    for (i, seg) in v.split('/').take(8).enumerate() {
        if let Ok(x) = seg.parse::<u64>() {
            out[i] = x;
        }
    }
    out
}

#[derive(Clone, PartialEq, Eq)]
struct UsageCacheKey {
    state_id: crate::state::StateId,
    state_ptr: usize,
    usage_rev: u64,
    settings_len: usize,
    threads_len: usize,
    today_day: String,
}

struct UsageCacheEntry {
    key: UsageCacheKey,
    rows: Vec<Value>,
}

static USAGE_CACHE: std::sync::Mutex<Option<UsageCacheEntry>> = std::sync::Mutex::new(None);

/// Settings > Usage: the thread totals the agents lane counts (`tok.<epoch>.t.<thread>`: "turns/in/cread/cwrite/out/reasoning/cost/costTurns/knownTurns"), added up per provider,
/// plus spend-insight breakdowns (top threads by spend, by model, today's total, and active plan guardrails) so smaller-plan users can immediately see where tokens went.
fn usage(st: &State) -> Vec<Value> {
    if st.threads.is_empty() {
        return vec![row("Tokens and cost", "No turns counted yet.", vec![])];
    }
    let today_day = crate::state::fam::day_of(crate::hub::now_ms() / 1000);
    let key = UsageCacheKey {
        state_id: st.state_id,
        state_ptr: st as *const State as usize,
        usage_rev: st.settings_usage_rev,
        settings_len: st.settings.len(),
        threads_len: st.threads.len(),
        today_day: today_day.clone(),
    };
    if let Ok(guard) = USAGE_CACHE.lock() {
        if let Some(entry) = guard.as_ref() {
            if entry.key == key {
                return entry.rows.clone();
            }
        }
    }
    let rows = usage_uncached(st, &today_day);
    if let Ok(mut guard) = USAGE_CACHE.lock() {
        *guard = Some(UsageCacheEntry { key, rows: rows.clone() });
    }
    rows
}

fn usage_uncached(st: &State, today_day: &str) -> Vec<Value> {
    use super::tokstats::{human, model_nice, money, num, usd};
    let ep_a = set(st, "tok.epoch", "");
    let ep_b = set(st, "tok.recount", "");
    let mut t_pre = String::with_capacity(8 + ep_a.len() + ep_b.len());
    let mut tm_pre = String::with_capacity(9 + ep_a.len() + ep_b.len());
    let mut td_pre = String::with_capacity(9 + ep_a.len() + ep_b.len());
    t_pre.push_str("tok.");
    tm_pre.push_str("tok.");
    td_pre.push_str("tok.");
    if !ep_a.is_empty() || !ep_b.is_empty() {
        t_pre.push_str(ep_a); t_pre.push_str(ep_b); t_pre.push('.');
        tm_pre.push_str(ep_a); tm_pre.push_str(ep_b); tm_pre.push('.');
        td_pre.push_str(ep_a); td_pre.push_str(ep_b); td_pre.push('.');
    }
    t_pre.push_str("t.");
    tm_pre.push_str("tm.");
    td_pre.push_str("td.");

    let mut per: std::collections::BTreeMap<String, [u64; 7]> = Default::default();
    let mut by_model: std::collections::BTreeMap<String, (u64, u64, u64, u64)> = Default::default(); // (turns, tokens, cost_nano, cost_turns)
    let mut nice_cache: std::collections::HashMap<&str, String> = std::collections::HashMap::with_capacity(16);
    struct TopEntry<'a> {
        id: &'a str,
        thread: &'a crate::state::Thread,
        title: String,
        turns: u64,
        tok: u64,
        cost: u64,
        ct: u64,
    }
    let mut top5: Vec<TopEntry<'_>> = Vec::with_capacity(6);
    let mut today_tot = [0u64; 4]; // (turns, tokens, cost_nano, cost_turns)

    let add_per = |per: &mut std::collections::BTreeMap<String, [u64; 7]>, pv: &str, vals: [u64; 7]| {
        if vals[0] == 0 { return }
        if let Some(a) = per.get_mut(pv) {
            for i in 0..7 { a[i] += vals[i]; }
        } else {
            per.insert(pv.to_string(), vals);
        }
    };
    let add_model = |by_model: &mut std::collections::BTreeMap<String, (u64, u64, u64, u64)>, name: &str, turns: u64, tok: u64, cost: u64, ct: u64| {
        if let Some(e) = by_model.get_mut(name) {
            e.0 += turns; e.1 += tok; e.2 += cost; e.3 += ct;
        } else {
            by_model.insert(name.to_string(), (turns, tok, cost, ct));
        }
    };

    let mut tm_it = st.settings_prefix(&tm_pre).peekable();
    let mut td_it = st.settings_prefix(&td_pre).peekable();

    for (k_t, v) in st.settings_prefix(&t_pre) {
        let id = &k_t[t_pre.len()..];
        let Some(t) = st.threads.get(id) else { continue };
        if t.deleted { continue }
        let n = parse_n8(v);
        let turns = n[0];
        if turns == 0 { continue }
        let tok: u64 = n[1] + n[2] + n[3] + n[4];
        let cost = n[6];
        let ct = n[7];

        // Lockstep advance tm_it and td_it (same BTreeMap lexicographical order on `id`)
        while tm_it.peek().is_some_and(|(k, _)| &k[tm_pre.len()..] < id) {
            tm_it.next();
        }
        let tm_val = if tm_it.peek().is_some_and(|(k, _)| &k[tm_pre.len()..] == id) {
            tm_it.next().map(|(_, s)| s.as_str())
        } else {
            None
        };

        let mut has_mix = false;
        if let Some(tm_s) = tm_val {
            for ml in super::tokstats::mix_iter(tm_s) {
                has_mix = true;
                add_per(&mut per, ml.pv, [ml.turns, ml.input, ml.cread, ml.cwrite, ml.output, ml.cost, ml.cost_turns]);
                let mtok = ml.input + ml.cread + ml.cwrite + ml.output;
                if ml.mo.is_empty() || ml.mo == "default" {
                    let mname = super::tokstats::agent_name(ml.pv);
                    add_model(&mut by_model, &mname, ml.turns, mtok, ml.cost, ml.cost_turns);
                } else {
                    let mname = nice_cache.entry(ml.mo).or_insert_with(|| model_nice(ml.mo).0);
                    add_model(&mut by_model, mname.as_str(), ml.turns, mtok, ml.cost, ml.cost_turns);
                }
            }
        }
        if !has_mix {
            add_per(&mut per, &t.provider, [turns, n[1], n[2], n[3], n[4], cost, ct]);
            if t.model.is_empty() {
                let mname = if t.provider.is_empty() { "Unknown" } else { t.provider.as_str() };
                add_model(&mut by_model, mname, turns, tok, cost, ct);
            } else {
                let mname = nice_cache.entry(t.model.as_str()).or_insert_with(|| model_nice(&t.model).0);
                add_model(&mut by_model, mname.as_str(), turns, tok, cost, ct);
            }
        }

        while td_it.peek().is_some_and(|(k, _)| &k[td_pre.len()..] < id) {
            td_it.next();
        }
        if td_it.peek().is_some_and(|(k, _)| &k[td_pre.len()..] == id) {
            if let Some((_, td)) = td_it.next() {
                let mut it = td.splitn(3, '|');
                if it.next() == Some(today_day) {
                    let dn = parse_n8(it.next().unwrap_or(""));
                    if dn[0] > 0 {
                        today_tot[0] += dn[0];
                        today_tot[1] += dn[1] + dn[2] + dn[3] + dn[4];
                        today_tot[2] += dn[6];
                        today_tot[3] += dn[7];
                    }
                }
            }
        }

        // Fast-path top-5 tracking: skip title/tags/effort/speed work for threads outside the top 5
        if top5.len() == 5 {
            let last = &top5[4];
            if cost < last.cost || (cost == last.cost && tok < last.tok) {
                continue;
            }
        }
        let title: String = if t.title.trim().is_empty() {
            id.to_string()
        } else {
            t.title.trim().chars().take(42).collect()
        };
        if top5.len() == 5 {
            let last = &top5[4];
            if cost == last.cost && tok == last.tok && title >= last.title {
                continue;
            }
        }
        let pos = top5.iter().position(|e| {
            cost > e.cost
                || (cost == e.cost && (tok > e.tok || (tok == e.tok && title < e.title)))
        }).unwrap_or(top5.len());
        top5.insert(pos, TopEntry { id, thread: t, title, turns, tok, cost, ct });
        if top5.len() > 5 {
            top5.truncate(5);
        }
    }

    let line = |a: &[u64; 7]| format!("{} turn{} · input {} · cache read {} · cache write {} · output {} · {}", num(a[0]), if a[0] == 1 { "" } else { "s" }, num(a[1]), num(a[2]), num(a[3]), num(a[4]), if a[6] == 0 { "cost not reported".to_string() } else { usd(a[5]) });
    if per.is_empty() { return vec![row("Tokens and cost", "No turns counted yet.", vec![])] }
    let mut all = [0u64; 7]; for a in per.values() { for i in 0..7 { all[i] += a[i]; } }
    let total_tok = all[1] + all[2] + all[3] + all[4];
    let turns = |n: u64| format!("{} turn{}", num(n), if n == 1 { "" } else { "s" });
    let cost = |c: u64, ct: u64| if ct == 0 { "cost not reported".to_string() } else { money(c) };
    // spend against the most of its own list (both are in order of spend), drawn as a bar by a client that knows `meter`; none where the cost is not reported
    let share = |label: &str, note: String, c: u64, ct: u64, most: u64| { let mut r = row(label, &note, vec![]); if ct > 0 && most > 0 { r["meter"] = json!(c as f64 / most as f64); } r };
    let mut v = vec![];
    if today_tot[0] > 0 { v.push(row("Today", &format!("{} · {} tokens · {}", turns(today_tot[0]), human(today_tot[1]), cost(today_tot[2], today_tot[3])), vec![])); }
    v.push(row("All threads", &format!("{} · {} tokens · {}", turns(all[0]), human(total_tok), cost(all[5], all[6])), vec![]));
    if !by_model.is_empty() {
        let mut ms: Vec<(String, u64, u64, u64, u64)> = by_model.into_iter().map(|(m, (tr, tk, c, ct))| (m, tr, tk, c, ct)).collect();
        ms.sort_by(|a, b| b.3.cmp(&a.3).then(b.2.cmp(&a.2)).then(a.0.cmp(&b.0)));
        v.push(head("By model"));
        ms.truncate(5); let most = ms.iter().filter(|m| m.4 > 0).map(|m| m.3).max().unwrap_or(0);
        v.extend(ms.into_iter().map(|(m, tr, tk, c, ct)| share(&m, format!("{} · {} · {}", turns(tr), human(tk), cost(c, ct)), c, ct, most)));
    }
    if !top5.is_empty() {
        v.push(head("Top threads by spend"));
        let mut kbuf = String::with_capacity(48);
        let most = top5.iter().filter(|e| e.ct > 0).map(|e| e.cost).max().unwrap_or(0);
        for e in top5 {
            let mut tags: Vec<String> = Vec::with_capacity(3);
            if !e.thread.model.is_empty() {
                tags.push(model_nice(&e.thread.model).0);
            } else if !e.thread.provider.is_empty() {
                tags.push(e.thread.provider.clone());
            }
            kbuf.clear(); kbuf.push_str("effort."); kbuf.push_str(e.id);
            let eff = set(st, &kbuf, "");
            if !eff.is_empty() { tags.push(eff.to_string()); }
            kbuf.clear(); kbuf.push_str("speed."); kbuf.push_str(e.id);
            let spd = set(st, &kbuf, "");
            if !spd.is_empty() { tags.push(crate::agents::speed::label(spd).to_string()); }
            let meta = if tags.is_empty() { String::new() } else { format!("{} · ", tags.join("/")) };
            v.push(share(&e.title, format!("{meta}{} · {} · {}", turns(e.turns), human(e.tok), cost(e.cost, e.ct)), e.cost, e.ct, most));
        }
    }
    // the exact counts of each provider, split by kind
    v.push(fold("Token breakdown", &format!("{} tokens", human(total_tok))));
    v.extend(per.iter().map(|(p, a)| adv(row(if p.is_empty() { "Unknown provider" } else { p }, &line(a), vec![]))));
    v.push(adv(row("Every provider", &line(&all), vec![])));
    v
}

/// Settings > Ring (docs/ring.md): the rows the phones get too (voice/ringpage.rs), from the hub's `ring.setup` and `ring.notes`, the search field as typed here.
fn ring(st: &State, session: &Value, info: &Value) -> Vec<Value> {
    let parsed = |k: &str| info[k].as_str().and_then(|t| serde_json::from_str::<Value>(t).ok()).unwrap_or(Value::Null);
    let zone = super::thread::person_zone(st).unwrap_or_else(super::tz::Rule::utc);
    crate::voice::ringpage::rows(&parsed("ring.setup"), &parsed("ring.notes"), s(info, "ring.busy"), draft(session, "@f.ringq"), &|t| super::thread::clock(t, 0, &zone), false)
}

/// Settings > MCP (mcpx/page.rs): the hub's rows from `info["mcp"]`, the page's state in `@mcp.*` drafts and what is typed in `@f.m*`.
fn mcp_get(session: &Value) -> impl Fn(&str) -> Option<String> + Sync + '_ {
    move |k: &str| { let key = if crate::mcpx::page::UI_KEYS.contains(&k) { format!("@mcp.{k}") } else { format!("@f.{k}") }; session["drafts"][key.as_str()].as_str().map(str::to_string) }
}
fn mcp(session: &Value, info: &Value) -> Vec<Value> {
    let m: Value = info["mcp"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
    if m.is_null() { return vec![row("MCP servers", "Not running on this hub.", vec![])] }
    let get = mcp_get(session);
    crate::mcpx::page::rows(&m, &crate::mcpx::page::Ui { get: &get }, crate::hub::now_ms() / 1000)
}
fn mcp_patch(p: serde_json::Map<String, Value>) -> Value {
    let mut d = serde_json::Map::new();
    for (k, v) in p { let key = if crate::mcpx::page::UI_KEYS.contains(&k.as_str()) { format!("@mcp.{k}") } else { format!("@f.{k}") }; d.insert(key, v); }
    json!({"drafts": d})
}

/// Settings > Skills (skillx/page.rs): the hub's rows from `info["skills"]`, state in `@skill.*` drafts and `@f.sk*`.
fn skills_get(session: &Value) -> impl Fn(&str) -> Option<String> + Sync + '_ {
    move |k: &str| {
        let key = if crate::skillx::page::UI_KEYS.contains(&k) { format!("@skill.{k}") } else { format!("@f.{k}") };
        session["drafts"][key.as_str()].as_str().map(str::to_string)
    }
}
fn skills(session: &Value, info: &Value) -> Vec<Value> {
    let m: Value = info["skills"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
    if m.is_null() { return vec![row("Skills", "Not running on this hub.", vec![])] }
    let get = skills_get(session);
    crate::skillx::page::rows(&m, &crate::skillx::page::Ui { get: &get })
}
fn skills_patch(p: serde_json::Map<String, Value>) -> Value {
    let mut d = serde_json::Map::new();
    for (k, v) in p {
        let key = if crate::skillx::page::UI_KEYS.contains(&k.as_str()) { format!("@skill.{k}") } else { format!("@f.{k}") };
        d.insert(key, v);
    }
    json!({"drafts": d})
}

/// A section's name inside a page: a row of only its label, which the clients draw as a heading.
fn head(label: &str) -> Value { row(label, "", vec![]) }
/// A heading that opens a fold of its own under the page (`fold`), its rows after it marked `adv`: `now` is how they are set, said on the shut fold ("" says how many
/// they are). A client that does not know the mark draws it as a line of its one Advanced fold.
fn fold(label: &str, now: &str) -> Value { let mut r = adv(row(label, now, vec![])); r["fold"] = json!(true); r }
/// The preset the viewers' mouse follows, for its shut fold: one name when both kinds have it.
fn mouse_preset(st: &State) -> &'static str {
    use crate::mouse::Kind;
    match (preset_of(st, Kind::Plot), preset_of(st, Kind::Solid)) { (a, b) if a == b => a, ("KiCad", "Legacy") => "KiCad · Legacy", ("Legacy", "KiCad") => "Legacy · KiCad", _ => "Custom" }
}
/// One kind of viewer's preset by name, "Custom" once an input of it was changed.
fn preset_of(st: &State, k: crate::mouse::Kind) -> &'static str {
    let x = crate::mouse::Scheme::parse(k, set(st, k.key(), ""));
    if x.custom(k) { "Custom" } else if x.base == crate::mouse::Preset::Kicad { "KiCad" } else { "Legacy" }
}
/// A project as a list of rights names it: its title, with its id when another project of the whole list has the same one. Named where the rows are made,
/// before any client parts them, so the one that may and the one that must ask are told apart wherever each ends up.
pub fn project_name<'a>(id: &str, title: &str, titles: impl Iterator<Item = &'a str>) -> String {
    if titles.filter(|t| *t == title).count() > 1 || title.is_empty() { format!("{title} · {id}").trim_start_matches(" · ").to_string() } else { title.to_string() }
}
/// A list to choose one project from (a client's searchable list): `opts` are (what choosing sends, its name, `project_name`).
fn project_pick(id: &str, action: &str, opts: Vec<(String, String)>) -> Value {
    json!({"id": id, "action": action, "current": "", "currentLabel": "Choose a project…", "placeholder": "Search projects…",
        "options": opts.iter().map(|(v, t)| json!({"value": v, "label": t})).collect::<Vec<_>>()})
}
/// The sandbox's rows as the desktop's page has them: what is in force and the choice stay; what each profile allows and what the machine can enforce are one
/// fold, and the projects another, where only those with a profile of their own have a row. Choosing another project gives it the hub's profile as its own
/// (nothing about it changes until a different one is pressed), and Reset takes it back.
fn sandbox_folded(rows: Vec<Value>) -> Vec<Value> {
    let now = rows.iter().find_map(|r| r["badge"].as_str()).unwrap_or("").to_string();
    let (mut main, mut about, mut own, mut rest, mut checks) = (vec![], vec![], vec![], vec![], false);
    let hub = rows.iter().find(|r| r["label"] == "Profile").and_then(|r| r["buttons"].as_array()).and_then(|b| b.iter().find(|b| b["on"] == true)).and_then(|b| b["value"].as_str()?.split_once('=').map(|(_, v)| v.to_string())).unwrap_or_default();
    for r in rows {
        let l = s(&r, "label");
        if r["project"].is_string() {
            if r["changed"] == true { own.push(adv(r)) }
            else if let Some(key) = r["buttons"][0]["value"].as_str() { rest.push((format!("{key}{hub}"), l.to_string())) }
        } else if l == "Projects" { continue }
        else if l == "What this machine can enforce" { checks = true; about.push(adv(r)) }
        else if checks || l.ends_with(" allows") { about.push(adv(r)) }
        else { main.push(r) }
    }
    main.push(fold("What the sandbox allows", &now)); main.extend(about);
    if !own.is_empty() || !rest.is_empty() {
        main.push(fold("Sandbox by project", &if own.is_empty() { "All follow the profile above".to_string() } else { format!("{} with their own", own.len()) }));
        main.extend(own);
        if !rest.is_empty() { let mut r = adv(row("Give a project its own profile", "", vec![])); r["select"] = project_pick("sandbox-project", "setting", rest); main.push(r); }
    }
    main
}
/// A page's rows without its per-project "ask or allow" rows (`action` presses), and those rows.
fn asks_folded(rows: Vec<Value>, action: &str) -> (Vec<Value>, Vec<Value>) {
    let (asks, rest): (Vec<Value>, Vec<Value>) = rows.into_iter().partition(|r| r["buttons"].as_array().map_or(false, |b| b.iter().any(|b| b["action"] == action)));
    (rest.into_iter().filter(|r| r["asks"] != true).collect(), asks)
}
/// The tool servers' and skills' pages start with a bar of buttons whose title the window leaves out (it was the page's own name): among the other parts of
/// one page, that title is a heading over it.
fn titled(rows: Vec<Value>) -> Vec<Value> {
    let title = rows.first().filter(|r| r["kind"] == "head").map(|r| head(s(r, "label")));
    title.into_iter().chain(rows).collect()
}
/// Which projects' agents may add tool servers and skills with scripts without asking, two lists apart: a row for each project that may, and one to let another.
/// Nothing is said when the hub serves neither.
fn server_changes(servers: Vec<Value>, skills: Vec<Value>) -> Vec<Value> {
    if servers.is_empty() && skills.is_empty() { return vec![] }
    let allowed = |r: &Value| r["buttons"][1]["on"] == true;
    let n = servers.iter().chain(&skills).filter(|r| allowed(r)).count();
    let mut v = vec![fold("Server changes", &if n == 0 { "Ask first".to_string() } else { format!("{n} without asking") })];
    for (rows, label, note, id, action) in [(servers, "Add tool servers without asking", "A server runs code on this machine.", "mcp-project", "mcp-allow"), (skills, "Add scripted skills without asking", "A script runs code on this machine.", "skill-project", "skill-allow")] {
        if rows.is_empty() { continue }
        let (on, off): (Vec<Value>, Vec<Value>) = rows.into_iter().partition(allowed);
        let mut pick = adv(row(label, note, vec![]));
        let opts: Vec<(String, String)> = off.iter().filter_map(|r| { let v = r["buttons"][1]["value"].as_str()?; Some((v.to_string(), s(r, "label").to_string())) }).collect();
        if !opts.is_empty() { pick["select"] = project_pick(id, action, opts); }
        v.push(pick);
        v.extend(on.into_iter().map(adv));
    }
    v
}
/// The skills Backplane comes with, under a fold of their own.
fn built_in_folded(rows: Vec<Value>) -> Vec<Value> {
    let Some(at) = rows.iter().position(|r| r["kind"] == "group" && r["label"] == "Built in") else { return rows };
    let mut rows = rows; let tail = rows.split_off(at + 1); rows.pop();
    if tail.is_empty() { return rows }
    rows.push(fold("Built-in skills", "")); rows.extend(tail.into_iter().map(adv)); rows
}
/// The CAD programs' rows with their path boxes under a fold: a program's own row says what was found and what a set path did. A program that is not here
/// and can be installed is one row with that button.
fn paths_folded(rows: Vec<Value>) -> Vec<Value> {
    let (mut main, mut paths, mut set_n, mut hint) = (vec![], vec![], 0, String::new());
    for mut r in rows {
        if r["fields"][0]["name"].as_str().map_or(false, |n| matches!(n, "kpath" | "fpath" | "scpath" | "tsci")) {
            if !s(&r["fields"][0], "value").trim().is_empty() { set_n += 1; }
            let (note, empty) = s(&r, "note").rsplit_once('\n').map_or((s(&r, "note").to_string(), String::new()), |(a, b)| (a.to_string(), b.to_string()));
            let label = s(&r, "label").to_string();
            let mut path = adv(row(&format!("{label} path"), &empty, vec![])); path["fields"] = r["fields"].take(); path["buttons"] = r["buttons"].take(); paths.push(path);
            let mut found = row(&label, &note, vec![]); if note.contains("Nothing runs ") || note.contains("not found at ") || note.contains("not found in that") { found["tone"] = json!("warn"); }
            hint = label; main.push(found); continue
        }
        // Install FreeCAD, right after FreeCAD's row that found none: that row's button
        let offer = r["buttons"].as_array().map_or(false, |b| b.len() == 1 && s(&b[0], "action").ends_with("-install-ask")) && r["tone"].is_null() && s(&r, "label") == format!("Install {hint}");
        if let (true, Some(last)) = (offer, main.last_mut().filter(|m| m["tone"].is_null() && s(m, "label") == hint)) { last["note"] = r["note"].take(); last["buttons"] = r["buttons"].take(); continue }
        main.push(r);
    }
    main.push(fold("Custom paths", &format!("{set_n} paths set"))); main.extend(paths); main
}
/// The set-up lists of paired machines (net/machinespage.rs `setup_rows`). One list, or one with something under way or wrong, stays where it is; the
/// others, when there are several, are a fold each at the page's end that says how far it is. Two machines of one name are told apart by their address.
fn guides_folded(rows: Vec<Value>, d: &Value) -> Vec<Value> {
    let starts = |r: &Value| r["intro"] == true && s(r, "label").starts_with("Set up ");
    if rows.iter().filter(|r| starts(r)).count() < 2 { return rows }
    let (mut out, mut folded, mut it) = (vec![], vec![], rows.into_iter().peekable());
    while let Some(first) = it.next() {
        if !starts(&first) { out.push(first); continue }
        let mut steps = vec![];
        while let Some(r) = it.next_if(|r| r["step"].is_string() || r["sub"] == true) { steps.push(r); }
        let idle = steps.iter().all(|r| r["sub"] != true && r["tone"] != "bad") && steps.iter().any(|r| matches!(s(r, "phase"), "checking" | "offline" | "ready"));
        if !idle { out.push(first); out.extend(steps); continue }
        let id = steps.iter().flat_map(|r| r["buttons"].as_array().into_iter().flatten()).map(|b| s(b, "value")).find(|v| !v.is_empty()).unwrap_or("").to_string();
        let linked = || d["linked"].as_array().into_iter().flatten();
        let me = linked().find(|l| s(l, "id") == id);
        let twin = me.map_or(false, |m| linked().filter(|l| s(l, "name") == s(m, "name")).count() > 1);
        let mut sum = format!("{} of {} done", steps.iter().filter(|r| r["step"] == "done").count(), steps.iter().filter(|r| r["step"].is_string()).count());
        if let (true, Some(m)) = (twin, me) { sum = format!("{} · {sum}", s(m, "url").split("://").last().unwrap_or("")); }
        folded.push(fold(s(&first, "label"), &sum)); folded.extend(steps.into_iter().map(adv));
    }
    out.extend(folded); out
}
/// Settings → Devices as the window shows it: the devices page with headings for Web UI, Paired devices and Shared files.
fn devices_and_web(st: &State, session: &Value, info: &Value) -> Vec<Value> {
    devices_inner(st, session, info, true)
}

/// Rarely needed: a client folds these under Advanced at the end of the page; a client that does not know the mark draws them where they are, last
/// (`mark_adv` puts them last). A heading marked so comes only before rows marked so.
fn adv(mut r: Value) -> Value { r["adv"] = json!(true); r }
/// The rows each page marks rarely needed by their label (a label ending in "…" is a prefix), on the desktop's pages (`rows_of`) and in the
/// phones' replies (`voice.page`, `notify.page`, `machines.page`) alike. Whole parts a page adds under Advanced (the webhook, Developer, the
/// failover order...) are marked where the page adds them.
const ADV: &[(&str, &[&str])] = &[
    ("notifications", &["iPhones that hear a push"]),
    ("voice", &["Dictionary", "Learned fixes", "How eager", "End of turn: Jev…", "Jev check", "Voice commands", "Send after silence"]),
    ("machines", &["Rename a machine", "This machine stays on"]),
];
/// Page `page`'s rows with the ones `ADV` names marked rarely needed (`adv`), and every row so marked after the others, each part in its own
/// order. A row that warns (`tone`) is never marked: a move that failed or a check's warning stays in sight; nor is a machine's own row, which
/// is named by the person and may be called like one of these.
pub fn mark_adv(page: &str, rows: Vec<Value>) -> Vec<Value> {
    let names = ADV.iter().find(|(p, _)| *p == page).map_or(&[][..], |(_, l)| *l);
    let named = |l: &str| names.iter().any(|n| n.strip_suffix('…').map_or(*n == l, |pre| l.starts_with(pre)));
    let machine = |r: &Value| r["machine"].is_string() || r["buttons"].as_array().map_or(false, |b| b.iter().any(|b| matches!(s(b, "action"), "machine-remove" | "machine-introduce")));
    let rows = rows.into_iter().map(|r| if named(s(&r, "label")) && r["tone"].is_null() && !machine(&r) { adv(r) } else { r });
    let (mut v, last): (Vec<Value>, Vec<Value>) = rows.partition(|r| r["adv"] != true);
    v.extend(last); v
}
/// The mouse and trackpad rows: the zoom direction, the side buttons, the trackpad and the two presets, then a fold for each kind's inputs that says
/// which preset they are. `mouse` keeps its order.
fn mouse_page(st: &State) -> Vec<Value> {
    use crate::mouse::Kind;
    let (mut v, mut each) = (vec![], vec![]);
    for r in mouse(st) {
        let kind = match s(&r, "label") { "Board and schematic" => Some(Kind::Plot), "3D and STEP" => Some(Kind::Solid), _ => None };
        if let Some(k) = kind { each.push(fold(&format!("{}: each input", s(&r, "label")), preset_of(st, k))); v.push(r); }
        else if each.is_empty() { v.push(r) } else { each.push(adv(r)) }
    }
    v.extend(each); v
}
/// Settings > Setup after setup's own rows: Import from 0.14, and under Advanced the Developer section.
fn setup_rest(st: &State, info: &Value) -> Vec<Value> {
    let mut r = vec![head("Import from 0.14")]; r.extend(super::onboard::import_rows(info));
    r.push(adv(head("Developer"))); r.extend(developer(st).into_iter().map(adv)); r
}
/// What an empty path box on CAD means, on a line of its row's note (the box's hint is kept short enough to fit it).
fn empty_says(mut rows: Vec<Value>) -> Vec<Value> {
    for r in &mut rows {
        let what = match r["fields"][0]["name"].as_str() { Some("kpath" | "tsci") => "Empty uses the one on PATH.", Some("fpath" | "scpath") => "Empty looks for it.", _ => continue };
        let note = s(r, "note"); r["note"] = json!(if note.is_empty() { what.to_string() } else { format!("{note}\n{what}") });
    }
    rows
}
/// Where Notifications puts the time zone: after the quiet hours' times (their On and Off row when they are off), else at the end.
fn quiet_end(rows: &[Value]) -> usize {
    ["Quiet from and until", "Quiet hours"].iter().find_map(|l| rows.iter().position(|r| r["label"] == *l)).map_or(rows.len(), |i| i + 1)
}
/// One page's rows (without the way back), the rarely needed (`adv`) last, each part in its own order.
fn rows_of(st: &State, session: &Value, info: &Value, p: &str) -> Vec<Value> {
    let rows = match p {
        "general" => {
            let mut r = appearance(st);
            r.extend(browser(st, session));
            r.extend(threads_core(st));
            r.push(fold("Threads & git", ""));
            r.extend(threads_adv(st).into_iter().map(adv));
            r.extend(git(st).into_iter().map(adv));
            r.push(fold("Mouse & trackpad", mouse_preset(st)));
            r.extend(mouse_page(st).into_iter().map(adv));
            r
        }
        "accounts" => {
            let mut r = vec![head("Limits & budgets")];
            r.extend(limits_rows(st, session));
            r.push(head("Usage"));
            r.extend(usage(st));
            r.extend(keys(st, session, info));
            r.push(head("Hardware ordering"));
            r.extend(ordering(st));
            let chain = crate::settings::fallback::chain_of(st.settings.get("fallback.chain").map(String::as_str));
            let on = crate::settings::fallback::chain_on(st.settings.get("fallback.on").map(String::as_str));
            r.push(fold("Failover", &if on { chain.iter().map(|t| crate::settings::fallback::provider_name(&t.provider).to_string()).collect::<Vec<_>>().join(" · ") } else { "Off".into() }));
            r.extend(fallback(st, info).into_iter().map(adv));
            r
        }
        "enterprise" => vec![],
        // the time zone right after the quiet hours it governs (`notifications` itself is the phones' page too, which has no zone rows)
        "notifications" => {
            let mut r = notifications(st, session, info);
            let at = quiet_end(&r);
            r.splice(at..at, timezone(st, session, info));
            r.extend(webhook(st, session).into_iter().map(adv));
            r
        }
        "agents" => {
            let mut a = agents(st, info);
            a.extend(focus_rows(st));
            a.extend(sandbox_folded(sandbox(st, session, info)));
            let (sk, sk_ask) = asks_folded(skills(session, info), "skill-allow");
            let (mc, mc_ask) = asks_folded(mcp(session, info), "mcp-allow");
            a.extend(titled(built_in_folded(sk)));
            a.extend(titled(mc));
            a.extend(rules(st, session));
            a.extend(server_changes(mc_ask, sk_ask));
            a.push(fold("Titles & commit messages", &crate::settings::fallback::provider_name(match set(st, "text.provider", "claude").trim() { "" => "claude", p => p })));
            a.extend(writing(st, info).into_iter().map(adv));
            a
        }
        "voice" => {
            let mut r = voice(st, session, info);
            r.push(head("Ring & recordings"));
            r.extend(ring(st, session, info));
            r
        }
        "machines" => {
            let mut r = devices_and_web(st, session, info);
            let d = &info["machines"];
            let hidden: Vec<String> = d["linked"].as_array().into_iter().flatten().filter_map(|l| l["id"].as_str()).filter(|id| !set(st, &crate::net::machinespage::hide_key(id), "").is_empty()).map(str::to_string).collect();
            let get = |k: &str| set(st, k, "").to_string();
            let tools: Vec<String> = d["linked"].as_array().into_iter().flatten().filter_map(|l| l["id"].as_str()).filter(|id| crate::net::machinespage::tools_allowed(&get, id)).map(str::to_string).collect();
            let bot = st.bots_nav.get(set(st, "uber.bot", "")).map_or("", |b| b.name.as_str());
            let m = crate::net::machinespage::page(&crate::net::machinespage::Facts { d, info, uber: !set(st, "uber.bot", "").is_empty(), home_at: set(st, "home.at", ""), stays_on: set(st, crate::net::alwayson::other::STAYS_ON, "") == "on", hidden, bot, tools },
                &|k| draft(session, &format!("@f.{k}")).to_string());
            if !m.is_empty() {
                r.push(head("Linked computers"));
                r.extend(m);
            }
            r
        }
        "editors" => paths_folded(empty_says(cad(st, session, info))),
        "labs" => {
            use crate::agents::mcp::{kicad_code::SETTING, pilot::SUPPORTED};
            let mut r = if SUPPORTED {
                row("KiCad Code Mode", "Agents read and edit KiCad designs in sandboxed JavaScript. Start a new thread to use it.",
                    chips(&["off", "on"], onoff(set(st, SETTING, "off") == "on"), SETTING))
            } else {
                row("KiCad Code Mode", "Needs a Linux hub with sandbox support.", vec![])
            };
            r["beta"] = json!(true);
            vec![r]
        }
        "about" => {
            let mut r = updates(st, info);
            r.extend(about(info));
            r.push(head("Privacy"));
            r.extend(privacy(st, info));
            let nets = net(info);
            r.push(fold("Network", s(&nets[0], "label")));
            r.extend(nets.into_iter().map(adv));
            r.push(fold("Setup & migration", ""));
            r.extend(super::onboard::settings_rows(st, session, info, &super::onboard::Client::of(info), &super::onboard::home_dir()).into_iter().map(adv));
            r.extend(setup_rest(st, info).into_iter().map(adv));
            r
        }
        _ => vec![],
    };
    let rows = mark_adv(p, rows);
    if p == "machines" { guides_folded(rows, &info["machines"]) } else { rows }
}
/// Plain words the Settings search also finds a row by, keyed by its label: what it does, or what it was called (`also` on the menu row). A test holds
/// that every label here is a row of some page, so none goes stale.
const ALSO: &[(&str, &str)] = &[("Quiet hours", "night do not disturb dnd silence mute sleep schedule"), ("Needs me", "approvals questions blocked"), ("Settled", "finished done failed merged"),
    ("Everything", "all turns"), ("Urgent asks come through", "urgent night"), ("Time zone", "timezone clock utc"), ("Webhook", "http post hook slack"),
    ("Hub default theme", "theme dark mode light mode colours colors palette appearance"), ("Thread list", "sidebar projects active"), ("Group projects", "sidebar folders owner"),
    ("Worker grace (minutes)", "settle idle archive"), ("Personal grace (minutes)", "settle archive"), ("Continue after a restart", "resume restart"),
    ("New threads work in", "worktree branch git local"), ("Budgets and limits", "budget limits turns posts tokens cap unlimited disable swarm room quota spend"), ("Default per-task budget (USD)", "budget spend limit cost cap max cost task budget money dollars tokens unlimited"), ("Unattended 5-hour usage stop (%)", "quota usage limit 5-hour five hour reserve unattended autonomous routine swarm pause stop percent threshold allowance"), ("Unattended weekly usage stop (%)", "quota usage limit weekly 7-day seven day reserve unattended autonomous routine swarm pause stop percent threshold allowance"), ("Largest attachment (MB)", "upload file size limit"), ("Push commits to the remote automatically", "git push auto"),
    ("Keep Backplane's commits off my branch", "git commits refs"), ("Provider", "default agent claude codex"), ("Model", "default model opus fable sonnet effort"),
    ("Show thinking", "reasoning thoughts"), ("Failover order", "fallback usage limit accounts switch"), ("Writing: provider", "titles names commit messages small model"),
    ("API keys", "api key token secret credential vault"), ("New key", "api key token secret credential env environment variable"),
    ("Speech to text", "dictation transcribe whisper voice mic microphone audio"), ("Always on", "hands free listen"), ("Send when I'm done", "end of turn auto send"),
    ("KiCad", "path kicad-cli install cad pcb schematic board eda"), ("FreeCAD", "path install mechanical cad 3d step"), ("SolidCraft", "path install step cad 3d mechanical"), ("Mech tab", "mechanical viewer step 3d cad solidcraft freecad"),
    ("Board 3D", "render model cad pcb 3d"), ("Open designs in", "viewer kicad editor cad pcb schematic"), ("Plan before routing", "routing plan approve"),
    ("Show tray icon", "system tray menu bar status icon"), ("Start page", "browser home new tab"), ("Zoom direction", "scroll wheel invert natural"), ("Back and forward buttons", "mouse thumb side button xbutton navigate history previous next"), ("Trackpad natural scroll", "scroll trackpad pan natural invert reverse direction macos"), ("Ordering", "buy it order boards parts purchase"),
    ("Price estimates", "buy it quote cost"), ("Add a device", "pair phone qr code link android iphone"), ("Browser access", "web ui https tailscale proxy network remote"),
    ("Pair another computer", "link machine code cloud vm uberbot move agents sign in"), ("Update channel", "updates version stable beta nightly upgrade proxy offline firewall"), ("Pairing link", "network tailscale proxy vpn remote pair"),
    ("Share anonymous usage", "telemetry analytics privacy data"), ("Replay first run", "setup onboarding again"), ("Standing rules", "instructions always")];
fn also(label: &str) -> &'static str {
    if let Some((_, a)) = ALSO.iter().find(|(l, _)| *l == label) { return a; }
    if label.starts_with("Tailscale:") { return "network tailnet vpn proxy offline firewall remote"; }
    ""
}
/// What the Settings search looks through for page `id` besides its title, from the rows the page has as things stand (a row the page does not
/// show now, Install FreeCAD with FreeCAD found, is not found): its rows' labels, one a line (`words`), each of those rows' note on the same line
/// of `notes` (a note's own line breaks are spaces there) and its plain search words on the same line of `also` (`ALSO`).
/// Headings are left out (a page is found by them through its `aka`). (Setup's own rows read the disk: it is found by its title, its `aka` and
/// Developer's rows.)
fn page_words(st: &State, session: &Value, info: &Value, id: &str) -> (String, String, String) {
    let rows = if id == "about" {
        let mut r = updates(st, info);
        r.extend(about(info));
        r.extend(privacy(st, info));
        r.extend(net(info));
        r.extend(developer(st));
        r
    } else {
        rows_of(st, session, info, id)
    };
    // a heading (a label and nothing else: Git, Web UI, Paired devices) is not a setting, and a search does not list it; a page is found by its
    // headings' names through its `aka` (what Devices shows only once browser access is on, or something is paired or shared, too)
    let empty = |r: &Value, k: &str| r[k].as_array().map_or(true, Vec::is_empty);
    let heading = |r: &Value| r["fold"] == true || r["note"].as_str().unwrap_or("").is_empty() && empty(r, "buttons") && empty(r, "fields") && empty(r, "qr") && r["slider"].is_null();
    let found: Vec<(&str, String)> = rows.iter().filter(|r| !heading(r)).filter_map(|r| Some((r["label"].as_str().filter(|l| !l.is_empty())?, r["note"].as_str().unwrap_or("").replace('\n', " ")))).collect();
    (found.iter().map(|(l, _)| *l).collect::<Vec<_>>().join("\n"), found.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join("\n"), found.iter().map(|(l, _)| also(l)).collect::<Vec<_>>().join("\n"))
}

/// What was changed on a page: each row of `rows` whose lit choice is not the one a fresh hub lights (`fresh`: the same page built from
/// `State::default()`), the two matched by label and by which of the rows with that label it is, gets `changed`; when its buttons press the same
/// (action, value) in both (their values do not depend on what is set) it also gets `reset`, the fresh hub's lit press. A row with a field, one
/// that lights nothing on either side, or one a fresh hub does not show gets nothing. Choices are told apart by their labels, not their values:
/// a mouse input's values carry the whole scheme, so every input's differ once one is changed (and its Reset is offered only while that one
/// input is all that differs).
pub fn mark_changed(rows: &mut [Value], fresh: &[Value]) {
    let nth = |all: &[Value], i: usize| all[..i].iter().filter(|r| r["label"] == all[i]["label"]).count();
    let lit = |r: &Value| -> Vec<Value> { r["buttons"].as_array().map_or(vec![], |b| b.iter().filter(|b| b["on"] == true).cloned().collect()) };
    let names = |v: &[Value]| -> Vec<String> { v.iter().map(|b| s(b, "label").to_string()).collect() };
    let presses = |r: &Value| -> Vec<(String, String)> { r["buttons"].as_array().map_or(vec![], |b| b.iter().map(|b| (s(b, "action").to_string(), s(b, "value").to_string())).collect()) };
    let all: &[Value] = rows;
    let marks: Vec<Option<Value>> = (0..all.len()).map(|i| {
        let r = &all[i];
        if r["fields"].as_array().map_or(false, |f| !f.is_empty()) { return None }
        let d = fresh.iter().filter(|f| f["label"] == r["label"]).nth(nth(all, i))?;
        let (now, was) = (lit(r), lit(d));
        if now.is_empty() || was.is_empty() || names(&now) == names(&was) { return None }
        Some(if was.len() == 1 && presses(r) == presses(d) { json!({"action": was[0]["action"], "value": was[0]["value"]}) } else { Value::Null })
    }).collect();
    for (r, m) in rows.iter_mut().zip(marks) { let Some(m) = m else { continue }; r["changed"] = json!(true); if !m.is_null() { r["reset"] = m; } }
}

/// The rows shown while the dialog is open: the page menu (no page chosen) or one page, its first row the way back. A page's rows say what
/// differs from a fresh hub (`mark_changed`), but setup's, which read the disk.
pub fn view(st: &State, session: &Value, info: &Value) -> Value {
    prof!("present.settings");
    let p = page(session);
    let rows = if p.is_empty() {
        // `words`, `notes`, `also`: what the page holds, for a client's search (the desktop finds "Group projects" under Appearance, Quiet hours by "night")
        // `group`: the name a client draws once above the group's first page
        // `aka`: other names the page is found by (what it was called before the pages were regrouped), one a line
        PAGES.iter().map(|(id, title)| { let mut r = row(title, "", vec![btn(&format!("{title} ›"), "settings-page", id, false)]); let (words, notes, also) = page_words(st, session, info, id);
            r["words"] = json!(words); r["notes"] = json!(notes); r["also"] = json!(also); r["group"] = json!(group_of(id)); r["aka"] = json!(aka(id)); r }).collect()
    } else {
        let title = PAGES.iter().find(|(id, _)| *id == p).map_or("Settings", |(_, t)| *t);
        let mut back = row(title, "", vec![btn("‹ Settings", "settings-page", "", false)]);
        back["pageId"] = json!(p);
        let mut r = vec![back];
        let mut rows = rows_of(st, session, info, p);
        if p != "about" { mark_changed(&mut rows, &rows_of(&State::default(), session, info, p)); }
        r.extend(rows);
        r
    };
    json!({"rows": rows})
}

// ---- actions ----
fn send(session: &Value, hub: &str, m: &str, p: Value, extra: &mut Vec<Value>, rid: &mut u64) {
    let _ = session;
    extra.push(json!({"type": "send", "hub": hub, "text": json!({"id": *rid, "m": m, "p": p}).to_string()}));
    *rid += 1;
}

/// Ui.act's settings cases. None for what is not Settings'.
pub fn act(hub: &str, session: &Value, action: &str, value: &str) -> Option<Out> {
    let mut rid = session["rid"].as_u64().unwrap_or(1);
    let mut cmds = vec![];
    let patch = match action {
        // opening Settings shuts the viewer beside the thread (0.14's Settings.viewer.shut): Settings takes the room
        "flag" if value == "settings" => { let opening = !is_open(session); let mut p = json!({"open": {"settings": opening}});
            if opening { let (shut, c) = super::viewer::shut(hub, session); crate::session::patch::merge(&mut p, &shut); cmds.extend(c); if let Some(r) = p["rid"].as_u64() { rid = r; } } p }
        "settings-page" => {
            let value = canon(value);
            let p = if PAGES.iter().any(|(id, _)| *id == value) { value } else { "" };
            // opening a page (Notifications holds the webhook) fills its fields from the saved settings (Settings.seed): the drafts are dropped so the saved values show
            if p == "voice" { send(session, hub, "bots.voice", json!({"op": "status"}), &mut cmds, &mut rid); } // what is downloaded, the key's mask and the microphones are read afresh
            if p == "voice" { send(session, hub, "ring.search", json!({}), &mut cmds, &mut rid); } // the list and the setup as they stand now, the search kept
            if p == "machines" { send(session, hub, "machines.page.act", json!({"action": "machine-steps-refresh", "value": "", "fields": {}}), &mut cmds, &mut rid); } // each linked machine is asked what agents it has
            let mut patch = json!({"drafts": {"@settings.page": p, "@f.whurl": Value::Null, "@f.qfrom": Value::Null, "@f.qto": Value::Null, "@quiet.err": "", "@f.whsec": Value::Null, "@hook.err": "", "@f.tzname": "", "@tz.err": "", "@f.kpath": Value::Null, "@f.fpath": Value::Null, "@kinstall": "", "@f.kname": "", "@keys.rm": "", "@key.err": ""}});
            // a page asked for while Settings is shut (the KiCad pane's Install Backplane KiCad): Settings opens on it in this one action. A
            // flag sent just before it carries the same session, so this one's answer would overwrite its opening and leave Settings shut
            if !p.is_empty() && !is_open(session) {
                let (shut, c) = super::viewer::shut(hub, session); crate::session::patch::merge(&mut patch, &json!({"open": {"settings": true}})); crate::session::patch::merge(&mut patch, &shut); cmds.extend(c);
                if let Some(r) = patch["rid"].as_u64() { rid = r; }
            }
            patch
        }
        "dev-star" => { send(session, hub, "star.replay", json!({}), &mut cmds, &mut rid); json!({"open": {"settings": false}}) }
        "agent-update" => { send(session, hub, "onboard.install", json!({"tool": format!("update:{value}")}), &mut cmds, &mut rid); json!({}) }
        "update-check" => { send(session, hub, "update.check", json!({}), &mut cmds, &mut rid); json!({}) }
        "update-now" => { send(session, hub, "update.now", json!({}), &mut cmds, &mut rid); json!({}) }
        "fleet-update-start" => {
            let params = if value.is_empty() { json!({}) } else { json!({"machines": [value]}) };
            send(session, hub, "fleet.update.start", params, &mut cmds, &mut rid);
            json!({})
        }
        "fleet-update-cancel" => { send(session, hub, "fleet.update.cancel", json!({}), &mut cmds, &mut rid); json!({}) }
        "fleet-update-retry-failed" => { send(session, hub, "fleet.update.start", json!({"retryFailed": true}), &mut cmds, &mut rid); json!({}) }
        "fleet-update-retry" => {
            let params = match value.split_once('\u{1f}') {
                Some((m, prov)) if !prov.is_empty() => json!({"machines": [m], "providers": [prov]}),
                Some((m, _)) if !m.is_empty() => json!({"machines": [m]}),
                _ if !value.is_empty() => json!({"machines": [value]}),
                _ => json!({}),
            };
            send(session, hub, "fleet.update.start", params, &mut cmds, &mut rid);
            json!({})
        }
        "rule-add" | "board-add" => {
            let (f, m, body) = if action == "rule-add" { ("@f.rtext", "rules.set", "rule") } else { ("@f.btitle", "board.set", "item") };
            let text = draft(session, f).trim().to_string(); if text.is_empty() { return Some(Out { patch: json!({}), cmds }) }
            let key = if body == "rule" { "text" } else { "title" };
            send(session, hub, m, json!({body: {key: text}}), &mut cmds, &mut rid); json!({"drafts": {f: ""}})
        }
        "rule-on" => { let (id, on) = value.split_once('=')?; send(session, hub, "rules.set", json!({"rule": {"id": id, "on": on == "true"}}), &mut cmds, &mut rid); json!({}) }
        "rule-drop" => { send(session, hub, "rules.drop", json!({"id": value}), &mut cmds, &mut rid); json!({}) }
        "board-done" => { send(session, hub, "board.set", json!({"item": {"id": value, "status": "done"}}), &mut cmds, &mut rid); json!({}) }
        "board-drop" => { send(session, hub, "board.drop", json!({"id": value}), &mut cmds, &mut rid); json!({}) }
        // Devices: an invitation made here (the registry is the hub's own, the same one /auth/invitations uses), a device or a link revoked
        "device-machine-allow" | "device-machine-deny" | "device-web-setup" | "device-web-access" | "device-web-approve" | "device-web-deny" | "device-tailscale-fix" => {
            send(session, hub, "devices.page.act", json!({"action":action,"value":value}), &mut cmds, &mut rid);
            json!({})
        }
        "device-invite" | "device-revoke" | "device-uninvite" | "device-share-revoke" | "device-addr" | "device-lan-on" | "device-lan-off" => return device_act(action, value).map(|patch| Out { patch, cmds }),
        "kicad-path" => {
            if !session["drafts"]["@f.kpath"].is_string() { return Some(Out { patch: json!({}), cmds }) }
            let raw = draft(session, "@f.kpath").trim().to_string();
            send(session, hub, "setting.set", json!({"key": "kicad.path", "value": raw}), &mut cmds, &mut rid);
            json!({"drafts": {"@f.kpath": raw}})
        }
        // Install KiCad: the first press asks (what, from where, into where); Install is the consent the hub needs; Cancel sends nothing
        "kicad-install-ask" => json!({"drafts": {"@kinstall": "ask"}}),
        "kicad-install-cancel" => json!({"drafts": {"@kinstall": ""}}),
        "kicad-install" => {
            if draft(session, "@kinstall") != "ask" { return Some(Out { patch: json!({"drafts": {"@kinstall": "ask"}}), cmds }) }
            send(session, hub, "kicad.install", json!({"consent": true}), &mut cmds, &mut rid); json!({"drafts": {"@kinstall": ""}})
        }
        // Install SolidCraft: asks first, as KiCad's does; the folder of one the person has, and the programs looked for again
        "blender-ask" => json!({"drafts":{"@blender":"ask"}}),
        "blender-cancel" => json!({"drafts":{"@blender":""}}),
        "blender-check" | "blender-select" | "blender-install" => {
            let p = match action {
                "blender-install" if draft(session,"@blender") != "ask" => return Some(Out { patch:json!({"drafts":{"@blender":"ask"}}),cmds }),
                "blender-install" => json!({"action":"install","consent":true}),
                "blender-select" => json!({"action":"select","runtime":value}),
                _ => json!({"action":"status"}),
            };
            send(session,hub,"blender.runtime",p,&mut cmds,&mut rid);
            json!({"drafts":{"@blender":""}})
        }
        "solidcraft-install-ask" => json!({"drafts": {"@scinstall": "ask"}}),
        "solidcraft-install-cancel" => json!({"drafts": {"@scinstall": ""}}),
        "solidcraft-install" => {
            if draft(session, "@scinstall") != "ask" { return Some(Out { patch: json!({"drafts": {"@scinstall": "ask"}}), cmds }) }
            send(session, hub, "editor.solidcraft.install", json!({"consent": true}), &mut cmds, &mut rid); json!({"drafts": {"@scinstall": ""}})
        }
        "solidcraft-path" => {
            if !session["drafts"]["@f.scpath"].is_string() { return Some(Out { patch: json!({}), cmds }) }
            let raw = draft(session, "@f.scpath").trim().to_string();
            send(session, hub, "setting.set", json!({"key": "solidcraft.path", "value": raw}), &mut cmds, &mut rid);
            send(session, hub, "editor.solidcraft.runtime", json!({}), &mut cmds, &mut rid);
            json!({"drafts": {"@f.scpath": raw}})
        }
        "freecad-install-ask" => json!({"drafts": {"@finstall": "ask"}}),
        "freecad-install-cancel" => json!({"drafts": {"@finstall": ""}}),
        "freecad-install" => {
            if draft(session, "@finstall") != "ask" { return Some(Out { patch: json!({"drafts": {"@finstall": "ask"}}), cmds }) }
            send(session, hub, "onboard.install", json!({"tool": "freecad"}), &mut cmds, &mut rid); json!({"drafts": {"@finstall": ""}})
        }
        "tscircuit-path" => {
            let raw = session["drafts"]["@f.tsci"].as_str()?.trim();
            send(session, hub, "setting.set", json!({"key":"tscircuit.path", "value":raw}), &mut cmds, &mut rid);
            json!({"drafts":{"@f.tsci":raw}})
        }
        "freecad-path" => {
            if !session["drafts"]["@f.fpath"].is_string() { return Some(Out { patch: json!({}), cmds }) }
            let raw = draft(session, "@f.fpath").trim().to_string();
            send(session, hub, "setting.set", json!({"key": "freecad.path", "value": raw}), &mut cmds, &mut rid);
            json!({"drafts": {"@f.fpath": raw}})
        }
        // an API key forgotten: the first press asks, the same again forgets it (ApiKeys.del)
        "key-del" => {
            if value.is_empty() { return None }
            if draft(session, "@keys.rm") == value { send(session, hub, "bots.voice", json!({"op": "api-del", "name": value}), &mut cmds, &mut rid); json!({"drafts": {"@keys.rm": ""}}) }
            else { json!({"drafts": {"@keys.rm": value}}) }
        }
        // the client's own answers to the key it saved straight to the hub
        "voice-op" => { send(session, hub, "bots.voice", json!({"op": "page-act", "action": "voice-op", "value": value}), &mut cmds, &mut rid); json!({}) }
        // Ring: setup, hear again, send again and a search go to the hub (voice/ringpage.rs `request`); Show all empties the field
        "ring-op" | "ring-search" => {
            let (m, p) = crate::voice::ringpage::request(action, value, draft(session, "@f.ringq"))?;
            send(session, hub, m, p, &mut cmds, &mut rid);
            if action == "ring-search" && value == "clear" { json!({"drafts": {"@f.ringq": ""}}) } else { json!({}) }
        }
        "voice-always-ignore" => { send(session, hub, "bots.voice", json!({"op": "page-act", "action": "voice-always-ignore", "value": draft(session, "@f.valwign")}), &mut cmds, &mut rid); json!({"drafts": {"@f.valwign": ""}}) }
        "voice-jev-model" => { send(session, hub, "setting.set", json!({"key": crate::voice::eot::MODEL, "value": draft(session, "@f.vjevmodel").trim()}), &mut cmds, &mut rid); json!({"drafts": {"@f.vjevmodel": ""}}) }
        "voice-phrases" => { let (k, v) = crate::voice::page::phrases_setting(draft(session, "@f.vphrase")); send(session, hub, "setting.set", json!({"key": k, "value": v}), &mut cmds, &mut rid); json!({"drafts": {"@f.vphrase": ""}}) }
        "voice-term" => { for (k, v) in crate::voice::page::term_settings(draft(session, "@f.vterm")) { send(session, hub, "setting.set", json!({"key": k, "value": v}), &mut cmds, &mut rid); } json!({"drafts": {"@f.vterm": ""}}) }
        // Machines: every press goes to the hub as machines.page.act, with the fields as typed
        a if a.starts_with("machine-") => {
            let fields = json!({"maddr": draft(session, "@f.maddr"), "mcode": draft(session, "@f.mcode"), "fcode": draft(session, "@f.fcode"), "rfrom": draft(session, "@f.rfrom"), "rname": draft(session, "@f.rname")});
            send(session, hub, "machines.page.act", json!({"action": a, "value": value, "fields": fields}), &mut cmds, &mut rid);
            if a == "machine-pair" { json!({"drafts": {"@f.maddr": "", "@f.mcode": "", "@f.fcode": ""}}) } else if a == "machine-rename" { json!({"drafts": {"@f.rfrom": "", "@f.rname": ""}}) } else { json!({}) }
        }
        // the always-on machine (net/alwayson): every press goes to the hub as alwayson.act, with its two fields as typed
        a if a.starts_with("alwayson-") => {
            let fields = json!({"addr": draft(session, "@f.aonaddr"), "code": draft(session, "@f.aoncode")});
            send(session, hub, "alwayson.act", json!({"action": a, "value": value, "fields": fields}), &mut cmds, &mut rid);
            if a == "alwayson-other-pair" { json!({"drafts": {"@f.aonaddr": "", "@f.aoncode": ""}}) } else { json!({}) }
        }
        a if a.starts_with("enterprise-") => {
            let fields = json!({
                "ent_url": draft(session, "@f.ent_url"),
                "ent_org": draft(session, "@f.ent_org"),
                "ent_token": draft(session, "@f.ent_token"),
            });
            send(session, hub, "enterprise.act", json!({"action": a, "value": value, "fields": fields}), &mut cmds, &mut rid);
            if !draft(session, "@f.ent_token").is_empty() || a == "enterprise-token" {
                json!({"drafts": {"@f.ent_token": ""}})
            } else {
                json!({})
            }
        }
        // MCP: a press that only moves the page stays here; the rest go to the hub as mcp.page.act with the page state and what is typed (the phones send the same)
        a if a.starts_with("mcp-") => {
            let get = mcp_get(session); let ui = crate::mcpx::page::Ui { get: &get };
            if let Some(p) = crate::mcpx::page::step(&ui, a, value) {
                if a == "mcp-view" && value == "import" { send(session, hub, "mcp.page.act", json!({"action": "mcp-scan", "value": "", "desktop": true}), &mut cmds, &mut rid); }
                mcp_patch(p)
            } else {
                let (mut uiv, mut fields) = (serde_json::Map::new(), serde_json::Map::new());
                for k in crate::mcpx::page::UI_KEYS { if let Some(v) = get(k) { uiv.insert(k.into(), json!(v)); } }
                for k in crate::mcpx::page::FIELDS { if let Some(v) = get(k) { fields.insert(k.into(), json!(v)); } }
                send(session, hub, "mcp.page.act", json!({"action": a, "value": value, "ui": uiv, "fields": fields, "desktop": true}), &mut cmds, &mut rid);
                // where the page goes when the hub takes it (a refusal is said at the top of the page): back to the list, or the server's card
                let to = match a { "mcp-add" | "mcp-import" | "mcp-gallery" | "mcp-dup" => Some(String::new()), "mcp-remove" => Some(String::new()), "mcp-save" => Some(format!("open:{value}")), _ => None };
                match to { Some(v) => { let mut p = serde_json::Map::new(); p.insert("view".into(), json!(v)); p.insert("rm".into(), json!("")); p.insert("skip".into(), json!("")); p.insert("imp".into(), json!(""));
                    if a != "mcp-dup" { for f in crate::mcpx::page::FIELDS { p.insert(f.into(), Value::Null); } } mcp_patch(p) } None => json!({}) }
            }
        }
        // Skills: navigation stays here; mutations go to the hub as skill.page.act
        a if a.starts_with("skill-") => {
            let get = skills_get(session); let ui = crate::skillx::page::Ui { get: &get };
            if let Some(p) = crate::skillx::page::step(&ui, a, value) {
                skills_patch(p)
            } else {
                let (mut uiv, mut fields) = (serde_json::Map::new(), serde_json::Map::new());
                for k in crate::skillx::page::UI_KEYS { if let Some(v) = get(k) { uiv.insert(k.into(), json!(v)); } }
                for k in crate::skillx::page::FIELDS { if let Some(v) = get(k) { fields.insert(k.into(), json!(v)); } }
                send(session, hub, "skill.page.act", json!({"action": a, "value": value, "ui": uiv, "fields": fields, "desktop": true}), &mut cmds, &mut rid);
                let to = match a {
                    "skill-add" | "skill-remove" => Some(String::new()),
                    "skill-save" => Some(format!("open:{value}")),
                    _ => None,
                };
                match to {
                    Some(v) => {
                        let mut p = serde_json::Map::new();
                        p.insert("view".into(), json!(v));
                        p.insert("rm".into(), json!(""));
                        for f in crate::skillx::page::FIELDS { p.insert(f.into(), Value::Null); }
                        skills_patch(p)
                    }
                    None => json!({}),
                }
            }
        }
        // Notifications: every press goes to the hub as notify.page.act, with the times as typed (the phones send the same; a box not touched
        // goes empty, which the hub reads as the saved end). Save keeps what it sent in `@quiet.err`: the page says whether the hub can take it.
        a if a.starts_with("notify-") => {
            let fields = json!({"qfrom": draft(session, "@f.qfrom"), "qto": draft(session, "@f.qto")});
            send(session, hub, "notify.page.act", json!({"action": a, "value": value, "fields": fields}), &mut cmds, &mut rid);
            if a == "notify-quiet" && value != "save" { json!({"drafts": {"@f.qfrom": Value::Null, "@f.qto": Value::Null, "@quiet.err": ""}}) } else if a == "notify-quiet" {
                json!({"drafts": {"@quiet.err": format!("{}\u{1f}{}", draft(session, "@f.qfrom"), draft(session, "@f.qto"))}}) } else { json!({}) }
        }
        "notify-sound-test" => json!({}),
        "key-sent" => json!({"drafts": {"@f.kname": "", "@key.err": "", "@keys.rm": ""}}),
        "key-err" => json!({"drafts": {"@key.err": value}}),
        "bfield" => {
            let (name, text) = value.split_once('\u{1f}')?;
            if !matches!(name, "whurl" | "whsec" | "tzname" | "kpath" | "fpath" | "kname" | "vterm" | "rtext" | "btitle" | "maddr" | "mcode" | "fcode" | "rfrom" | "rname" | "qfrom" | "qto" | "sbxrw" | "sbxro" | "aonaddr" | "aoncode" | "mpaste" | "mname" | "mcmd" | "menv" | "mcwd" | "murl" | "mhdr" | "mgarg" | "skname" | "skdesc" | "skbody" | "skpath" | "skgit" | "skref" | "sksub" | "bstart" | "tbudget" | "q5h" | "qwk") { return None }
            json!({"drafts": {format!("@f.{name}"): text}})
        }
        // Sandbox: a folder added or removed, the machine checked again; the hub checks the folder and says why it refuses one (agents/sandbox/rpc.rs)
        a if a.starts_with("sandbox-") => {
            let field = match a { "sandbox-add-rw" => "sbxrw", "sandbox-add-ro" => "sbxro", _ => "" };
            let fields = if field.is_empty() { json!({}) } else { json!({field: draft(session, &format!("@f.{field}"))}) };
            // a thread's sheet allowing a folder says whose project it is for: `<project>\u{1f}<folder>`
            let (project, value) = if a == "sandbox-allow" { value.split_once('\u{1f}').unwrap_or(("", value)) } else { ("", value) };
            send(session, hub, "sandbox.page.act", json!({"action": a, "value": value, "project": project, "fields": fields}), &mut cmds, &mut rid);
            if field.is_empty() { json!({}) } else { json!({"drafts": {format!("@f.{field}"): ""}}) }
        }
        "telemetry-on" => { send(session, hub, "telemetry.choice", json!({"value": "on", "expected": value, "decision": "", "popup": false}), &mut cmds, &mut rid); json!({}) }
        "setting" => {
            let (k, v) = value.split_once('=')?;
            if k.is_empty() { return None }
            send(session, hub, "setting.set", json!({"key": k, "value": v}), &mut cmds, &mut rid);
            json!({})
        }
        "hook-url" => {
            let raw = if session["drafts"]["@f.whurl"].is_string() { draft(session, "@f.whurl").trim().to_string() } else { return Some(Out { patch: json!({}), cmds }) };
            if raw.is_empty() || url_ok(&raw) {
                send(session, hub, "setting.set", json!({"key": "push.webhook.url", "value": raw}), &mut cmds, &mut rid);
                json!({"drafts": {"@hook.err": "", "@f.whurl": raw}})
            } else { json!({"drafts": {"@hook.err": "bad"}}) }
        }
        "hook-secret" => {
            if !session["drafts"]["@f.whsec"].is_string() { return Some(Out { patch: json!({}), cmds }) }
            let raw = draft(session, "@f.whsec").trim().to_string();
            send(session, hub, "setting.set", json!({"key": "push.webhook.secret", "value": raw}), &mut cmds, &mut rid);
            json!({"drafts": {"@f.whsec": raw}})
        }
        // Settings › Browser › Start page (settings/browser_start.rs): Save reads the typed address, Reset and Blank need none
        a if a == crate::settings::browser_start::ACTION => {
            use crate::settings::browser_start as b;
            // Save with nothing typed sends nothing (the field shows the stored address)
            if value == "save" && !session["drafts"]["@f.bstart"].is_string() { return Some(Out { patch: json!({}), cmds }) }
            match b::act(value, draft(session, "@f.bstart")) {
                Ok(v) => { send(session, hub, "setting.set", json!({"key": b::KEY, "value": v}), &mut cmds, &mut rid); json!({"drafts": {"@bstart.err": "", "@f.bstart": Value::Null}}) }
                Err(e) => json!({"drafts": {"@bstart.err": e}}),
            }
        }
        // Settings › Threads and git › Default per-task budget (agents/budget.rs): optional spend cap, off by default
        a if a == crate::agents::budget::ACTION => {
            use crate::agents::budget;
            if value == "save" && !session["drafts"]["@f.tbudget"].is_string() { return Some(Out { patch: json!({}), cmds }) }
            match budget::settings_act(value, draft(session, "@f.tbudget")) {
                Ok(v) => { send(session, hub, "setting.set", json!({"key": budget::DEFAULT_KEY, "value": v}), &mut cmds, &mut rid); json!({"drafts": {"@tbudget.err": "", "@f.tbudget": Value::Null}}) }
                Err(e) => json!({"drafts": {"@tbudget.err": e}}),
            }
        }
        // Settings › Threads and git › Unattended usage-window stop (agents/quota.rs): optional 5h / weekly % stop, off by default
        a if a == crate::agents::quota::FIVE_HOUR_ACTION || a == crate::agents::quota::WEEKLY_ACTION => {
            use crate::agents::quota;
            let (key, fld, err_k) = if a == quota::FIVE_HOUR_ACTION {
                (quota::FIVE_HOUR_KEY, "@f.q5h", "@q5h.err")
            } else {
                (quota::WEEKLY_KEY, "@f.qwk", "@qwk.err")
            };
            if value == "save" && !session["drafts"][fld].is_string() { return Some(Out { patch: json!({}), cmds }) }
            match quota::settings_act(value, draft(session, fld)) {
                Ok(v) => { send(session, hub, "setting.set", json!({"key": key, "value": v}), &mut cmds, &mut rid); json!({"drafts": {err_k: "", fld: Value::Null}}) }
                Err(e) => json!({"drafts": {err_k: e}}),
            }
        }
        // Settings › Usage & Threads › One-click plan guardrail presets (agents/quota.rs)
        a if a == crate::agents::quota::PRESET_ACTION => {
            let Some(entries) = crate::agents::quota::preset_entries(value) else { return None };
            for (k, v) in entries {
                send(session, hub, "setting.set", json!({"key": k, "value": v}), &mut cmds, &mut rid);
            }
            json!({"drafts": {
                "@tbudget.err": "", "@f.tbudget": Value::Null,
                "@q5h.err": "", "@f.q5h": Value::Null,
                "@qwk.err": "", "@f.qwk": Value::Null,
            }})
        }
        "tz-set" => {
            let z = if !value.trim().is_empty() { value.trim().to_string() } else { draft(session, "@f.tzname").trim().to_string() };
            if !zone_ok(&z) { json!({"drafts": {"@tz.err": "bad"}}) }
            else { send(session, hub, "zone.set", json!({"zone": z}), &mut cmds, &mut rid); json!({"drafts": {"@tz.err": "", "@f.tzname": ""}}) }
        }
        "tz-auto" => { send(session, hub, "zone.set", json!({"zone": "auto"}), &mut cmds, &mut rid); json!({"drafts": {"@tz.err": "", "@f.tzname": ""}}) }
        _ => return None,
    };
    let mut patch = patch;
    if rid != session["rid"].as_u64().unwrap_or(1) { patch["rid"] = json!(rid); }
    Some(Out { patch, cmds })
}

#[cfg(test)]
mod tests {
    #[test] fn devices_lists_each_live_share_with_its_revoke() {
        let info = json!({"now": 1_000_000_000_000u64, "shares": [{"id": "sh1", "name": "gerbers.zip", "path": "/p/mfg/gerbers.zip", "expires": 1_000_003_600u64, "url": ""}, {"id": "sh2", "name": "case.step", "path": "/p/mech/case.step", "expires": 1_000_003_600u64, "url": "https://m.t.ts.net:8443/s/x/case.step"}]});
        let r = devices(&State::default(), &json!({}), &info);
        let by = |l: &str| r.iter().find(|x| x["label"] == l).cloned().unwrap_or_else(|| panic!("{l}: {r:?}"));
        let a = by("Shared file · gerbers.zip"); assert_eq!((a["buttons"][0]["action"].as_str(), a["buttons"][0]["value"].as_str()), (Some("device-share-revoke"), Some("sh1")));
        assert!(a["note"].as_str().unwrap().starts_with("/p/mfg/gerbers.zip · until "));
        assert!(by("Shared file · case.step")["note"].as_str().unwrap().contains("also on the tailnet: https://m.t.ts.net:8443/s/x/case.step"));
    }

    use super::*;
    #[test] fn the_palette_gets_every_page_with_its_other_names() {
        let v = palette_pages(); let a = v.as_array().unwrap(); assert_eq!(a.len(), PAGES.len());
        let mach = a.iter().find(|p| p["id"] == "machines").unwrap(); assert_eq!(mach["title"], "Machines"); assert!(mach["aka"].as_array().unwrap().iter().any(|w| w == "Phone"));
        assert!(a.iter().find(|p| p["id"] == "accounts").unwrap()["aka"].as_array().unwrap().iter().any(|w| w == "Usage"));
    }
    fn st(kv: &[(&str, &str)]) -> State { let mut s = State::new(); for (k, v) in kv { s.settings.insert(k.to_string(), v.to_string()); } s }
    #[test]
    fn editor_updates_show_downloads_and_held_versions() {
        let info = json!({"tscircuit.install":"tscircuit 1.2.3 · Testing the compiler",
            "solidcraft.web.install":json!({"state":"running","version":"0.10.0","note":"Downloading","done":30,"total":100}).to_string()});
        assert_eq!(tsci_status("No CLI found", &info), "tscircuit 1.2.3 · Testing the compiler");
        let rows = solidcraft_rows(&State::default(), &json!({}), &info);
        let web = rows.last().unwrap();
        assert_eq!(web["label"],"SolidCraft Web 0.10.0");
        assert_eq!(web["progress"], 0.3);
        let held = json!({"kicad.status":"ok","kicad.version":"10.99.0-bp.9","kicad.cli":"managed",
            "kicad.install":json!({"state":"running","note":"Verified. Waiting for KiCad sessions to close"}).to_string()});
        let row = install_row(&json!({}), &held, Some(&crate::files::kicad::install::LINUX)).unwrap();
        assert!(row["note"].as_str().unwrap().contains("Waiting"));
    }

    #[test]
    fn cad_says_what_solidcraft_this_computer_has_and_asks_before_installing() {
        let offer = json!({"available": true, "window": true, "version": "0.67.0", "size": 214053526u64, "from": "github.com/tangency-labs/solidcraft", "folder": "/home/user/.backplane/solidcraft"});
        let info = |rt: Value, inst: Value| json!({"solidcraft.runtime": rt.to_string(), "solidcraft.install": if inst.is_null() { String::new() } else { inst.to_string() }});
        let none = json!({"installed": false, "gui": "", "cli": "", "version": "", "source": "", "offer": offer});
        // none: the row says so with its folder field, and the install row under it asks first
        let r = solidcraft_rows(&st(&[]), &json!({"drafts": {}}), &info(none.clone(), Value::Null));
        assert_eq!(r.len(), 2); assert_eq!(r[0]["label"], "SolidCraft"); assert!(r[0]["note"].as_str().unwrap().starts_with("Not found."));
        assert_eq!((r[0]["fields"][0]["name"].as_str(), r[0]["buttons"][0]["action"].as_str()), (Some("scpath"), Some("solidcraft-path")));
        assert_eq!((r[1]["label"].as_str(), r[1]["buttons"][0]["action"].as_str()), (Some("Install SolidCraft"), Some("solidcraft-install-ask")));
        let r = solidcraft_rows(&st(&[]), &json!({"drafts": {"@scinstall": "ask"}}), &info(none.clone(), Value::Null));
        assert_eq!(r[1]["label"], "Install SolidCraft?"); assert!(r[1]["note"].as_str().unwrap().starts_with("Downloads SolidCraft 0.67.0 (about 204 MB) from github.com/tangency-labs/solidcraft, checks its checksum and unpacks it into /home/user/.backplane/solidcraft."));
        assert_eq!((r[1]["buttons"][0]["action"].as_str(), r[1]["buttons"][1]["action"].as_str()), (Some("solidcraft-install"), Some("solidcraft-install-cancel")));
        // running: a bar; failed: why and again
        let r = solidcraft_rows(&st(&[]), &json!({"drafts": {}}), &info(none.clone(), json!({"state": "running", "note": "Downloading", "version": "0.67.0", "done": 53513382u64, "total": 214053526u64})));
        assert_eq!((r[1]["label"].as_str(), r[1]["note"].as_str(), r[1]["progress"].as_f64().map(|p| (p * 100.).round())), (Some("Installing SolidCraft 0.67.0"), Some("Downloading: 51 of 204 MB."), Some(25.))); assert!(r[1]["buttons"].as_array().unwrap().is_empty());
        let r = solidcraft_rows(&st(&[]), &json!({"drafts": {}}), &info(none.clone(), json!({"state": "failed", "note": "SolidCraft archive checksum mismatch", "version": "0.67.0"})));
        assert_eq!((r[1]["note"].as_str(), r[1]["buttons"][0]["label"].as_str()), (Some("SolidCraft archive checksum mismatch."), Some("Try again")));
        // found: one row, where it is and whose it is; nothing to install when current, Update row when older managed install
        let have = |source: &str, version: &str| json!({"installed": true, "gui": "/opt/sc/bin/solidcraft", "cli": "/opt/sc/bin/solidcraft-cli", "version": version, "source": source, "offer": offer});
        let r = solidcraft_rows(&st(&[]), &json!({"drafts": {}}), &info(have("managed", "0.67.0"), json!({"state": "done"})));
        assert_eq!(r.len(), 1); assert_eq!(r[0]["note"], "version 0.67.0 · /opt/sc/bin/solidcraft · installed by Backplane");
        let r_old = solidcraft_rows(&st(&[]), &json!({"drafts": {}}), &info(have("managed", "0.50.0"), Value::Null));
        assert_eq!(r_old.len(), 2); assert_eq!(r_old[1]["label"], "Update SolidCraft");
        assert_eq!(solidcraft_rows(&st(&[]), &json!({"drafts": {}}), &info(have("system", ""), Value::Null))[0]["note"], "found · /opt/sc/bin/solidcraft");
        assert_eq!(solidcraft_rows(&st(&[("solidcraft.path", "/opt/sc")]), &json!({"drafts": {}}), &info(have("set", ""), Value::Null))[0]["note"], "found · /opt/sc/bin/solidcraft · the folder set here");
        // a folder set that holds none: said, and the one in use named; the field shows the saved folder, then what is being typed
        let r = solidcraft_rows(&st(&[("solidcraft.path", "/nowhere")]), &json!({"drafts": {}}), &info(have("system", ""), Value::Null));
        assert_eq!(r[0]["note"], "found · /opt/sc/bin/solidcraft. Nothing runs in /nowhere, so this one is used."); assert_eq!(r[0]["fields"][0]["value"], "/nowhere");
        assert_eq!(solidcraft_rows(&st(&[("solidcraft.path", "/nowhere")]), &json!({"drafts": {}}), &info(none.clone(), Value::Null))[0]["note"], "SolidCraft was not found in that folder.");
        assert_eq!(solidcraft_rows(&st(&[]), &json!({"drafts": {"@f.scpath": "/typ"}}), &info(none.clone(), Value::Null))[0]["fields"][0]["value"], "/typ");
        // the command line alone: said; the window program is still offered where the download has one
        let cli = json!({"installed": true, "gui": "", "cli": "/usr/bin/solidcraft-cli", "version": "", "source": "system", "offer": offer});
        let r = solidcraft_rows(&st(&[]), &json!({"drafts": {}}), &info(cli, Value::Null));
        assert!(r[0]["note"].as_str().unwrap().starts_with("command line only · /usr/bin/solidcraft-cli.")); assert_eq!(r[1]["label"], "Install SolidCraft");
        // no download for this computer
        let r = solidcraft_rows(&st(&[]), &json!({"drafts": {}}), &info(json!({"installed": false, "gui": "", "cli": "", "offer": {"available": false}}), Value::Null));
        assert!(r[1]["note"].as_str().unwrap().starts_with("No SolidCraft download is published for this computer.")); assert!(r[1]["buttons"].as_array().unwrap().is_empty());
        // not looked for yet
        assert_eq!(solidcraft_rows(&st(&[]), &json!({"drafts": {}}), &json!({}))[0]["note"], "checking");
    }
    fn labels(v: &Value) -> Vec<String> { v["rows"].as_array().unwrap().iter().map(|r| r["label"].as_str().unwrap().to_string()).collect() }

    /// Matrix S09: a Voice chip chosen in Settings is lit when the page is drawn again. The page is drawn from the lean copy of the state,
    /// which once dropped every `voice.` setting, so the engine, the model, a dictionary entry and a learned fix all looked unchosen.
    #[test] fn the_ring_page_draws_the_hubs_rows_and_sends_its_presses() {
        let s = State::new();
        let info = json!({"ring.setup": json!({"bot": "b1", "hook": "h1", "url": "https://desk.ts.net:8451/hook/h1", "token": "t0k", "test": 1_790_000_000u64}).to_string(),
            "ring.notes": json!({"q": "", "total": 1, "found": 1, "notes": [{"id": "n1", "said": 1_790_000_000u64, "gesture": "Hold & talk", "words": "Call Jeff", "model": "parakeet-v2", "conf": 91, "state": "sent", "thread": "t9", "play": "https://x/ring/audio/n1?k=c", "heard": 1}]}).to_string()});
        let r = ring(&s, &json!({"drafts": {"@f.ringq": "jeff"}}), &info);
        assert_eq!(r[1]["note"], "Arrived Mon 21 Sep 14:13."); assert_eq!(r[2]["fields"][0]["value"], "jeff"); assert_eq!(r[3]["label"], "Mon 21 Sep 14:13 · Hold & talk");
        assert!(!r[0]["buttons"].as_array().unwrap().iter().any(|b| b["action"] == "share-text"), "the window has no share sheet");
        let sent = |a: &str, v: &str, session: Value| { let o = act("h", &session, a, v).unwrap(); o.cmds.iter().map(|c| serde_json::from_str::<Value>(c["text"].as_str().unwrap()).unwrap()).map(|m| (m["m"].as_str().unwrap().to_string(), m["p"].clone())).collect::<Vec<_>>() };
        assert_eq!(sent("ring-op", "hear:n1:openai", json!({})), [("ring.hear".to_string(), json!({"note": "n1", "engine": "openai"}))]);
        assert_eq!(sent("ring-search", "", json!({"drafts": {"@f.ringq": " jeff "}})), [("ring.search".to_string(), json!({"q": "jeff"}))]);
        assert_eq!(sent("settings-page", "ring", json!({})).iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["bots.voice", "ring.search"], "Ring is a section of Voice: the page reads both afresh");
        assert!(act("h", &json!({}), "ring-op", "rm:n1").is_none());
    }
    #[test] fn lean_devices_page_tracks_browser_approval_switch() {
        let mut state = State::new();
        state.lean = true;
        let info = json!({"devices":{"browserPending":[{"id":"pending","name":"Browser","code":"123456"}]}});
        for enabled in ["1", "0"] {
            state.apply(&json!({"$":"SettingSet","key":"web.enabled","value":enabled,"at":1}));
            let rows = devices(&state, &json!({}), &info);
            let approve = rows.iter().flat_map(|row| row["buttons"].as_array().into_iter().flatten())
                .any(|button| button["action"] == "device-web-approve");
            assert_eq!(approve, enabled == "1");
        }
    }
    #[test] fn voice_choices_are_lit_from_the_lean_state() {
        let mut s = State::new(); s.lean = true;
        for (k, v) in [("voice.engine", "local"), ("voice.model", "parakeet-v3"), ("voice.device", "mic2"), ("voice.e.kicad", "KiCad = key cad"), ("voice.l.jason", "JSON\t2\t0")] {
            assert!(s.apply(&json!({"$": "SettingSet", "key": k, "value": v, "at": 1})), "{k}");
        }
        let info = json!({"voice.devices": json!({"default": "mic1", "devices": [{"name": "mic1", "label": "Desk"}, {"name": "mic2", "label": "Headset"}]}).to_string()});
        let rows = voice(&s, &json!({"drafts": {}}), &info);
        let lit = |label: &str| -> Vec<String> { rows.iter().filter(|r| r["label"] == label).flat_map(|r| r["buttons"].as_array().unwrap().iter().filter(|b| b["on"] == true).map(|b| b["value"].as_str().unwrap().to_string())).collect() };
        assert_eq!(lit("Speech to text"), ["voice.engine=local"]);
        assert_eq!(lit("Local model"), ["voice.model=parakeet-v3"]);
        assert_eq!(lit("Microphone"), ["voice.device=mic2"]);
        let r = rows.iter().find(|r| r["label"] == "Dictionary").unwrap(); assert!(r["buttons"].to_string().contains("KiCad = key cad"), "{r}");
        assert_eq!(lit("Learned fixes").len(), 1, "a fix made twice and never undone applies by itself, so its chip is lit");
        // and choosing another drops the old one, as the walk does: cloud after local
        s.apply(&json!({"$": "SettingSet", "key": "voice.engine", "value": "cloud", "at": 2}));
        let rows = voice(&s, &json!({"drafts": {}}), &info);
        assert_eq!(rows[0]["buttons"].as_array().unwrap().iter().filter(|b| b["on"] == true).map(|b| b["value"].clone()).collect::<Vec<_>>(), [json!("voice.engine=cloud")]);
    }

    #[test] fn labs_switch_reflects_the_hub_setting_and_defaults_off() {
        let labs = |v: &State| rows_of(v, &json!({}), &json!({}), "labs").remove(0);
        let row = labs(&st(&[]));
        assert_eq!(row["beta"], true);
        if crate::agents::mcp::pilot::SUPPORTED {
            assert_eq!(row["buttons"][0]["on"], true);
            assert_eq!(row["buttons"][1]["value"], "labs.kicad_code=on");
            assert_eq!(labs(&st(&[("labs.kicad_code", "on")]))["buttons"][1]["on"], true);
        } else {
            assert_eq!(row["buttons"], json!([]));
        }
    }
    #[test] fn the_menu_lists_the_ported_pages_each_a_settings_page_button() {
        let v = view(&st(&[]), &json!({"open": {"settings": true}, "drafts": {}}), &json!({}));
        assert_eq!(labels(&v), ["General", "Accounts", "Enterprise", "Notifications", "Agents", "Voice", "Machines", "Editors", "Labs", "About"]);
        let groups: Vec<&str> = v["rows"].as_array().unwrap().iter().map(|r| r["group"].as_str().unwrap()).collect();
        let mut names = groups.clone(); names.dedup();
        assert_eq!(names, ["App", "Workspace", "System"], "every page is in a group, and a group's pages are together");
        assert_eq!(GROUPS.iter().map(|(_, p)| p.len()).sum::<usize>(), PAGES.len()); assert!(PAGES.iter().all(|(id, _)| !group_of(id).is_empty()));
        assert_eq!(v["rows"][3]["buttons"][0]["action"], "settings-page"); assert_eq!(v["rows"][3]["buttons"][0]["value"], "notifications");
    }
    #[test] fn settings_menu_has_no_duplicate_pages_and_no_group_repeats_a_submenu_label() {
        let mut ids = std::collections::HashSet::new();
        let mut titles = std::collections::HashSet::new();
        for (id, title) in PAGES {
            assert!(ids.insert(*id), "duplicate page id: {id}");
            assert!(titles.insert(title.to_lowercase()), "duplicate page title: {title}");
        }
        for (group, members) in GROUPS {
            for id in *members {
                let title = PAGES.iter().find(|(p, _)| p == id).map(|(_, t)| *t).expect("group member in PAGES");
                assert_ne!(group.to_lowercase(), title.to_lowercase(), "group header {group:?} must not repeat submenu item {title:?}");
            }
        }
        // Each page's rows must not emit consecutive duplicate headings.
        let s = st(&[]);
        for (id, _) in PAGES {
            let rows = rows_of(&s, &json!({}), &json!({}), id);
            let mut prev_head: Option<&str> = None;
            for r in &rows {
                let is_head = r["note"].as_str().unwrap_or("").is_empty()
                    && r["buttons"].as_array().map_or(true, Vec::is_empty)
                    && r["fields"].as_array().map_or(true, Vec::is_empty)
                    && r["qr"].as_array().map_or(true, Vec::is_empty)
                    && r["slider"].is_null();
                if is_head {
                    let lbl = r["label"].as_str().unwrap_or("");
                    if !lbl.is_empty() {
                        assert_ne!(prev_head, Some(lbl), "duplicate consecutive heading {lbl:?} on page {id}");
                        prev_head = Some(lbl);
                    }
                } else {
                    prev_head = None;
                }
            }
        }
    }
    #[test] fn the_search_words_name_rows_that_exist_and_the_rows_on_the_page_as_it_stands() {
        // every ALSO key is a row of some page of a fresh hub (a renamed row fails here, not silently in the search)
        let all: Vec<String> = PAGES.iter().flat_map(|(id, _)| rows_of(&st(&[]), &json!({}), &json!({}), id)).filter_map(|r| r["label"].as_str().map(str::to_string)).collect();
        for (l, _) in ALSO { assert!(all.iter().any(|x| x == l), "ALSO names {l}, which no page has"); }
        let menu = view(&st(&[]), &json!({}), &json!({}));
        let of = |m: &Value, id: &str| m["rows"].as_array().unwrap().iter().find(|r| r["buttons"][0]["value"] == id).unwrap().clone();
        let n = of(&menu, "notifications"); let (words, also) = (n["words"].as_str().unwrap(), n["also"].as_str().unwrap());
        assert_eq!(words.lines().count(), also.split('\n').count(), "line for line"); assert_eq!(words.lines().count(), n["notes"].as_str().unwrap().split('\n').count());
        let at = words.lines().position(|l| l == "Quiet hours").expect("Quiet hours on Notifications");
        assert!(also.split('\n').nth(at).unwrap().contains("night"), "{also}");
        // Install FreeCAD is the button of FreeCAD's own row while it is not found
        let cad = |info: Value| of(&view(&st(&[]), &json!({}), &info), "editors")["words"].as_str().unwrap().to_string();
        assert!(cad(json!({})).lines().any(|l| l == "FreeCAD") && super::also("FreeCAD").contains("install"), "its install button is on its own row, found by that word");
    }
    #[test] fn cads_path_boxes_have_short_hints_and_their_notes_say_what_empty_means() {
        let r = rows_of(&st(&[]), &json!({}), &json!({}), "editors");
        for (name, hint, empty) in [("kpath", "Path to kicad-cli", "Empty uses the one on PATH."), ("fpath", "Path to freecadcmd", "Empty looks for it."), ("scpath", "SolidCraft's folder", "Empty looks for it.")] {
            let row = r.iter().find(|x| x["fields"][0]["name"] == name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(row["fields"][0]["hint"], hint); let note = row["note"].as_str().unwrap(); assert_eq!(note, empty, "{name}"); assert!(row["adv"] == true, "{name} is under Custom paths");
        }
    }
    #[test] fn a_folded_pages_old_id_opens_the_page_that_holds_it() {
        for (old, now, head) in [("web", "machines", "Web UI"), ("ring", "voice", "Ring & recordings"), ("import", "about", "Import from 0.14")] {
            assert_eq!(act("h", &json!({}), "settings-page", old).unwrap().patch["drafts"]["@settings.page"], now, "{old}");
            assert_eq!(page(&json!({"drafts": {"@settings.page": old}})), now, "a session saved on the old page");
            assert_eq!(crate::present::screen::settings_link(&format!("backplane://settings/{old}")), Some(now));
            let v = view(&st(&[]), &json!({"drafts": {"@settings.page": old}}), &json!({}));
            assert_eq!(v, view(&st(&[]), &json!({"drafts": {"@settings.page": now}}), &json!({})));
            assert!(v["rows"].as_array().unwrap().iter().any(|r| r["label"] == head && r["note"] == "" && r["buttons"] == json!([])), "{old}: its rows are under their own heading: {v}");
        }
        // regrouped by topic: each old page's rows are on the page its id opens now
        for (old, now, held) in [("timezone", "notifications", "Time zone"), ("writing", "agents", "Writing: provider"), ("git", "general", "Push commits to the remote automatically"),
            ("network", "about", "Update channel"), ("developer", "about", "Replay first run"), ("cad", "editors", "KiCad"), ("usage", "accounts", "Tokens and cost")] {
            assert_eq!(act("h", &json!({}), "settings-page", old).unwrap().patch["drafts"]["@settings.page"], now, "{old}");
            assert_eq!(page(&json!({"drafts": {"@settings.page": old}})), now, "a session saved on the old page");
            assert_eq!(crate::present::screen::settings_link(&format!("backplane://settings/{old}")), Some(now));
            let v = view(&st(&[]), &json!({"drafts": {"@settings.page": old}}), &json!({}));
            assert_eq!(v, view(&st(&[]), &json!({"drafts": {"@settings.page": now}}), &json!({})));
            assert!(v["rows"].as_array().unwrap().iter().any(|r| r["label"] == held), "{old}: {held} is on {now}: {v}");
        }
    }
    #[test] fn devices_holds_the_whole_of_browser_access_in_one_section() {
        let info = json!({"web.status": json!({"available": false, "canEnable": true, "command": "/usr/bin/tailscale serve"}).to_string(),
            "devices": {"browserPending": [{"id": "pending", "name": "Firefox", "login": "a@example.com", "code": "123456"}], "devices": [{"id": "d1", "name": "Phone"}]}, "shares": [{"id": "s1", "name": "a.pdf", "path": "/home/user/a.pdf", "expires": 1}]});
        let l: Vec<String> = pg_rows("devices", &[("web.enabled", "1")], json!({}), info).iter().map(|r| r["label"].as_str().unwrap().to_string()).collect();
        assert_eq!(&l[..10], ["Machines", "Add a device", "Web UI", "Browser access", "Set up private HTTPS forwarding", "Firefox", "Paired devices", "Phone", "Shared files", "Shared file · a.pdf"]);
        assert_eq!(l.iter().filter(|x| *x == "Browser access").count(), 1, "one switch, not one on each of two pages");
        let only_shared: Vec<String> = pg_rows("devices", &[], json!({}), json!({"shares": [{"id": "s1", "name": "a.pdf", "path": "/home/user/a.pdf", "expires": 1}]})).iter().map(|r| r["label"].as_str().unwrap().to_string()).collect();
        assert_eq!(&only_shared[..6], ["Machines", "Add a device", "Web UI", "Browser access", "Shared files", "Shared file · a.pdf"], "no empty Paired devices heading");
        let menu = view(&st(&[]), &json!({}), &json!({})); let words = menu["rows"].as_array().unwrap().iter().find(|r| r["buttons"][0]["value"] == "machines").unwrap()["words"].as_str().unwrap().to_string();
        let aka = aka("machines");
        for w in ["Web address", "Paired devices", "Shared files"] { assert!(!words.lines().any(|l| l == w) && aka.lines().any(|l| l == w), "the search finds Machines by {w} before it shows it, as a page"); }
    }
    #[test] fn projects_and_git_offers_auto_push_off_by_default() {
        let lit = |s: &State| { let v = view(s, &json!({"open": {"settings": true}, "drafts": {"@settings.page": "git"}}), &json!({})); v["rows"].as_array().unwrap().iter().flat_map(|r| r["buttons"].as_array().cloned().unwrap_or_default()).filter(|b| b["on"] == true && b["value"].as_str().unwrap_or("").starts_with("git.")).map(|b| b["value"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>() };
        assert_eq!(lit(&st(&[])), ["git.auto_push=off", "git.off_branch=off"], "#1188: Backplane commits to the branch unless asked not to");
        assert_eq!(lit(&st(&[("git.auto_push", "on")])), ["git.auto_push=on", "git.off_branch=off"]);
        assert_eq!(lit(&st(&[("git.auto_push", "off"), ("git.off_branch", "on")])), ["git.auto_push=off", "git.off_branch=on"]);
    }
    /// #1232: the page is drawn from the lean copy of the state, which dropped `git.*`, so pressing On never lit On. Press both on and off, read the picture back.
    #[test] fn projects_and_git_presses_light_their_chips_from_the_lean_state() {
        let mut s = State::new(); s.lean = true;
        let lit = |s: &State| { let v = view(s, &json!({"open": {"settings": true}, "drafts": {"@settings.page": "git"}}), &json!({})); v["rows"].as_array().unwrap().iter().flat_map(|r| r["buttons"].as_array().cloned().unwrap_or_default()).filter(|b| b["on"] == true && b["value"].as_str().unwrap_or("").starts_with("git.")).map(|b| b["value"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>() };
        for (n, (k, v)) in [("git.off_branch", "on"), ("git.auto_push", "on"), ("git.off_branch", "off"), ("git.auto_push", "off")].into_iter().enumerate() {
            s.apply(&json!({"$": "SettingSet", "key": k, "value": v, "at": n + 1}));
            let want: Vec<String> = ["git.auto_push", "git.off_branch"].iter().map(|key| format!("{key}={}", s.settings.get(*key).map_or("off", |x| x.as_str()))).collect();
            assert_eq!(lit(&s), want, "after {k}={v}");
            if n == 0 { assert_eq!(lit(&s), ["git.auto_push=off", "git.off_branch=on"]); }
        }
    }
    #[test] fn about_says_what_this_windows_browser_tab_is() {
        let about = |client: Value| { let v = view(&st(&[]), &json!({"open": {"settings": true}, "drafts": {"@settings.page": "about"}}), &json!({"client": client})); labels(&v) };
        assert!(about(json!({"kind": "desktop"})).iter().any(|l| l.starts_with("Hub: Backplane ")));
        let notes = |client: Value| { let v = view(&st(&[]), &json!({"open": {"settings": true}, "drafts": {"@settings.page": "about"}}), &json!({"client": client})); v["rows"].as_array().unwrap().iter().map(|r| r["note"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>() };
        assert!(about(json!({"kind": "desktop", "browser": "frames"})).contains(&"Browser".to_string()));
        assert!(notes(json!({"kind": "desktop", "browser": "frames"})).iter().any(|n| n.starts_with("Frame mode")));
        assert!(notes(json!({"kind": "desktop", "browser": "cef"})).iter().any(|n| n.contains("Embedded Chromium")));
        assert!(!about(json!({"kind": "phone"})).contains(&"Browser".to_string()), "a phone says nothing of a browser");
    }
    #[test] fn about_says_where_the_open_source_notices_are() {
        let rows = |client: Value| { let v = view(&st(&[]), &json!({"open": {"settings": true}, "drafts": {"@settings.page": "about"}}), &json!({"client": client})); v["rows"].as_array().unwrap().clone() };
        let r = rows(json!({"kind": "desktop", "browser": "frames", "licenses": "/opt/bp/builds/v0.15.0/licenses"}));
        let n = r.iter().find(|r| r["label"] == "Open-source notices").expect("a notices row");
        assert!(n["note"].as_str().unwrap().is_empty(), "the button opens the folder");
        assert_eq!(n["buttons"][0]["action"], "open-licenses"); assert_eq!(n["buttons"][0]["value"], "", "the client opens its own folder, never a path the hub sends");
        // a client without one (a phone, a dev build): only the hub's own folder, named and never opened, and none at all in a test binary
        assert!(rows(json!({"kind": "phone"})).iter().filter(|r| r["label"] == "Open-source notices").all(|r| r["buttons"].as_array().unwrap().is_empty()));
    }
    #[test] fn developer_replays_setup_and_the_star_suggestion() {
        let sess = json!({"open": {"settings": true}, "drafts": {"@settings.page": "developer"}, "rid": 5});
        let v = view(&st(&[("star.nudge.v1", r#"{"status":"dismissed","ids":["a","b","c","d","e"],"token":"e"}"#)]), &sess, &json!({}));
        // Developer is About's last section now, under Advanced
        let l = labels(&v); assert_eq!(l[0], "About"); assert_eq!(&l[l.len() - 3..], ["Developer", "Replay first run", "Star suggestion"]);
        let r = v["rows"].as_array().unwrap(); let (replay, star) = (&r[r.len() - 2], &r[r.len() - 1]);
        assert!(r[r.len() - 3..].iter().all(|x| x["adv"] == true), "{v}");
        assert_eq!(replay["buttons"][0]["action"], "ob-replay"); assert_eq!(star["note"], "Dismissed"); assert_eq!(star["buttons"][0]["action"], "dev-star");
        let o = act("h", &sess, "dev-star", "").unwrap();
        assert_eq!(o.cmds.len(), 1); assert!(o.cmds[0]["text"].as_str().unwrap().contains(r#""m":"star.replay""#)); assert_eq!(o.patch["open"]["settings"], false, "closed, so the strip shows");
    }
    #[test] fn devices_lists_what_the_registry_says_and_offers_revoke_on_the_live_ones() {
        let info = json!({"devices": {"devices": [{"id": "d1", "name": "Phone", "revoked": false}, {"id": "d2", "name": "Old", "revoked": true}],
            "invitations": [{"id": "i1", "kind": "device", "state": "open"}, {"id": "i2", "kind": "machine", "state": "open"}, {"id": "i3", "kind": "device", "state": "used", "deviceName": "Phone", "deviceRevoked": true}]}});
        let r = pg_rows("devices", &[], json!({}), info);
        assert_eq!(r[1]["label"], "Add a device"); assert_eq!(r[1]["buttons"][0]["action"], "device-invite");
        let by = |l: &str| r.iter().find(|x| x["label"] == l).unwrap_or_else(|| panic!("{l}")).clone();
        assert_eq!((by("Phone")["buttons"][0]["action"].as_str(), by("Phone")["buttons"][0]["value"].as_str()), (Some("device-revoke"), Some("d1")));
        assert!(r.iter().all(|x| x["label"] != "Old"), "a revoked device is history, not listed");
        assert_eq!(by("Pairing link · open")["buttons"][0]["action"], "device-uninvite");
        assert!(r.iter().all(|x| x["label"] != "Pairing link · used · Phone"), "a used link whose device was revoked is history, not listed");
        assert_eq!(by("Browser access")["buttons"][0]["value"], "1", "browser access starts off");
        assert_eq!(&r.iter().map(|x| x["label"].as_str().unwrap()).collect::<Vec<_>>()[..7], ["Machines", "Add a device", "Web UI", "Browser access", "Paired devices", "Phone", "Pairing link · open"], "a machine invite is Bots' and is not listed");
    }
    #[test] fn a_device_link_that_names_only_this_computer_says_so() {
        let inv = |local: bool| json!({"link": "http://127.0.0.1:3797/pair#invite=x", "code": "ABCD2345", "expiresAt": FAR, "routes": [if local { "http://127.0.0.1:3797" } else { "http://100.64.1.2:3797" }], "localOnly": local}).to_string();
        let r = pg_rows("devices", &[], json!({}), json!({}));
        assert!(r.iter().all(|x| x["label"] != "Only this computer"), "no invitation, no note");
        let v = view(&st(&[]), &json!({"open": {"settings": true}, "drafts": {"@settings.page": "devices", "@invite": inv(true)}}), &json!({}));
        let w = v["rows"].as_array().unwrap().iter().find(|x| x["label"] == "Only this computer").cloned().expect("the loopback note");
        assert_eq!((w["note"].as_str(), w["tone"].as_str()), (Some(LOCAL_DEVICE), Some("warn")));
        let v = view(&st(&[]), &json!({"open": {"settings": true}, "drafts": {"@settings.page": "devices", "@invite": inv(false)}}), &json!({}));
        assert!(v["rows"].as_array().unwrap().iter().all(|x| x["label"] != "Only this computer"), "a reachable link has no note");
    }
    const FAR: u64 = 4_000_000_000_000;
    /// An invitation as `routes::AuthRoutes::invite` makes it: one code, an address of each kind, each its own link.
    fn invite3(lan_listening: bool) -> String {
        json!({"id": "i9", "code": "GZCYJVVP", "expiresAt": FAR, "link": "http://100.101.102.103:3871/pair#invite=t&routes=a", "routes": ["http://100.101.102.103:3871"], "localOnly": false, "addresses": [
            {"kind": "tailnet", "url": "http://100.101.102.103:3871", "link": "http://100.101.102.103:3871/pair#invite=t&routes=a", "listening": true},
            {"kind": "lan", "url": "http://192.168.77.2:3871", "link": "http://192.168.77.2:3871/pair#invite=t&routes=b", "listening": lan_listening},
            {"kind": "local", "url": "http://127.0.0.1:3871", "link": "http://127.0.0.1:3871/pair#invite=t&routes=c", "listening": true}]}).to_string()
    }
    fn dev_rows(drafts: Value, devices: Value) -> Vec<Value> {
        let mut d = json!({"@settings.page": "devices"}); for (k, v) in drafts.as_object().unwrap() { d[k] = v.clone() }
        view(&st(&[]), &json!({"open": {"settings": true}, "drafts": d}), &json!({"devices": devices, "now": 1_000_000_000_000u64}))["rows"].as_array().unwrap().clone()
    }
    fn by<'a>(r: &'a [Value], l: &str) -> &'a Value { r.iter().find(|x| x["label"] == l).unwrap_or_else(|| panic!("no row {l}: {r:?}")) }
    /// Add a device: Tailscale first, its own link and QR code, the code beside the hub address and the expiry; the link and code copy.
    #[test] fn web_operator_grant_is_copy_only() {
        let status = json!({"operatorRequired":true, "command":"/usr/bin/tailscale serve"});
        let rows = pg_rows("web", &[("web.enabled","1")], json!({}), json!({"web.status":status.to_string()}));
        let grant = by(&rows,"Run once in your terminal");
        assert_eq!(grant["buttons"][0]["action"], "copy");
        assert_eq!(grant["buttons"][0]["value"], grant["note"]);
        assert_eq!(by(&rows,"Set up private HTTPS forwarding")["buttons"][0]["value"], "/usr/bin/tailscale serve");

        let win_status = json!({
            "operatorRequired": true,
            "operatorCommand": r#""C:\Program Files\Tailscale\tailscale.exe" serve --bg --https=8443 http://127.0.0.1:49231"#,
            "operatorNote": "Run this command once in an Administrator terminal to set up HTTPS forwarding.",
            "command": r#""C:\Program Files\Tailscale\tailscale.exe" serve --bg --https=8443 http://127.0.0.1:49231"#
        });
        let win_rows = pg_rows("web", &[("web.enabled", "1")], json!({}), json!({"web.status": win_status.to_string()}));
        assert_eq!(by(&win_rows, "Run once in your terminal")["note"], win_status["operatorCommand"]);
        assert_eq!(by(&win_rows, "Operator permission")["note"], win_status["operatorNote"]);
    }
    #[test] fn tailscale_serve_401_banner_offers_one_click_fix_and_separates_third_party() {
        let legacy_only = crate::net::tailnet::serve_root_required_payload(
            r#"{"Web":{"box.ts.net:8444":{"Handlers":{"/":{"Proxy":"unix:/home/user/.backplane/web/browser.sock"}}}}}"#,
            Some(8451),
            None,
        );
        let info = json!({"tailscale.serve401": legacy_only.to_string()});
        let rows = pg_rows("web", &[("web.enabled", "1")], json!({}), info.clone());
        assert_eq!(rows.iter().filter(|r| r["label"] == "Tailscale HTTPS blocked (401)").count(), 1, "401 banner must not be duplicated: {rows:?}");
        let banner = by(&rows, "Tailscale HTTPS blocked (401)");
        assert_eq!(banner["tone"], "warn");
        assert!(banner["note"].as_str().unwrap().contains(":8444 -> unix:/home/user/.backplane/web/browser.sock"));
        let btns: Vec<_> = banner["buttons"].as_array().unwrap().iter().map(|b| (s(b, "label"), s(b, "action"), s(b, "value"))).collect();
        assert_eq!(btns[0], ("Fix Tailscale HTTPS", "device-tailscale-fix", "legacy"));
        assert_eq!(btns[1].1, "copy");
        // Even with 401 banner active and web.status empty, Browser access keeps its switch.
        let rows_off = pg_rows("web", &[], json!({}), info.clone());
        assert_eq!(by(&rows_off, "Browser access")["buttons"][0]["value"], "1");

        // Phone devices page also receives specific web.status failure reason and setup command.
        let ws = json!({"canEnable": true, "reason": "Private HTTPS forwarding could not be verified. Backplane will retry.", "command": "/usr/bin/tailscale 'serve' '--bg' '--https=8443' 'http://127.0.0.1:49231'"});
        let phone_rows = devices(&st(&[("web.enabled", "1")]), &json!({}), &json!({"web.status": ws.to_string()}));
        assert_eq!(by(&phone_rows, "Browser access")["note"], ws["reason"]);
        assert_eq!(by(&phone_rows, "Set up private HTTPS forwarding")["note"], ws["command"]);

        // device_act does not swallow web/tailscale actions when routes() is unavailable.
        assert!(device_act("device-web-access", "1").is_none());
        assert!(device_act("device-web-setup", "cmd").is_none());
        assert!(device_act("device-tailscale-fix", "legacy").is_none());

        let both = crate::net::tailnet::serve_root_required_payload(
            r#"{"Web":{"box.ts.net:8444":{"Handlers":{"/":{"Proxy":"unix:/home/user/.backplane/web/browser.sock"}}},"box.ts.net:8445":{"Handlers":{"/":{"Path":"/srv/static"}}}}}"#,
            Some(8451),
            None,
        );
        let rows2 = pg_rows("network", &[], json!({}), json!({"tailscale.serve401": both.to_string(), "tailscale": "reachable", "tailnet": "on"}));
        let banner2 = by(&rows2, "Tailscale HTTPS blocked (401)");
        let btns2: Vec<_> = banner2["buttons"].as_array().unwrap().iter().map(|b| (s(b, "label"), s(b, "action"), s(b, "value"))).collect();
        assert_eq!(btns2[0], ("Fix Backplane legacy", "device-tailscale-fix", "legacy"));
        assert_eq!(btns2[1], ("Clear all & fix HTTPS", "device-tailscale-fix", "all"));
    }
    #[test] fn web_ui_shows_only_the_active_address() {
        let address = "https://bp.example.ts.net";
        let info = json!({"web.status":json!({"available":true,"address":address}).to_string()});
        assert!(pg_rows("web", &[], json!({}), info.clone()).iter().all(|row| row["label"] != "Web address" && row.get("qr").is_none()));
        let rows = pg_rows("web", &[("web.enabled", "1")], json!({}), info);
        let link = by(&rows, "Web address");
        assert_eq!(link["note"], address);
        assert_eq!(link["qr"], json!(crate::net::qr::text(address).lines().collect::<Vec<_>>()));
        let unavailable = pg_rows("web", &[], json!({}), json!({}));
        let switch = by(&unavailable, "Browser access");
        assert_eq!(switch["buttons"][0]["value"], "1", "the switch is there whatever the hub knows of its web status");
        assert!(!switch["note"].as_str().unwrap_or("").contains("Linux"), "all platforms support browser access");
    }
    #[test] fn devices_an_invitation_shows_the_chosen_address_link_qr_code_and_expiry() {
        let r = dev_rows(json!({"@invite": invite3(false)}), json!({"devices": [], "invitations": [], "lan": [], "host": "127.0.0.1"}));
        let pick = by(&r, "Reach this hub by");
        let chips: Vec<(&str, &str, bool)> = pick["buttons"].as_array().unwrap().iter().map(|b| (b["label"].as_str().unwrap(), b["value"].as_str().unwrap(), b["on"] == true)).collect();
        assert_eq!(chips, [("Tailscale", "http://100.101.102.103:3871", true), ("Local network", "http://192.168.77.2:3871", false), ("This computer", "http://127.0.0.1:3871", false)]);
        assert!(pick["note"].as_str().unwrap().contains("Tailscale"));
        let l = by(&r, "Pairing link");
        assert_eq!(l["note"], "http://100.101.102.103:3871/pair#invite=t&routes=a");
        assert_eq!(l["qr"], json!(crate::net::qr::text("backplane://pair?url=http://100.101.102.103:3871/pair%23invite=t%26routes=a").lines().collect::<Vec<_>>()), "the QR code of the app's link to that address: a camera opens the app");
        let qn = l["qrnote"].as_str().unwrap();
        assert!(qn.starts_with("Code GZCYJVVP · hub 100.101.102.103:3871 · works once, until "), "{qn}");
        let acts: Vec<(&str, &str)> = l["buttons"].as_array().unwrap().iter().map(|b| (b["action"].as_str().unwrap(), b["value"].as_str().unwrap())).collect();
        assert_eq!(acts, [("copy", "http://100.101.102.103:3871/pair#invite=t&routes=a"), ("copy", "GZCYJVVP"), ("device-invite", "")]);
        assert!(r.iter().all(|x| x["label"] != "Only this computer"));
    }
    /// Local network on a loopback hub: no link to hand out, the offer to answer there (plain HTTP said); once it answers, the link, and Stop.
    #[test] fn devices_the_local_network_is_offered_then_shown_then_stopped() {
        let want = json!({"@invite": invite3(false), "@pair.url": "http://192.168.77.2:3871"});
        let r = dev_rows(want.clone(), json!({"devices": [], "invitations": [], "lan": [], "host": "127.0.0.1"}));
        assert!(r.iter().all(|x| x["label"] != "Pairing link"), "no link for an address the hub does not answer on");
        let offer = by(&r, "Local network");
        assert!(offer["note"].as_str().unwrap().contains("plain HTTP"));
        assert_eq!((offer["buttons"][0]["action"].as_str(), offer["buttons"][0]["value"].as_str()), (Some("device-lan-on"), Some("192.168.77.2")));
        assert_eq!(by(&r, "Reach this hub by")["buttons"][1]["on"], true);
        // the person let it: the same invitation's local network link (its listening flag from the hub now, not from when it was made)
        let lan = json!([{"ip": "192.168.77.2", "url": "http://192.168.77.2:3871", "listening": true}]);
        let r = dev_rows(want.clone(), json!({"devices": [], "invitations": [], "lan": lan, "host": "127.0.0.1"}));
        assert_eq!(by(&r, "Pairing link")["note"], "http://192.168.77.2:3871/pair#invite=t&routes=b");
        assert!(by(&r, "Pairing link")["qrnote"].as_str().unwrap().contains("hub 192.168.77.2:3871"));
        assert!(by(&r, "Reach this hub by")["note"].as_str().unwrap().contains("not encrypted"));
        assert_eq!(by(&r, "Local network · http://192.168.77.2:3871")["buttons"][0]["action"], "device-lan-off", "stopped under Devices");
        // a hub on every interface answers there anyway: nothing to stop
        let r = dev_rows(want, json!({"devices": [], "invitations": [], "lan": [], "host": "0.0.0.0"}));
        assert!(r.iter().any(|x| x["label"] == "Pairing link") && r.iter().all(|x| x["label"] != "Local network"));
    }
    #[test] fn devices_this_computer_warns_and_an_expired_link_says_so() {
        let r = dev_rows(json!({"@invite": invite3(true), "@pair.url": "http://127.0.0.1:3871"}), json!({"devices": [], "invitations": [], "lan": [], "host": "127.0.0.1"}));
        assert_eq!(by(&r, "Only this computer")["note"], "This link works only on this computer. Choose Tailscale or Local network to pair another device.");
        let mut old: Value = serde_json::from_str(&invite3(true)).unwrap(); old["expiresAt"] = json!(999_999_000_000u64);
        let r = dev_rows(json!({"@invite": old.to_string()}), json!({}));
        let x = by(&r, "Pairing link"); assert!(x["note"].as_str().unwrap().starts_with("Expired at ") && x.get("qr").is_none(), "{x}");
        assert_eq!(x["buttons"][0]["action"], "device-invite");
        // used meanwhile (a phone scanned it): no QR code to scan again
        let r = dev_rows(json!({"@invite": invite3(true)}), json!({"invitations": [{"id": "i9", "kind": "device", "state": "used", "deviceName": "Pixel"}]}));
        let x = by(&r, "Pairing link"); assert_eq!((x["note"].as_str(), x.get("qr").is_none()), (Some("Used by Pixel. Each link pairs one device."), true));
        // a lan choice that failed says why
        let r = dev_rows(json!({"@lan.err": "The hub could not listen on 192.168.77.2: the port may be taken there."}), json!({}));
        assert_eq!(by(&r, "Local network")["tone"], "bad");
    }
    #[test] fn loopback_addresses_and_invites() {
        for u in ["http://127.0.0.1:3797", "https://localhost", "http://[::1]:1", "http://127.1.2.3:9"] { assert!(loopback(u), "{u}") }
        for u in ["http://100.64.84.41:3787", "https://desktop.tail.ts.net:8451", "http://192.168.1.5:3787", ""] { assert!(!loopback(u), "{u}") }
        let sec = "e4af8fb618176ac9cd1bf9fe7d62e765f20914b4d3d3aeae60ae3bf5ac91571a";
        assert!(loopback_invite(&format!("bp1:http://127.0.0.1:3811:pd0302ba9e290b6e4:{sec}")));
        assert!(!loopback_invite(&format!("bp1:http://desktop.tail.ts.net:3787:pd0302ba9e290b6e4:{sec}")));
        assert!(!loopback_invite("nonsense") && !loopback_invite(""));
    }
    fn pg_rows(page: &str, kv: &[(&str, &str)], drafts: Value, info: Value) -> Vec<Value> {
        let v = view(&st(kv), &json!({"open": {"settings": true}, "drafts": {"@settings.page": page, "x": drafts}}), &info); v["rows"].as_array().unwrap().clone()
    }
    #[test] fn the_back_and_forward_buttons_row_sets_mouse_nav_and_lights_what_is_stored() {
        let row = |kv: &[(&str, &str)]| pg_rows("mouse", kv, json!({}), json!({})).into_iter().find(|r| r["label"] == "Back and forward buttons").expect("the row is on the page");
        let lit = |r: &Value| r["buttons"].as_array().unwrap().iter().filter(|b| b["on"] == true).map(|b| b["value"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        // nothing stored, or text from a newer build: the history, as a browser's buttons
        let r = row(&[]);
        assert_eq!(r["buttons"].as_array().unwrap().iter().map(|b| (b["label"].as_str().unwrap(), b["action"].as_str().unwrap(), b["value"].as_str().unwrap())).collect::<Vec<_>>(),
            [("history", "setting", "mouse.nav=history"), ("prev / next thread", "setting", "mouse.nav=threads"), ("nothing", "setting", "mouse.nav=off")]);
        assert_eq!(lit(&r), ["mouse.nav=history"]); assert_eq!(lit(&row(&[("mouse.nav", "sideways")])), ["mouse.nav=history"]);
        // beside the zoom direction, above the two presets, never among the inputs under "each input"
        let labels: Vec<String> = pg_rows("mouse", &[], json!({}), json!({})).iter().map(|r| r["label"].as_str().unwrap_or("").to_string()).collect();
        let at = |l: &str| labels.iter().position(|x| x == l).unwrap_or_else(|| panic!("{l} in {labels:?}"));
        assert_eq!(at("Back and forward buttons"), at("Zoom direction") + 1); assert!(at("Back and forward buttons") < at("Board and schematic"));
        assert_eq!(lit(&row(&[("mouse.nav", "threads")])), ["mouse.nav=threads"]); assert_eq!(lit(&row(&[("mouse.nav", "off")])), ["mouse.nav=off"]);
        // a press is the generic setting action, as every other row of the page
        let o = act("h", &json!({"rid": 5}), "setting", "mouse.nav=off").unwrap();
        assert_eq!(o.cmds[0]["text"], json!(r#"{"id":5,"m":"setting.set","p":{"key":"mouse.nav","value":"off"}}"#));
    }
    #[test] fn trackpad_natural_scroll_row_defaults_on_and_toggles_mouse_natural() {
        let row = |kv: &[(&str, &str)]| pg_rows("mouse", kv, json!({}), json!({})).into_iter().find(|r| r["label"] == "Trackpad natural scroll").expect("Trackpad natural scroll row");
        let lit = |r: &Value| r["buttons"].as_array().unwrap().iter().filter(|b| b["on"] == true).map(|b| b["value"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(lit(&row(&[])), ["mouse.natural=on"]);
        assert_eq!(lit(&row(&[("mouse.natural", "off")])), ["mouse.natural=off"]);
        let labels: Vec<String> = pg_rows("mouse", &[], json!({}), json!({})).iter().map(|r| r["label"].as_str().unwrap_or("").to_string()).collect();
        let at = |l: &str| labels.iter().position(|x| x == l).unwrap_or_else(|| panic!("{l} in {labels:?}"));
        assert!(at("Trackpad natural scroll") > at("Back and forward buttons") && at("Trackpad natural scroll") < at("Board and schematic"));
    }
    #[test] fn the_mouse_page_round_trips_through_the_setting_and_the_picture() {
        // a press is the generic `setting key=value` carrying the whole text; the stored text comes back as the lit button and in the picture's `mouse`
        let r = pg_rows("mouse", &[], json!({}), json!({}));
        let b = r.iter().flat_map(|x| x["buttons"].as_array().cloned().unwrap_or_default()).find(|b| b["value"] == "mouse.2d=kicad;middle=zoom").expect("a button sets the middle drag to zoom");
        assert_eq!(b["action"], "setting"); assert_eq!(b["on"], false);
        let o = act("h", &json!({"rid": 5}), "setting", b["value"].as_str().unwrap()).unwrap();
        assert_eq!(o.cmds[0]["text"], json!(r#"{"id":5,"m":"setting.set","p":{"key":"mouse.2d","value":"kicad;middle=zoom"}}"#));
        let r = pg_rows("mouse", &[("mouse.2d", "kicad;middle=zoom")], json!({}), json!({}));
        let lit: Vec<String> = r.iter().flat_map(|x| x["buttons"].as_array().cloned().unwrap_or_default()).filter(|b| b["on"] == true && b["value"].as_str().unwrap_or("").starts_with("mouse.2d=")).map(|b| b["label"].as_str().unwrap().to_string()).collect();
        assert!(lit.contains(&"zoom".to_string()), "{lit:?}");
        assert!(!r.iter().flat_map(|x| x["buttons"].as_array().cloned().unwrap_or_default()).any(|b| b["label"] == "KiCad" && b["value"] == "mouse.2d=kicad" && b["on"] == true), "a changed scheme lights no preset");
        // Legacy is one press away, for either kind, and the preset buttons light for the stored preset
        let r = pg_rows("mouse", &[("mouse.3d", "legacy")], json!({}), json!({}));
        assert!(r.iter().flat_map(|x| x["buttons"].as_array().cloned().unwrap_or_default()).any(|b| b["value"] == "mouse.3d=legacy" && b["on"] == true));
        // a scheme with nothing for zoom says so
        let r = pg_rows("mouse", &[("mouse.2d", "kicad;wheel=none;pinch=off")], json!({}), json!({}));
        assert!(r.iter().any(|x| x["label"] == "Nothing is set to zoom"));
    }
    #[test] fn writing_offers_its_providers_and_the_providers_models() {
        let info = json!({"models": r#"{"claude":["haiku","sonnet"],"codex":["gpt-6"]}"#});
        // on Agents now (the old id opens it), the page's last rows, under Advanced
        let r = pg_rows("writing", &[("text.provider", "claude")], json!({}), info);
        let (prov, model) = (by(&r, "Writing: provider"), by(&r, "Model for titles, branch names and commit messages"));
        assert_eq!(prov["buttons"].as_array().unwrap().iter().map(|b| b["label"].as_str().unwrap()).collect::<Vec<_>>(), ["claude", "codex", "grok", "muse"]);
        assert_eq!(prov["buttons"][0]["on"], true); assert_eq!((prov["adv"].as_bool(), model["adv"].as_bool()), (Some(true), Some(true)));
        assert_eq!(model["buttons"].as_array().unwrap().iter().map(|b| b["value"].as_str().unwrap()).collect::<Vec<_>>(), ["text.model=", "text.model=haiku", "text.model=sonnet"]);
    }
    #[test] fn the_privacy_page_has_its_two_link_buttons_and_the_issue_form_names_the_version_os_and_arch() {
        let r = pg_rows("privacy", &[], json!({}), json!({"os": "linux", "arch": "x64"}));
        let b = by(&r, "Privacy & support")["buttons"].as_array().unwrap();
        let open: Vec<&Value> = b.iter().filter(|x| x["action"] == "open-url").collect();
        assert_eq!(open.len(), 2); assert_eq!(open[0]["value"], "https://backplane.works/privacy");
        let u = open[1]["value"].as_str().unwrap(); assert!(u.starts_with("https://github.com/BackplaneWorks/Backplane/issues/new?body=Version%3A") && u.contains("OS%3A%20linux%20x64"), "{u}");
        assert!(bug_url(&json!({"os": "plan9"})).contains("OS%3A%20unknown%20unknown"));
    }
    #[test] fn api_keys_list_names_only_and_forgetting_asks_once() {
        let dir = crate::plat::tmp::uncreated("keys-page");
        crate::settings::keys::add(&dir, "OPENAI_API_KEY", "sk-secret-123").unwrap();
        let info = json!({"home": dir.to_str().unwrap()});
        let r = pg_rows("keys", &[], json!({}), info.clone());
        let all = serde_json::to_string(&r).unwrap(); assert!(all.contains("OPENAI_API_KEY") && !all.contains("sk-secret-123"), "a key's value is never in a row");
        assert!(r.iter().any(|x| x["fields"].as_array().map_or(false, |f| f.iter().any(|f| f["vault"] == true && f["secret"] == true && f["value"] == ""))), "the key field is sealed");
        // press once: armed; the same again: the request, and nothing in between goes to the hub
        let s0 = json!({"rid": 1, "drafts": {}}); let o = act("h", &s0, "key-del", "OPENAI_API_KEY").unwrap(); assert!(o.cmds.is_empty()); assert_eq!(o.patch["drafts"]["@keys.rm"], "OPENAI_API_KEY");
        let s1 = json!({"rid": 1, "drafts": {"@keys.rm": "OPENAI_API_KEY"}}); let o = act("h", &s1, "key-del", "OPENAI_API_KEY").unwrap(); assert_eq!(o.cmds.len(), 1);
        assert!(o.cmds[0]["text"].as_str().unwrap().contains("api-del"));
        assert!(act("h", &s0, "key-err", "Name the key first.").unwrap().patch["drafts"]["@key.err"] == "Name the key first.");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test] fn the_fallback_hierarchy_edits_its_chain_by_setting_and_adds_only_installed_models() {
        let info = json!({"models": r#"{"claude":["opus"],"codex":["gpt-6"]}"#});
        let r = pg_rows("accounts", &[("fallback.chain", "claude/opus,codex/gpt-6"), ("fallback.on", "on")], json!({}), info.clone());
        let labels: Vec<&str> = r.iter().map(|x| x["label"].as_str().unwrap()).collect();
        assert!(labels.contains(&"1. Claude opus") && labels.contains(&"2. Codex gpt-6"), "{labels:?}");
        let second = r.iter().find(|x| x["label"] == "2. Codex gpt-6").unwrap();
        assert_eq!(second["buttons"][0]["value"], "fallback.chain=codex/gpt-6,claude/opus", "Move up");
        assert_eq!(second["buttons"][1]["value"], "fallback.chain=claude/opus", "Remove: the last one has no Move down");
        let enabled = r.iter().find(|x| x["label"] == "Failover order").unwrap(); assert_eq!(enabled["buttons"][0]["on"], true);
        assert_eq!(r.iter().find(|x| x["label"] == "Default order").unwrap()["buttons"][0]["value"], "fallback.chain=claude,codex,antigravity,grok");
        // nothing set: on, in the default order, each provider on its default model
        let r = pg_rows("accounts", &[], json!({}), info);
        let labels: Vec<&str> = r.iter().map(|x| x["label"].as_str().unwrap()).collect();
        assert!(labels.contains(&"1. Claude") && labels.contains(&"2. Codex") && labels.contains(&"3. Antigravity") && labels.contains(&"4. Grok") && !labels.contains(&"Default order"), "{labels:?}");
        assert_eq!(r.iter().find(|x| x["label"] == "Failover order").unwrap()["buttons"][0]["on"], true, "on until turned off");
        assert_eq!(r.iter().find(|x| x["label"] == "2. Codex").unwrap()["buttons"][0]["value"], "fallback.chain=codex,claude,antigravity,grok");
    }
    #[test] fn several_idle_set_up_lists_fold_and_one_under_way_stays() {
        let guide = |id: &str, name: &str, phase: &str| { let mut a = row(&format!("Set up {name}"), "x", vec![]); a["intro"] = json!(true);
            let mut b = row("1. Paired", "", vec![]); b["step"] = json!("done"); let mut c = row("3. Move", "", vec![btn("Not now", "machine-steps-hide", id, false)]); c["step"] = json!("todo"); c["phase"] = json!(phase); vec![a, b, c] };
        let d = json!({"linked": [{"id": "p1", "name": "hub", "url": "http://127.0.0.1:1"}, {"id": "p2", "name": "hub", "url": "http://127.0.0.1:2"}, {"id": "p3", "name": "mac", "url": "http://m"}]});
        let one = guide("p1", "hub", "checking"); assert_eq!(guides_folded(one.clone(), &d), one, "a machine just paired shows its list");
        let all: Vec<Value> = [guide("p1", "hub", "checking"), guide("p2", "hub", "offline"), guide("p3", "mac", "moving"), vec![head("Your machines")]].concat();
        let r = guides_folded(all.clone(), &d);
        assert_eq!(r[..4], all[6..], "the one that moves stays, and what follows it");
        let f: Vec<_> = r.iter().filter(|x| x["fold"] == true).map(|x| (s(x, "label"), s(x, "note"))).collect();
        assert_eq!(f, [("Set up hub", "127.0.0.1:1 · 1 of 2 done"), ("Set up hub", "127.0.0.1:2 · 1 of 2 done")], "two machines of one name are two folds");
        assert!(r[4..].iter().all(|x| x["adv"] == true) && r.iter().filter(|x| s(&x["buttons"][0], "action") == "machine-steps-hide").count() == 3, "every step keeps its buttons");
    }
    #[test] fn a_used_link_is_left_out_only_when_its_own_device_is_listed() {
        let r = devices_inner(&st(&[]), &json!({"drafts": {}}), &json!({"devices": {"devices": [{"id": "d1", "name": "Phone"}], "invitations": [
            {"id": "i1", "state": "used", "device": "d1", "deviceName": "Phone"}, {"id": "i2", "state": "used", "device": "d9", "deviceName": "Phone"}, {"id": "i3", "state": "used", "deviceName": "Phone"}, {"id": "i4", "state": "open"}]}}), true);
        let ids: Vec<&str> = r.iter().filter(|x| s(&x["buttons"][0], "action") == "device-uninvite").map(|x| s(&x["buttons"][0], "value")).collect();
        assert_eq!(ids, ["i2", "i3", "i4"], "matched by id, never by name");
    }
    #[test] fn devices_of_one_name_say_when_each_was_last_here() {
        let r = devices_inner(&st(&[]), &json!({"drafts": {}}), &json!({"devices": {"devices": [{"id": "a", "name": "Phone", "lastSeen": 1797900000000u64}, {"id": "b", "name": "Phone", "lastSeen": 1797000000000u64},
            {"id": "c", "name": "Tablet", "lastSeen": 1797900000000u64}, {"id": "d", "name": "Tablet", "lastSeen": 1, "revoked": true}]}}), true);
        let n: Vec<&str> = r.iter().filter(|x| s(&x["buttons"][0], "action") == "device-revoke").map(|x| s(x, "note")).collect();
        assert_eq!(n, ["Last seen 2026-12-22", "Last seen 2026-12-11", ""]);
        let r = devices_inner(&st(&[]), &json!({"drafts": {}}), &json!({"devices": {"devices": [{"id": "5a6e95c437", "name": "Phone", "lastSeen": 1797900000000u64}, {"id": "d704149be4", "name": "Phone", "lastSeen": 1797900001000u64}]}}), true);
        let n: Vec<&str> = r.iter().filter(|x| s(&x["buttons"][0], "action") == "device-revoke").map(|x| s(x, "note")).collect();
        assert_eq!(n, ["Last seen 2026-12-22 · 5a6e95", "Last seen 2026-12-22 · d70414"], "one day: the ids too");
    }
    #[test] fn two_projects_of_one_title_are_told_apart_on_both_sides_of_each_list() {
        let projects = json!([["p1", "Demo"], ["p2", "Demo"], ["p3", "Kiln"]]);
        let page = |allow: Value| { let i = json!({"projects": projects, "allow": allow, "servers": [], "skills": []}).to_string(); page_rows(&st(&[]), "agents", json!({"mcp": i, "skills": i})) };
        for action in ["mcp-allow", "skill-allow"] {
            let named = |allow: Value| { let r = page(allow);
                let rows: Vec<(String, String)> = r.iter().filter(|x| x["buttons"][1]["action"] == action).map(|x| (s(x, "label").to_string(), s(&x["buttons"][1], "value").to_string())).collect();
                let opts: Vec<(String, String)> = r.iter().filter(|x| x["select"]["action"] == action).flat_map(|x| x["select"]["options"].as_array().unwrap().clone()).map(|o| (s(&o, "label").to_string(), s(&o, "value").to_string())).collect();
                (rows, opts) };
            let own = |a: &str, b: &str| (a.to_string(), format!("{b}=allow"));
            assert_eq!(named(json!(["p1"])), (vec![own("Demo · p1", "p1")], vec![own("Demo · p2", "p2"), own("Kiln", "p3")]), "{action}: one may, the other asks");
            assert_eq!(named(json!(["p1", "p2"])), (vec![own("Demo · p1", "p1"), own("Demo · p2", "p2")], vec![own("Kiln", "p3")]), "{action}: both may");
            assert_eq!(named(json!([])).1.len(), 3, "{action}: both ask");
        }
        // the sandbox: one with a profile of its own, one that follows the hub's; then both with their own
        let of = |kv: &[(&str, &str)]| { let s0 = st(kv); let get = |k: &str| set(&s0, k, "").to_string(); let ps = [("p1", "Demo"), ("p2", "Demo"), ("p3", "Kiln")].map(|(a, b)| (a.to_string(), b.to_string()));
            let r = sandbox_folded(crate::agents::sandbox::view::rows(&get, &crate::agents::sandbox::view::Page { caps: None, projects: &ps, home: std::path::Path::new("/h"), draft: &|_| String::new() }));
            let own: Vec<String> = r.iter().filter(|x| x["project"].is_string()).map(|x| format!("{}={}", s(x, "label"), s(x, "project"))).collect();
            let opts: Vec<String> = r.iter().filter(|x| x["select"]["id"] == "sandbox-project").flat_map(|x| x["select"]["options"].as_array().unwrap().clone()).map(|o| s(&o, "label").to_string()).collect(); (own, opts) };
        let both = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(of(&[("sandbox.project.p1.profile", "strict")]), (both(&["Demo · p1=p1"]), both(&["Demo · p2", "Kiln"])));
        assert_eq!(of(&[("sandbox.project.p1.profile", "strict"), ("sandbox.project.p2.profile", "off")]), (both(&["Demo · p1=p1", "Demo · p2=p2"]), both(&["Kiln"])));
    }
    #[test] fn cad_keeps_the_typed_path_and_sets_it_on_a_press() {
        let r = pg_rows("cad", &[], json!({}), json!({"kicad.cli": "/usr/bin/kicad-cli", "kicad.version": "10.0.7"}));
        assert!(s(by(&r, "KiCad"), "note").contains("10.0.7")); assert_eq!(by(&r, "KiCad path")["fields"][0]["name"], "kpath");
        let s = json!({"rid": 3, "drafts": {"@f.kpath": " /opt/kicad/bin "}}); let o = act("h", &s, "kicad-path", "").unwrap();
        assert!(o.cmds[0]["text"].as_str().unwrap().contains(r#""key":"kicad.path","value":"/opt/kicad/bin""#));
    }
    /// Settings › CAD › Mech tab: SolidCraft unless Backplane's own viewer is chosen; a press sets `viewer.mech`, which the thread picture carries (`mechView`).
    #[test] fn the_mech_tab_row_chooses_solidcraft_or_backplanes_viewer() {
        let mech = |st: &State| cad_with(st, &json!({"drafts": {}}), &json!({}), None, None).into_iter().find(|r| r["label"] == "Mech tab").expect("the row");
        let r = mech(&st(&[])); assert_eq!((r["buttons"][0]["label"].as_str(), r["buttons"][0]["on"].as_bool()), (Some("SolidCraft"), Some(true)));
        assert_eq!((r["buttons"][1]["value"].as_str(), r["buttons"][1]["on"].as_bool()), (Some("viewer.mech=backplane"), Some(false)));
        let b = st(&[("viewer.mech", "backplane")]); assert_eq!(mech(&b)["buttons"][1]["on"], true);
        assert_eq!((super::super::thread::mech_view(&st(&[])), super::super::thread::mech_view(&b)), ("solidcraft", "backplane"));
        let o = act("h", &json!({"rid": 3}), "setting", "viewer.mech=backplane").unwrap(); assert!(o.cmds[0]["text"].as_str().unwrap().contains(r#""key":"viewer.mech","value":"backplane""#));
    }
    fn cad_rows(info: Value, drafts: Value, pkg: Option<&crate::files::kicad::install::Package>) -> Vec<Value> {
        let r = cad_with(&st(&[]), &json!({"drafts": drafts}), &info, pkg, None); r
    }
    #[test] fn blender_settings_require_consent_and_report_progress() {
        let session = json!({"rid":3,"drafts":{}});
        assert!(act("hub",&session,"blender-install","").unwrap().cmds.is_empty());
        let ask = act("hub",&session,"blender-ask","").unwrap();
        let sent = act("hub",&ask.patch,"blender-install","").unwrap();
        let rpc: Value = serde_json::from_str(sent.cmds[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(rpc["m"],"blender.runtime");
        assert_eq!(rpc["p"],json!({"action":"install","consent":true}));
        let info = json!({"blender.runtime":json!({"running":true,"download_bytes":36000000}).to_string()});
        let row = cad_rows(info,json!({}),None).into_iter().find(|r|r["label"]=="Blender").unwrap();
        assert!(row["note"].as_str().unwrap().contains("36 MB"));
        assert!(row["buttons"].as_array().unwrap().is_empty());
    }
    #[test] fn install_freecad_shows_only_while_freecad_is_not_found_and_asks_first() {
        use crate::settings::tools_install::{plan, FREECAD_WIN};
        // true: FreeCAD's own release here (Linux); false: only its page
        let rows = |info: Value, drafts: Value, here: Option<bool>| cad_with(&st(&[]), &json!({"drafts": drafts}), &info, None, here.map(|h| plan("freecad", if h { "linux" } else { "freebsd" }, "x64", false, false).unwrap()));
        let label = |r: &[Value], l: &str| r.iter().find(|x| x["label"] == l).cloned();
        let none = json!({"kicad.cli": "/usr/bin/kicad-cli", "home": "/h"});
        let r = rows(none.clone(), json!({}), Some(true));
        let at = r.iter().position(|x| x["label"] == "FreeCAD").unwrap();
        assert_eq!(r[at + 1]["label"], "Install FreeCAD", "under FreeCAD's own row"); assert_eq!(btns(&r[at + 1]), [("Install FreeCAD".to_string(), "freecad-install-ask".to_string())]);
        let ask = label(&rows(none.clone(), json!({"@finstall": "ask"}), Some(true)), "Install FreeCAD?").unwrap();
        assert_eq!(btns(&ask)[0], ("Install".to_string(), "freecad-install".to_string())); assert!(ask["note"].as_str().unwrap().contains("/h/freecad") && ask["note"].as_str().unwrap().contains("github.com/FreeCAD/FreeCAD"));
        let mut run = none.clone(); run["onboard.installs"] = json!(json!({"freecad": {"state": "running", "note": "Downloading FreeCAD 1.1.4"}}).to_string());
        assert_eq!(label(&rows(run, json!({}), Some(true)), "Installing FreeCAD").unwrap()["note"], "Downloading FreeCAD 1.1.4.");
        let mut bad = none.clone(); bad["onboard.installs"] = json!(json!({"freecad": {"state": "failed", "note": "FreeCAD checksum mismatch"}}).to_string());
        let f = label(&rows(bad, json!({}), Some(true)), "Install FreeCAD").unwrap(); assert_eq!(f["note"], "FreeCAD checksum mismatch."); assert_eq!(btns(&f)[0].1, "freecad-install-ask");
        // only a download page here: said, with no button; found: no row; nothing known of this computer: no row
        let page = label(&rows(none.clone(), json!({}), Some(false)), "Install FreeCAD").unwrap(); assert!(btns(&page).is_empty() && page["note"].as_str().unwrap().contains("freecad.org"));
        let mut found = none.clone(); found["freecad"] = json!("/usr/bin/freecadcmd");
        assert!(label(&rows(found, json!({}), Some(true)), "Install FreeCAD").is_none());
        assert!(label(&rows(none.clone(), json!({}), None), "Install FreeCAD").is_none());
        // Windows with no winget: the pinned installer, asked first, with its version and where it goes; its download shows a bar
        let win = |drafts: Value, info: Value| cad_with(&st(&[]), &json!({"drafts": drafts}), &info, None, plan("freecad", "windows", "x64", false, false));
        assert_eq!(btns(&label(&win(json!({}), none.clone()), "Install FreeCAD").unwrap()), [("Install FreeCAD".to_string(), "freecad-install-ask".to_string())]);
        let ask = label(&win(json!({"@finstall": "ask"}), none.clone()), "Install FreeCAD?").unwrap(); let n = ask["note"].as_str().unwrap();
        assert!(n.contains(FREECAD_WIN.version) && n.contains("%LOCALAPPDATA%\\Programs") && n.contains("about 495 MB") && n.contains("no administrator"), "{n}");
        let mut run = none.clone(); run["onboard.installs"] = json!(json!({"freecad": {"state": "running", "note": "Downloading FreeCAD 1.1.4: 312 of 495 MB", "progress": 0.63}}).to_string());
        let r = label(&win(json!({}), run), "Installing FreeCAD").unwrap(); assert_eq!(r["progress"], json!(0.63)); assert_eq!(r["note"], "Downloading FreeCAD 1.1.4: 312 of 495 MB.");
        let wg = label(&cad_with(&st(&[]), &json!({"drafts": {"@finstall": "ask"}}), &none, None, plan("freecad", "windows", "x64", true, false)), "Install FreeCAD?").unwrap();
        assert!(wg["note"].as_str().unwrap().contains("winget"));
        // the press: asks first, then starts the same install setup's button runs
        let o = act("h", &json!({"rid": 3, "drafts": {}}), "freecad-install", "").unwrap(); assert_eq!(o.patch["drafts"]["@finstall"], "ask"); assert!(o.cmds.is_empty());
        let o = act("h", &json!({"rid": 3, "drafts": {"@finstall": "ask"}}), "freecad-install", "").unwrap();
        assert!(o.cmds[0]["text"].as_str().unwrap().contains(r#""m":"onboard.install""#) && o.cmds[0]["text"].as_str().unwrap().contains(r#""tool":"freecad""#));
    }
    #[test]
    fn design_mode_setting_selects_the_stored_choice() {
        for (saved, choice) in [("", "auto"), ("viewer", "viewer"), ("kicad", "kicad")] {
            let rows = cad_with(&st(&[(crate::present::design_mode::SETTING, saved)]), &json!({}), &Value::Null, None, None);
            let row = rows.iter().find(|row| row["label"] == "Open designs in").unwrap();
            let selected: Vec<_> = row["buttons"].as_array().unwrap().iter().filter(|b| b["on"] == true).collect();
            assert_eq!(selected.len(), 1);
            assert_eq!(selected[0]["action"], "setting");
            assert_eq!(selected[0]["value"], format!("viewer.designMode={choice}"));
        }
    }
    fn btns(r: &Value) -> Vec<(String, String)> { r["buttons"].as_array().unwrap().iter().map(|b| (b["label"].as_str().unwrap().to_string(), b["action"].as_str().unwrap().to_string())).collect() }
    #[test] fn install_kicad_shows_only_while_kicad_is_not_found() {
        use crate::files::kicad::install::LINUX;
        let found = cad_rows(json!({"kicad.cli": "/usr/bin/kicad-cli", "kicad.version": "10.0.7"}), json!({}), Some(&LINUX));
        assert!(!found.iter().any(|r| r["label"].as_str().unwrap().contains("Install")), "{found:?}");
        assert!(!cad_rows(json!({"kicad.status": "checking"}), json!({}), Some(&LINUX)).iter().any(|r| r["label"].as_str().unwrap().contains("Install")));
        let r = cad_rows(json!({"kicad.status": "missing", "home": "/h"}), json!({}), Some(&LINUX));
        assert_eq!(r[0]["note"], "Not found. Install below or set a custom path.");
        assert_eq!(r[1]["label"], "Install KiCad"); assert_eq!(btns(&r[1]), [("Install KiCad".to_string(), "kicad-install-ask".to_string())]);
        assert!(r[1]["note"].as_str().unwrap().contains(LINUX.version));
        // no package for this computer: said, nothing to press
        let r = cad_rows(json!({"kicad.status": "missing"}), json!({}), None);
        assert!(r[1]["note"].as_str().unwrap().starts_with("No Backplane KiCad is published for this computer") && btns(&r[1]).is_empty());
    }
    /// The system's own KiCad (stock): Settings says it is stock and offers Backplane KiCad beside it, through the same ask; a too-old or
    /// broken one gets the plain offer; with nothing published for this computer there is nothing to press.
    #[test] fn a_stock_kicad_is_named_and_backplane_kicad_offered_beside_it() {
        use crate::files::kicad::install::LINUX;
        let stock = json!({"kicad.cli": "/usr/bin/kicad-cli", "kicad.version": "10.0.7", "kicad.status": "stock", "home": "/h"});
        let r = cad_rows(stock.clone(), json!({}), Some(&LINUX));
        assert_eq!(r[0]["note"], "Stock KiCad 10.0.7");
        assert_eq!(r[1]["label"], "Install Backplane KiCad"); assert_eq!(btns(&r[1]), [("Install Backplane KiCad".to_string(), "kicad-install-ask".to_string())]);
        let n = r[1]["note"].as_str().unwrap(); assert!(n.starts_with("This computer's KiCad is stock KiCad 10.0.7. It can open in windows of its own") && n.contains(LINUX.version) && n.ends_with("opens inside Backplane."), "{n}");
        let ask = cad_rows(stock.clone(), json!({"@kinstall": "ask"}), Some(&LINUX));
        assert_eq!(ask[1]["label"], "Install Backplane KiCad?"); assert_eq!(btns(&ask[1])[0], ("Install".to_string(), "kicad-install".to_string())); assert!(ask[1]["note"].as_str().unwrap().contains("/h/kicad"));
        let mut run = stock.clone(); run["kicad.install"] = json!(json!({"state": "running", "version": LINUX.version, "note": "Unpacking"}).to_string());
        assert_eq!(cad_rows(run, json!({}), Some(&LINUX))[1]["label"], format!("Installing Backplane KiCad {}", LINUX.version));
        for st in ["old", "broken"] { let mut o = stock.clone(); o["kicad.status"] = json!(st); let r = cad_rows(o, json!({}), Some(&LINUX)); assert_eq!(r[1]["label"], "Install KiCad", "{st}"); assert!(r[0]["note"].as_str().unwrap().starts_with("Version 10.0.7")); }
        assert_eq!(cad_rows(stock, json!({}), None)[1]["label"], "FreeCAD", "nothing published for this computer: no row");
    }
    #[test] fn install_kicad_asks_first_then_shows_progress_failure_and_the_result() {
        use crate::files::kicad::install::LINUX;
        let ask = cad_rows(json!({"kicad.status": "missing", "home": "/h"}), json!({"@kinstall": "ask"}), Some(&LINUX));
        assert_eq!(ask[1]["label"], "Install Backplane KiCad?");
        let n = ask[1]["note"].as_str().unwrap(); assert!(n.contains("github.com/BackplaneWorks/Backplane_KiCad") && n.contains("/h/kicad") && n.contains("no administrator password"), "{n}");
        assert_eq!(btns(&ask[1]), [("Install".to_string(), "kicad-install".to_string()), ("Cancel".to_string(), "kicad-install-cancel".to_string())]);
        let run = cad_rows(json!({"kicad.status": "missing", "kicad.install": json!({"state": "running", "version": LINUX.version, "note": "Unpacking"}).to_string()}), json!({}), Some(&LINUX));
        assert_eq!((run[1]["label"].as_str().unwrap(), run[1]["note"].as_str().unwrap()), (format!("Installing Backplane KiCad {}", LINUX.version).as_str(), "Unpacking. This takes about a minute.")); assert!(btns(&run[1]).is_empty());
        let bad = cad_rows(json!({"kicad.status": "missing", "kicad.install": r#"{"state":"failed","note":"KiCad install failed: KiCad archive checksum mismatch"}"#}), json!({}), Some(&LINUX));
        assert_eq!(bad[1]["note"], "KiCad install failed: KiCad archive checksum mismatch."); assert_eq!(btns(&bad[1])[0].1, "kicad-install-ask");
        let done = cad_rows(json!({"kicad.cli": format!("/h/kicad/{}/bin/kicad-cli", LINUX.version), "kicad.version": LINUX.version, "kicad.install": json!({"state": "done", "note": format!("Installed Backplane KiCad {0} in /h/kicad/{0}", LINUX.version)}).to_string()}), json!({}), Some(&LINUX));
        assert_eq!(done[0]["note"], format!("Version {0}. Installed by Backplane just now.", LINUX.version));
        assert_eq!(done[1]["label"], "FreeCAD");
    }
    /// An older Backplane KiCad (bp.4 when bp.8 is published) gets the Update row, through the same ask; the current one gets none.
    #[test] fn an_older_backplane_kicad_is_offered_the_update_row() {
        use crate::files::kicad::install::LINUX;
        let old = json!({"kicad.cli": "/h/kicad/10.99.0-bp.4/bin/kicad-cli", "kicad.version": "10.99.0-bp.4", "kicad.status": "ok"});
        let r = cad_rows(old.clone(), json!({}), Some(&LINUX));
        assert_eq!(r[1]["label"], "Update Backplane KiCad"); assert_eq!(btns(&r[1])[0].1, "kicad-install-ask");
        let ask = cad_rows(old, json!({"@kinstall": "ask"}), Some(&LINUX)); assert_eq!(btns(&ask[1])[0], ("Update".to_string(), "kicad-install".to_string()));
        let cur = cad_rows(json!({"kicad.cli": format!("/h/kicad/{}/bin/kicad-cli", LINUX.version), "kicad.version": LINUX.version, "kicad.status": "ok"}), json!({}), Some(&LINUX));
        assert_eq!(cur[1]["label"], "FreeCAD", "no update row for the current one");
        let lib = cad_rows(json!({"kicad.cli": "/h/kicad/10.99.0-bp.13/bin/kicad-cli", "kicad.version": "10.99.0-bp.13", "kicad.status": "ok", "kicad.library": "2026.11.13 (314532f)"}), json!({}), Some(&LINUX));
        assert!(lib[0].to_string().contains("Version 10.99.0-bp.13 · library 2026.11.13"), "{}", lib[0]);
    }
    #[test] fn install_is_sent_only_after_the_ask_and_cancel_sends_nothing() {
        let o = act("h", &json!({"rid": 4, "drafts": {}}), "kicad-install-ask", "").unwrap(); assert!(o.cmds.is_empty()); assert_eq!(o.patch["drafts"]["@kinstall"], "ask");
        // a page asked for while Settings is shut opens Settings on it in the one action (the KiCad pane's Install Backplane KiCad); open, it only turns the page
        let o = act("h", &json!({"rid": 4, "drafts": {}}), "settings-page", "cad").unwrap(); assert_eq!(o.patch["open"]["settings"], true); assert_eq!(o.patch["drafts"]["@settings.page"], "editors");
        let o = act("h", &json!({"rid": 4, "open": {"settings": true}, "drafts": {}}), "settings-page", "cad").unwrap(); assert!(o.patch["open"].is_null()); assert_eq!(o.patch["drafts"]["@settings.page"], "editors");
        let o = act("h", &json!({"rid": 4, "drafts": {}}), "settings-page", "").unwrap(); assert!(o.patch["open"].is_null(), "the list of pages opens nothing");
        let o = act("h", &json!({"rid": 4, "drafts": {"@kinstall": "ask"}}), "kicad-install-cancel", "").unwrap(); assert!(o.cmds.is_empty()); assert_eq!(o.patch["drafts"]["@kinstall"], "");
        let o = act("h", &json!({"rid": 4, "drafts": {}}), "kicad-install", "").unwrap(); assert!(o.cmds.is_empty(), "no consent without the ask");
        let o = act("h", &json!({"rid": 4, "drafts": {"@kinstall": "ask"}}), "kicad-install", "").unwrap();
        assert_eq!(o.cmds[0]["text"].as_str().unwrap(), r#"{"id":4,"m":"kicad.install","p":{"consent":true}}"#); assert_eq!(o.patch["drafts"]["@kinstall"], "");
    }
    #[test] fn a_kicad_path_that_holds_no_kicad_is_said_to_be_passed_over() {
        let used = json!({"kicad.cli": "/usr/bin/kicad-cli", "kicad.version": "10.0.6"});
        let bad = cad_with(&st(&[("kicad.path", "/nonexistent/kicad-cli")]), &json!({"drafts": {}}), &used, None, None);
        assert_eq!(bad[0]["note"], "Version 10.0.6. Nothing runs at /nonexistent/kicad-cli, so this one is used.");
        let folder = cad_with(&st(&[("kicad.path", "/opt/kicad/")]), &json!({"drafts": {}}), &json!({"kicad.cli": "/opt/kicad/bin/kicad-cli", "kicad.version": "9.0.1"}), None, None);
        assert_eq!(folder[0]["note"], "Version 9.0.1", "a folder that holds the one used is fine");
        assert_eq!(cad_with(&st(&[]), &json!({"drafts": {}}), &used, None, None)[0]["note"], "Version 10.0.6");
    }
    #[test] fn cad_sets_the_freecad_path_on_a_press() {
        let r = pg_rows("cad", &[], json!({}), json!({"kicad.cli": "/usr/bin/kicad-cli"}));
        let f = by(&r, "FreeCAD path"); assert_eq!(f["fields"][0]["name"], "fpath"); assert_eq!(f["buttons"][0]["action"], "freecad-path");
        let s = json!({"rid": 3, "drafts": {"@f.fpath": " /opt/fc/bin/freecadcmd "}}); let o = act("h", &s, "freecad-path", "").unwrap();
        assert!(o.cmds[0]["text"].as_str().unwrap().contains(r#""key":"freecad.path","value":"/opt/fc/bin/freecadcmd""#));
    }
    #[test] fn usage_adds_the_thread_totals_per_provider() {
        let mut s = st(&[("tok.t.a", "2/100/50/0/30/0/2000000000/2/2"), ("tok.t.b", "1/10/0/0/5/0/0/0/1"), ("tok.t.c", "3/1/1/1/1/0/0/0/3")]);
        for (id, p) in [("a", "claude"), ("b", "claude"), ("c", "codex"), ("d", "codex")] { s.apply(&json!({"$":"ThreadCreated","id":id,"project":"p","title":id,"at":1,"env":"local","branch":"","worktree":"","provider":p,"model":"m"})); }
        let v = view(&s, &json!({"drafts": {"@settings.page": "usage"}}), &json!({}));
        let rows = v["rows"].as_array().unwrap();
        let note = |l: &str| rows.iter().find(|r| r["label"] == l).unwrap()["note"].as_str().unwrap().to_string();
        let split = |l: &str| rows.iter().find(|r| r["label"] == l && r["adv"] == true).unwrap()["note"].as_str().unwrap().to_string();
        assert_eq!(split("claude"), "3 turns · input 110 · cache read 50 · cache write 0 · output 35 · $2.00");
        assert!(split("codex").starts_with("3 turns") && split("codex").ends_with("cost not reported"));
        assert!(split("Every provider").starts_with("6 turns · input 111"), "{}", split("Every provider"));
        assert_eq!(note("All threads"), "6 turns · 199 tokens · $2.00");
        assert_eq!(note("a"), "m · 2 turns · 180 · $2.00"); assert!(rows.iter().find(|r| r["label"] == "a").unwrap()["meter"].as_f64().unwrap() == 1.0, "the bars are against the longest");
        assert_eq!(note("m"), "6 turns · 199 · $2.00");
        assert_eq!(rows.iter().filter(|r| r["label"] == "Plan guardrails").count(), 1, "the guardrails are said once, by their own row on Accounts");
        assert_eq!(note_of_empty(), "No turns counted yet.");
    }
    #[test] fn the_spend_bars_follow_the_money_not_the_tokens() {
        // "few" spends 4 dollars on 100 tokens, "many" 1 dollar on 9,000, "quiet" does not report its cost
        let mut s = st(&[("tok.t.few", "1/100/0/0/0/0/4000000000/1/1"), ("tok.t.many", "1/9000/0/0/0/0/1000000000/1/1"), ("tok.t.quiet", "1/50000/0/0/0/0/0/0/1")]);
        for (id, m) in [("few", "m1"), ("many", "m2"), ("quiet", "m3")] { s.apply(&json!({"$":"ThreadCreated","id":id,"project":"p","title":id,"at":1,"env":"local","branch":"","worktree":"","provider":"claude","model":m})); }
        let v = page_rows(&s, "accounts", json!({}));
        let of = |l: &str| v.iter().find(|r| r["label"] == l).unwrap_or_else(|| panic!("{l}"));
        assert_eq!((of("few")["meter"].as_f64(), of("many")["meter"].as_f64()), (Some(1.0), Some(0.25)));
        assert!(of("quiet")["meter"].is_null() && s_(of("quiet")).contains("cost not reported"), "no bar where the cost is not known: {}", of("quiet"));
        let at = |l: &str| v.iter().position(|r| r["label"] == l).unwrap(); assert!(at("few") < at("many"));
    }
    fn s_(r: &Value) -> &str { s(r, "note") }
    #[test] fn usage_insights_reflect_active_quota_and_budget_guardrails_and_effort_tags() {
        let mut s = st(&[
            ("tok.t.a", "10/50000/100000/0/10000/0/5000000000/10/10"),
            ("effort.a", "xhigh"),
            ("speed.a", "fast"),
            ("quota.stop.five_hour_pct", "80"),
            ("task.budget.default_usd", "5"),
        ]);
        s.apply(&json!({"$":"ThreadCreated","id":"a","project":"p","title":"DDR3 routing","at":1,"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-5-5"}));
        let v = view(&s, &json!({"drafts": {"@settings.page": "usage"}}), &json!({}));
        let rows = v["rows"].as_array().unwrap();
        let note = |l: &str| rows.iter().find(|r| r["label"] == l).unwrap()["note"].as_str().unwrap().to_string();
        assert!(note("DDR3 routing").starts_with("Opus 5.5/xhigh/Fast · 10 turns"), "{}", note("DDR3 routing"));
        assert_eq!(note("Opus 5.5"), "10 turns · 160k · $5.00");
        assert_eq!(by(&page_rows(&s, "accounts", json!({})), "Plan guardrails")["note"], "Quota stop: 5-hour 80% · Default task budget: $5 · Subagent effort: inherit.");
    }
    #[test] fn plan_guardrail_presets_set_all_four_keys_and_light_active_chip() {
        let sent = |o: &Out| -> Vec<(String, String)> {
            o.cmds.iter().map(|c| {
                let m: Value = serde_json::from_str(c["text"].as_str().unwrap()).unwrap();
                (m["p"]["key"].as_str().unwrap().to_string(), m["p"]["value"].as_str().unwrap().to_string())
            }).collect()
        };
        let sm = act("h", &json!({"rid": 1, "drafts": {"@q5h.err": "bad"}}), crate::agents::quota::PRESET_ACTION, "small").unwrap();
        assert_eq!(sent(&sm), vec![
            ("quota.stop.five_hour_pct".into(), "80".into()),
            ("quota.stop.weekly_pct".into(), "85".into()),
            ("task.budget.default_usd".into(), "2".into()),
            ("task.effort.default".into(), "medium".into()),
        ]);
        assert_eq!(sm.patch["drafts"]["@q5h.err"], "");

        let bal = act("h", &json!({"rid": 1}), crate::agents::quota::PRESET_ACTION, "balanced").unwrap();
        assert_eq!(sent(&bal), vec![
            ("quota.stop.five_hour_pct".into(), "90".into()),
            ("quota.stop.weekly_pct".into(), "90".into()),
            ("task.budget.default_usd".into(), "5".into()),
            ("task.effort.default".into(), "medium".into()),
        ]);

        let off = act("h", &json!({"rid": 1}), crate::agents::quota::PRESET_ACTION, "off").unwrap();
        assert_eq!(sent(&off), vec![
            ("quota.stop.five_hour_pct".into(), "".into()),
            ("quota.stop.weekly_pct".into(), "".into()),
            ("task.budget.default_usd".into(), "".into()),
            ("task.effort.default".into(), "".into()),
        ]);
        assert!(act("h", &json!({"rid": 1}), crate::agents::quota::PRESET_ACTION, "nope").is_none());

        // Active preset chip lights up on Settings > Accounts (and legacy "usage" slug)
        let s = st(&[
            ("quota.stop.five_hour_pct", "80"),
            ("quota.stop.weekly_pct", "85"),
            ("task.budget.default_usd", "2"),
            ("task.effort.default", "medium"),
        ]);
        for page in ["usage", "accounts"] {
            let v = view(&s, &json!({"drafts": {"@settings.page": page}}), &json!({}));
            let g = v["rows"].as_array().unwrap().iter().find(|r| r["label"] == "Plan guardrails").expect(page);
            let on: Vec<&str> = g["buttons"].as_array().unwrap().iter().filter(|b| b["on"] == true).map(|b| b["value"].as_str().unwrap()).collect();
            assert_eq!(on, ["small"], "{page}");
            assert!(g["note"].as_str().unwrap().contains("Subagent effort: medium"), "{}", g["note"]);
        }
        let tv = view(&s, &json!({"drafts": {"@settings.page": "accounts"}}), &json!({}));
        let eff_row = tv["rows"].as_array().unwrap().iter().find(|r| r["label"] == "Default subagent effort").unwrap();
        let eff_on: Vec<&str> = eff_row["buttons"].as_array().unwrap().iter().filter(|b| b["on"] == true).map(|b| b["label"].as_str().unwrap()).collect();
        assert_eq!(eff_on, ["Medium"]);
    }
    fn note_of_empty() -> String { by(&page_rows(&st(&[]), "usage", json!({})), "Tokens and cost")["note"].as_str().unwrap().to_string() }
    #[test] fn a_page_leads_with_the_way_back_and_marks_the_current_chip() {
        let v = view(&st(&[("settle.idle.minutes", "30"), ("restart.continue", "off")]), &json!({"drafts": {"@settings.page": "threads"}}), &json!({}));
        assert_eq!(v["rows"][0]["buttons"][0]["value"], ""); assert_eq!(v["rows"][0]["buttons"][0]["action"], "settings-page");
        let grace = v["rows"].as_array().unwrap().iter().find(|r| r["label"] == "Worker grace (minutes)").unwrap();
        let on: Vec<&str> = grace["buttons"].as_array().unwrap().iter().filter(|b| b["on"] == true).map(|b| b["label"].as_str().unwrap()).collect();
        assert_eq!(on, ["30"]); assert_eq!(grace["note"], "Idle workers settle. 0 is never.", "the lit chip says the number");
        let restart = v["rows"].as_array().unwrap().iter().find(|r| r["label"] == "Continue after a restart").unwrap();
        assert_eq!(restart["buttons"][1]["on"], true, "off is lit");
        let env = v["rows"].as_array().unwrap().iter().find(|r| r["label"] == "New threads work in").unwrap();
        assert_eq!((env["buttons"][0]["value"].as_str(), env["buttons"][0]["on"].as_bool()), (Some("thread.env=auto"), Some(true)), "auto by default");
        let v = view(&st(&[("thread.env", "local")]), &json!({"drafts": {"@settings.page": "threads"}}), &json!({}));
        assert_eq!(v["rows"].as_array().unwrap().iter().find(|r| r["label"] == "New threads work in").unwrap()["buttons"][1]["on"], true, "local is lit");
    }
    #[test] fn a_chip_sends_setting_set_with_the_next_rid() {
        let o = act("h", &json!({"rid": 5}), "setting", "ui.theme=light").unwrap();
        assert_eq!(o.cmds[0]["text"], json!(r#"{"id":5,"m":"setting.set","p":{"key":"ui.theme","value":"light"}}"#)); assert_eq!(o.patch["rid"], 6);
        assert_eq!(o.cmds[0]["hub"], "h"); assert!(act("h", &json!({"rid": 5}), "setting", "no-equals").is_none());
    }
    #[test] fn the_page_opens_shuts_and_an_unknown_page_is_the_menu() {
        assert_eq!(act("h", &json!({}), "flag", "settings").unwrap().patch["open"]["settings"], true);
        assert_eq!(act("h", &json!({"open": {"settings": true}}), "flag", "settings").unwrap().patch["open"]["settings"], false);
        assert_eq!(act("h", &json!({}), "settings-page", "nonsense").unwrap().patch["drafts"]["@settings.page"], "");
        assert_eq!(page(&json!({"drafts": {"@settings.page": "usage"}})), "accounts"); assert_eq!(page(&json!({"drafts": {"@settings.page": "nope"}})), "", "an unknown page is the menu");
    }
    #[test] fn the_webhook_address_saves_only_when_http_or_empty() {
        let bad = act("h", &json!({"rid": 1, "drafts": {"@f.whurl": "ftp://x"}}), "hook-url", "").unwrap();
        assert!(bad.cmds.is_empty()); assert_eq!(bad.patch["drafts"]["@hook.err"], "bad");
        let ok = act("h", &json!({"rid": 1, "drafts": {"@f.whurl": " https://e.com/h "}}), "hook-url", "").unwrap();
        assert_eq!(ok.cmds.len(), 1); assert!(ok.cmds[0]["text"].as_str().unwrap().contains(r#""value":"https://e.com/h""#));
        let off = act("h", &json!({"rid": 1, "drafts": {"@f.whurl": ""}}), "hook-url", "").unwrap();
        assert_eq!(off.cmds.len(), 1, "empty turns it off");
        assert!(act("h", &json!({"rid": 1, "drafts": {}}), "hook-url", "").unwrap().cmds.is_empty(), "nothing typed, nothing sent");
        let t = view(&st(&[]), &json!({"drafts": {"@settings.page": "notifications", "@hook.err": "bad"}}), &json!({}));
        assert!(t["rows"].as_array().unwrap().iter().any(|r| r["note"] == "Enter an http or https URL."));
    }
    #[test] fn the_browser_page_saves_a_good_start_page_and_resets_and_blanks_without_one() {
        use crate::settings::browser_start as b;
        assert_eq!(canon("browser"), "general");
        let sent = |o: &Out| o.cmds.iter().map(|c| serde_json::from_str::<Value>(c["text"].as_str().unwrap()).unwrap()).map(|m| (m["m"].as_str().unwrap().to_string(), m["p"].clone())).collect::<Vec<_>>();
        let set = |v: &str| vec![("setting.set".to_string(), json!({"key": b::KEY, "value": v}))];
        let ok = act("h", &json!({"rid": 1, "drafts": {"@f.bstart": " example.com/docs "}}), b::ACTION, "save").unwrap();
        assert_eq!(sent(&ok), set("https://example.com/docs"), "a bare host gets https://"); assert_eq!(ok.patch["drafts"]["@f.bstart"], Value::Null, "the field shows the stored address again");
        let bad = act("h", &json!({"rid": 1, "drafts": {"@f.bstart": "javascript:alert(1)"}}), b::ACTION, "save").unwrap();
        assert!(bad.cmds.is_empty()); assert_eq!(bad.patch["drafts"]["@bstart.err"], b::BAD);
        assert!(act("h", &json!({"rid": 1, "drafts": {}}), b::ACTION, "save").unwrap().cmds.is_empty(), "nothing typed, nothing sent");
        assert_eq!(sent(&act("h", &json!({"rid": 1, "drafts": {"@f.bstart": "x y"}}), b::ACTION, "reset").unwrap()), set(""), "reset needs no address");
        assert_eq!(sent(&act("h", &json!({"rid": 1, "drafts": {}}), b::ACTION, "blank").unwrap()), set("blank"));
        assert_eq!(act("h", &json!({}), "bfield", "bstart\u{1f}exa").unwrap().patch["drafts"]["@f.bstart"], "exa");
        let page = |kv: &[(&str, &str)], drafts: Value| view(&st(kv), &json!({"drafts": drafts}), &json!({}));
        let p = page(&[], json!({"@settings.page": "browser"}));
        let r0 = p["rows"].as_array().unwrap().iter().find(|r| r["label"] == "Start page").unwrap();
        assert_eq!(r0["fields"][0]["value"], b::DEFAULT, "{p}");
        let p = page(&[(b::KEY, "https://example.com")], json!({"@settings.page": "browser", "@bstart.err": b::BAD}));
        let r = p["rows"].as_array().unwrap().iter().find(|r| r["label"] == "Start page").unwrap();
        assert_eq!((r["fields"][0]["value"].as_str(), r["note"].as_str()), (Some("https://example.com"), Some(b::BAD)));
    }
    #[test] fn typed_text_is_kept_in_the_session_and_shown_back() {
        let o = act("h", &json!({}), "bfield", "whurl\u{1f}https://a").unwrap();
        assert_eq!(o.patch["drafts"]["@f.whurl"], "https://a");
        let v = view(&st(&[("push.webhook.url", "https://old")]), &json!({"drafts": {"@settings.page": "notifications", "@f.whurl": "https://new"}}), &json!({}));
        let r = v["rows"].as_array().unwrap().iter().find(|r| r["label"] == "Address").unwrap();
        assert_eq!(r["fields"][0]["value"], "https://new");
        let saved = view(&st(&[("push.webhook.url", "https://old")]), &json!({"drafts": {"@settings.page": "notifications"}}), &json!({}));
        assert_eq!(saved["rows"].as_array().unwrap().iter().find(|r| r["label"] == "Address").unwrap()["fields"][0]["value"], "https://old");
    }
    fn page_rows(s: &State, page: &str, info: Value) -> Vec<Value> { view(s, &json!({"drafts": {"@settings.page": page}}), &info)["rows"].as_array().unwrap().clone() }
    #[test] fn the_menu_rows_carry_what_each_page_holds_for_the_search() {
        let v = view(&st(&[]), &json!({}), &json!({}));
        let words = |page: &str| v["rows"].as_array().unwrap().iter().find(|r| r["buttons"][0]["value"] == page).unwrap()["words"].as_str().unwrap().to_string();
        assert!(words("general").lines().any(|l| l == "Hub default theme") && words("general").lines().any(|l| l == "Thread list"), "{}", words("general"));
        assert!(!words("accounts").contains("Thread list") && !words("accounts").is_empty());
        assert!(v["rows"].as_array().unwrap().iter().all(|r| r["words"].is_string() && r["note"] == ""), "words are not a note: nothing more is drawn");
        let notes = |page: &str| v["rows"].as_array().unwrap().iter().find(|r| r["buttons"][0]["value"] == page).unwrap()["notes"].as_str().unwrap().to_string();
        for (id, _) in PAGES { assert_eq!(words(id).split('\n').count(), notes(id).split('\n').count(), "{id}: a note for each label, on its line"); }
        let at = words("general").lines().position(|l| l == "Group projects").unwrap();
        assert!(v["rows"].as_array().unwrap().iter().find(|r| r["buttons"][0]["value"] == "general").unwrap()["also"].as_str().unwrap().split('\n').nth(at).unwrap().contains("owner"), "found by what its cut note said");
        for (id, head) in [("machines", "Web UI"), ("voice", "Ring"), ("about", "Import from 0.14"), ("general", "Git")] {
            assert!(!words(id).lines().any(|l| l == head) && aka(id).lines().any(|l| l == head), "a folded page is found by its old name, as a page, not as a setting: {id}");
        }
        let heading = |r: &Value| s(r, "note").is_empty() && r["buttons"].as_array().map_or(true, Vec::is_empty) && r["fields"].as_array().map_or(true, Vec::is_empty);
        for (id, _) in PAGES { for r in rows_of(&st(&[]), &json!({}), &json!({}), id).iter().filter(|r| heading(r) && !s(r, "label").is_empty()) { assert!(!words(id).lines().any(|l| l == s(r, "label")), "{id}: {}", s(r, "label")); } }
    }
    #[test] fn the_tool_servers_have_a_heading_of_their_own_only_when_there_is_a_page_of_them() {
        let n = |info: Value| page_rows(&st(&[]), "agents", info).iter().filter(|r| r["label"] == "MCP servers").map(|r| s(r, "kind").to_string()).collect::<Vec<_>>();
        assert_eq!(n(json!({"mcp": "{\"servers\":[]}"})), ["", "head"], "a heading, then the bar of buttons");
        assert_eq!(n(json!({})).len(), 1, "a hub that serves none says so in one row");
    }
    #[test] fn ordering_hides_its_estimates_when_off() {
        let on = page_rows(&st(&[]), "ordering", json!({})); assert_eq!(by(&on, "Price estimates")["buttons"][0]["on"], true);
        let off = page_rows(&st(&[("order.enabled", "off")]), "ordering", json!({}));
        let est = by(&off, "Price estimates");
        assert!(est["buttons"].as_array().unwrap().is_empty() && est["note"] == "Requires Ordering.");
        // telemetry off: no estimate goes out, so the row is shown off with no switch, whatever order.estimates says
        let tel = page_rows(&st(&[("telemetry.share", "off"), ("order.estimates", "on")]), "ordering", json!({}));
        let est = by(&tel, "Price estimates");
        assert!(est["buttons"].as_array().unwrap().is_empty() && est["note"] == "Off while telemetry is off.");
    }
    #[test] fn network_says_what_the_hub_reports_about_tailscale() {
        // Network is a section of About and updates now (the old id opens it): its rows after the heading, the Tailscale row first
        let net_at = |r: &[Value]| r.iter().position(|x| x["label"] == "Network" && x["fold"] == true).expect("the Network fold") + 1;
        let r = page_rows(&st(&[]), "network", json!({"tailscale": "off", "listen": "127.0.0.1:3787", "update": "package"})); let n = net_at(&r[..]);
        assert_eq!(r[n]["label"], "Tailscale: off"); assert_eq!(r[n]["note"], "Listening on 127.0.0.1:3787 only: started with --no-tailscale.");
        assert_eq!(r[n + 1]["note"], PAIR_ELSEWHERE); assert_eq!((r[n + 1]["buttons"][0]["action"].as_str(), r[n + 1]["buttons"][0]["value"].as_str()), (Some("settings-page"), Some("devices")), "it opens Devices");
        let r = page_rows(&st(&[("update.channel", "nightly")]), "network", json!({"tailscale": "reachable", "tailnet": "m.t.ts.net", "pair": "backplane://x"})); let n = net_at(&r[..]);
        assert_eq!(r[n]["label"], "Tailscale: m.t.ts.net"); assert_eq!(r[n + 1]["note"], "backplane://x");
        let ch = by(&r, "Update channel"); assert_eq!((ch["buttons"][1]["on"].as_bool(), ch["buttons"][2]["on"].as_bool()), (Some(false), Some(true)));
    }
    #[test] fn the_zone_says_where_it_comes_from_and_a_bad_name_is_not_sent() {
        let r = page_rows(&st(&[("tz.machine", "Europe/Helsinki")]), "timezone", json!({}));
        assert_eq!(by(&r, "Time zone")["note"], "Automatic: following this machine's time zone", "on Notifications now: the old id opens it");
        assert!(s(&by(&r, "Time zone")["select"], "currentLabel").starts_with("Europe/Helsinki ("), "the control itself names the zone and its offset");
        assert!(r.iter().all(|x| x["label"] != "Automatic"), "automatic: said in the zone's note, no row of its own with nothing to press");
        let set_by_hand = page_rows(&st(&[("tz.machine", "Europe/Helsinki"), ("person.tz", "Asia/Tokyo")]), "notifications", json!({}));
        assert_eq!(by(&set_by_hand, "Automatic")["buttons"][0]["action"], "tz-auto", "set by hand: a row goes back to automatic");
        assert!(!s(by(&set_by_hand, "Time zone"), "note").contains('\n'));
        let bad = act("h", &json!({"rid": 1, "drafts": {"@f.tzname": "Not a zone!"}}), "tz-set", "").unwrap(); assert!(bad.cmds.is_empty() && bad.patch["drafts"]["@tz.err"] == "bad");
        let ok = act("h", &json!({"rid": 1, "drafts": {"@f.tzname": "Europe/Helsinki"}}), "tz-set", "").unwrap();
        assert_eq!(ok.cmds[0]["text"], json!(r#"{"id":1,"m":"zone.set","p":{"zone":"Europe/Helsinki"}}"#));
        let direct = act("h", &json!({"rid": 3}), "tz-set", "America/New_York").unwrap();
        assert_eq!(direct.cmds[0]["text"], json!(r#"{"id":3,"m":"zone.set","p":{"zone":"America/New_York"}}"#));
        let direct_bad = act("h", &json!({"rid": 4}), "tz-set", "Not a zone!").unwrap();
        assert!(direct_bad.cmds.is_empty() && direct_bad.patch["drafts"]["@tz.err"] == "bad");
        assert_eq!(act("h", &json!({"rid": 2}), "tz-auto", "").unwrap().cmds[0]["text"], json!(r#"{"id":2,"m":"zone.set","p":{"zone":"auto"}}"#));
        let sel = &by(&set_by_hand, "Time zone")["select"];
        assert_eq!(sel["action"], "tz-set");
        assert_eq!(sel["current"], "Asia/Tokyo");
        assert!(sel["currentLabel"].as_str().unwrap().starts_with("Asia/Tokyo (UTC+09:00)"));
        let opts = sel["options"].as_array().unwrap();
        assert!(opts.len() > 400);
        assert!(opts.iter().any(|o| o["value"] == "America/New_York" && o["label"].as_str().unwrap().starts_with("America/New_York (UTC-")));
    }
    #[test] fn the_time_zone_sits_under_the_quiet_hours_and_a_refused_value_reads_as_an_error() {
        let labels = |r: &[Value]| r.iter().map(|x| s(x, "label").to_string()).collect::<Vec<_>>();
        let on = labels(&rows_of(&st(&[]), &json!({}), &json!({}), "notifications"));
        let q = on.iter().position(|l| l == "Quiet from and until").unwrap(); assert_eq!(on[q + 1], "Time zone", "{on:?}");
        let off = labels(&rows_of(&st(&[("notify.quiet", "off")]), &json!({}), &json!({}), "notifications"));
        let q = off.iter().position(|l| l == "Quiet hours").unwrap(); assert_eq!(off[q + 1], "Time zone", "quiet hours off: under their switch, {off:?}");
        assert!(notifications(&st(&[]), &json!({}), &json!({})).iter().all(|x| x["label"] != "Time zone"), "the phones' page is as it was");
        // the errors: the quiet times, the zone name, the webhook's address
        let bad = json!({"drafts": {"@quiet.err": "25:00\u{1f}", "@tz.err": "bad", "@hook.err": "bad"}});
        let r = rows_of(&st(&[]), &bad, &json!({}), "notifications");
        assert_eq!(by(&r, "Quiet from and until")["tone"], "bad"); assert_eq!(by(&r, "Address")["tone"], "bad");
        assert_eq!(r.iter().find(|x| s(x, "note").starts_with("That is not a time zone name")).unwrap()["tone"], "bad");
        let fine = rows_of(&st(&[]), &json!({}), &json!({}), "notifications");
        assert!(fine.iter().all(|x| x["tone"].is_null()), "nothing refused: no row says so");
    }
    #[test] fn privacy_reads_the_choice_and_resets_with_the_next_number() {
        let r = page_rows(&st(&[("telemetry.share", "off"), ("telemetry.reset", "3")]), "privacy", json!({"telemetry.id": "abc"}));
        let row = by(&r, "Share anonymous usage");
        let b = row["buttons"].as_array().unwrap();
        assert_eq!((b[0]["on"].as_bool(), b[1]["on"].as_bool()), (Some(false), Some(true)));
        assert_eq!(b[0]["action"], "telemetry-on");
        let o = act("h", &json!({"rid": 7}), "telemetry-on", b[0]["value"].as_str().unwrap()).unwrap();
        let sent: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap();
        let sup = by(&r, "Privacy & support")["buttons"].as_array().unwrap();
        assert_eq!((sent["m"].as_str(), sent["p"]["value"].as_str(), sent["p"]["expected"].as_str()), (Some("telemetry.choice"), Some("on"), b[0]["value"].as_str())); assert_eq!(sup[0]["value"], "telemetry.reset=4");
        assert!(!row["note"].as_str().unwrap().contains("ID:"), "no id while off");
    }
    #[test] fn the_update_line_says_what_the_hub_is_doing() {
        let r = |s: &str| update_row("0.15.0", s);
        assert_eq!(r("")["label"], "Hub: Backplane 0.15.0");
        assert_eq!(r("")["note"], "Updated by its package."); assert_eq!(r(r#"{"state":"package"}"#)["buttons"], json!([]), "nothing to press");
        assert_eq!(r(r#"{"state":"idle"}"#)["note"], "Up to date, checked hourly."); assert_eq!(r(r#"{"state":"idle"}"#)["buttons"][0]["action"], "update-check");
        assert_eq!(r(r#"{"state":"waiting","available":"v9"}"#)["buttons"][0]["action"], "update-now", "waiting on turns: Update now goes ahead"); assert!(r(r#"{"state":"idle"}"#)["buttons"].as_array().unwrap().iter().all(|b| b["action"] != "update-now"));
        assert_eq!(r(r#"{"state":"idle","note":"Updated to v0.16.0."}"#)["note"], "Updated to v0.16.0.");
        assert_eq!(r(r#"{"state":"waiting","available":"v0.16.0"}"#)["note"], "v0.16.0 installs when running turns finish.");
        assert_eq!(r(r#"{"state":"failed","note":"v0.16.0 failed its health check, so this build stayed."}"#)["buttons"][0]["label"], "Check now");
        assert_eq!(r(r#"{"state":"installing","available":"v0.16.0"}"#)["buttons"], json!([]), "nothing to press while it goes"); assert_eq!(r("not json")["note"], "Updated by its package.");
    }
    #[test] fn a_stored_nightly_lights_nightly() { assert_eq!((update_channel("nightly"), update_channel("beta"), update_channel("stable"), update_channel("x")), ("nightly", "beta", "stable", "stable")); }
    #[test] fn rules_and_the_board_are_listed_and_edited_from_settings() {
        let mut st = State::new();
        for e in [json!({"$":"SettingSet","key":"rule.r1","value":r#"{"id":"r1","text":"Never push to main","tool":"Bash","enforce":true,"word":"push","on":true,"at":2}"#,"at":2}),
            json!({"$":"SettingSet","key":"board.b1","value":r#"{"id":"b1","title":"Order the boards","status":"todo","due":"2026-12-01","at":3}"#,"at":3}),
            json!({"$":"SettingSet","key":"board.b2","value":r#"{"id":"b2","title":"Old","status":"dropped","at":1}"#,"at":3})] { assert!(st.apply(&e)); }
        let v = view(&st, &json!({"drafts": {"@settings.page": "rules"}}), &json!({}));
        let rows = v["rows"].as_array().unwrap();
        assert_eq!(by(rows, "Never push to main")["note"], "On · refuses Bash unless you say \"push\"");
        assert_eq!(by(rows, "Order the boards")["note"], "todo · due 2026-12-01");
        assert!(rows.iter().all(|r| r["label"] != "Old"), "a dropped item is not listed");
        let sent = |o: Out| o.cmds[0]["text"].as_str().unwrap().to_string();
        assert_eq!(sent(act("h", &json!({"rid": 3, "drafts": {"@f.rtext": " Ask first "}}), "rule-add", "").unwrap()), r#"{"id":3,"m":"rules.set","p":{"rule":{"text":"Ask first"}}}"#);
        assert!(act("h", &json!({"rid": 3, "drafts": {"@f.rtext": "  "}}), "rule-add", "").unwrap().cmds.is_empty(), "nothing typed, nothing sent");
        assert_eq!(sent(act("h", &json!({"rid": 4}), "rule-on", "r1=false").unwrap()), r#"{"id":4,"m":"rules.set","p":{"rule":{"id":"r1","on":false}}}"#);
        assert_eq!(sent(act("h", &json!({"rid": 5}), "board-done", "b1").unwrap()), r#"{"id":5,"m":"board.set","p":{"item":{"id":"b1","status":"done"}}}"#);
        assert_eq!(sent(act("h", &json!({"rid": 6}), "board-drop", "b1").unwrap()), r#"{"id":6,"m":"board.drop","p":{"id":"b1"}}"#);
    }
    #[test] fn check_now_asks_the_hub() { assert_eq!(act("h", &json!({"rid": 3}), "update-check", "").unwrap().cmds[0]["text"], json!(r#"{"id":3,"m":"update.check","p":{}}"#)); }
    #[test] fn agents_offers_the_hubs_models_with_default_first_and_the_current_lit() {
        let info = json!({"models": json!({"claude": ["fable", "opus"], "about": {"claude": {"cli": "", "labels": {"default": "Claude Code's own default", "opus": "Opus 5.5"}}}}).to_string()});
        let r = page_rows(&st(&[("agent.model", "opus")]), "agents", info);
        let m = r[3]["buttons"].as_array().unwrap().iter().map(|b| (b["label"].as_str().unwrap().to_string(), b["on"].as_bool().unwrap())).collect::<Vec<_>>();
        assert_eq!(m, [("default".to_string(), false), ("fable".to_string(), false), ("opus".to_string(), true)]);
        assert_eq!(r[3]["note"], "Opus 5.5"); assert_eq!(r[2]["buttons"][0]["on"], true, "claude is the default provider");
        let r = page_rows(&st(&[("agent.provider", "codex")]), "agents", json!({}));
        assert_eq!(r[2]["note"], "codex is not installed");
        let r = page_rows(&st(&[("agent.provider", "codex"), ("agent.model", "opus")]), "agents", json!({}));
        assert_eq!(r[3]["select"]["currentLabel"], "default", "mismatched agent.model sanitized on display: {}", r[3]);
        assert!(!r[3]["buttons"].as_array().unwrap().iter().any(|b| b["label"] == "opus"), "no bogus opus chip under codex");
    }
    #[test] fn settings_model_pickers_do_not_truncate_large_catalogs_and_expose_searchable_select() {
        let many: Vec<String> = (0..64).map(|i| format!("openrouter/model-{i:02}")).collect();
        let info = json!({"models": json!({
            "pi": many,
            "claude": many,
            "about": {
                "pi": {"cli": "pi 1.0", "labels": {"default": "Pi's configured default", "openrouter/model-42": "Model 42"}},
                "claude": {"cli": "claude 1.0", "labels": {"default": "Claude Code's own default"}}
            }
        }).to_string()});
        // 1. Settings > Agents > Model (was truncated at 12)
        let r = page_rows(&st(&[("agent.provider", "pi"), ("agent.model", "openrouter/model-42")]), "agents", info.clone());
        let m = by(&r, "Model");
        assert_eq!(m["buttons"].as_array().unwrap().len(), 65, "default + all 64 Pi models");
        assert_eq!(m["select"]["id"], "agent-model");
        assert_eq!(m["select"]["action"], "setting");
        assert_eq!(m["select"]["current"], "agent.model=openrouter/model-42");
        assert_eq!(m["select"]["currentLabel"], "openrouter/model-42");
        assert_eq!(m["select"]["placeholder"], "Search models");
        let opts = m["select"]["options"].as_array().unwrap();
        assert_eq!(opts.len(), 65);
        assert_eq!(opts[0]["value"], "agent.model=");
        assert_eq!(opts[0]["label"], "default");
        assert_eq!(opts[43]["value"], "agent.model=openrouter/model-42");
        assert_eq!(opts[43]["note"], "Model 42");
        // 2. Settings > Agents > Writing model (was truncated at 12)
        let w = by(&r, "Model for titles, branch names and commit messages");
        assert_eq!(w["buttons"].as_array().unwrap().len(), 65, "default + all 64 models in writing picker");
        assert_eq!(w["select"]["id"], "text-model");
        assert_eq!(w["select"]["options"].as_array().unwrap().len(), 65);
        // 3. Failover order > Add a model (was truncated at 16)
        let fb = page_rows(&st(&[("fallback.add.provider", "pi"), ("fallback.add.model", "openrouter/model-55")]), "accounts", info);
        let add = by(&fb, "Add a model");
        assert_eq!(add["buttons"].as_array().unwrap().len(), 65, "default + all 64 Pi models in failover picker");
        assert_eq!(add["select"]["id"], "fallback-add-model");
        assert_eq!(add["select"]["current"], "fallback.add.model=openrouter/model-55");
        assert_eq!(add["select"]["currentLabel"], "openrouter/model-55");
        assert_eq!(add["select"]["options"].as_array().unwrap().len(), 65);
        assert!(fb.iter().any(|row| row["label"] == "pi/openrouter/model-55" && row["buttons"].as_array().map_or(false, |b| !b.is_empty())),
            "55th model must remain selected and addable to failover chain");
    }

    #[test] fn the_boat_hub_rows_show_its_cost_and_warn_before_the_plan_runs_out() {
        use super::boat_hub_rows as rows;
        assert!(rows("", 0).is_empty()); assert!(rows("not json", 0).is_empty());
        let now = 1_794_350_000u64; let day = 86_400u64;
        let c = |left: f64, end: u64, measured: u64| serde_json::json!({"box":"bp-hub","type":"small","rate_hour":0.018,"multiplier":0.5,"used_hours":2.0,"used_dollars":0.04,
            "plan_hours":2777.8,"plan_hours_left":left,"period_end_s":end,"measured":measured}).to_string();
        let r = rows(&c(2418.0, now + 23 * day, now - 300), now);
        assert_eq!(r.len(), 1, "{r:?}"); assert_eq!(r[0]["label"], "Always-on hub: bp-hub (small)");
        let n = r[0]["note"].as_str().unwrap(); assert!(n.contains("$0.018 an hour") && n.contains("$12.96 a month") && n.contains("2,418 of 2,778 h left") && n.contains("5 min ago"), "{n}");
        // 23 days at half rate needs 276 h: 400 left is under twice that, 200 is under it
        let w = rows(&c(400.0, now + 23 * day, now), now); assert_eq!(w[1]["tone"], "warn", "{w:?}");
        let b = rows(&c(200.0, now + 23 * day, now), now); assert_eq!((b[1]["label"].as_str(), b[1]["tone"].as_str()), (Some("Hosting plan hours run out"), Some("bad")));
        // a tenth of the plan warns even near the end of the period
        assert_eq!(rows(&c(250.0, now + day, now), now)[1]["tone"], "warn");
        let s = rows(&c(2418.0, now + 23 * day, now - 2 * day), now); assert_eq!(s.last().unwrap()["label"], "Cloud VM cost not measured");
    }

    /// Every setting, action and field Settings had before its pages were regrouped (night n1128), frozen: a fresh hub's pages must still reach each one.
    const INVENTORY: &[&str] = &["board-add", "browser-start", "dev-star", "device-invite", "device-web-access", "freecad-install-ask", "freecad-path", "tscircuit-path", "hook-secret", "hook-url",
        "kicad-install-ask", "kicad-path", "machine-code", "machine-pair", "notify-quiet", "ob-replay", "open-url", "ring-op", "ring-search", "rule-add", "secret-save",
        "setting:agent.model", "setting:agent.provider", "setting:agent.thinking", "setting:fallback.chain", "setting:fallback.on", "setting:files.max.mb",
        "setting:git.auto_push", "setting:git.off_branch", "setting:kicad.ipc", "setting:mouse.2d", "setting:mouse.3d", "setting:mouse.invert", "setting:mouse.nav",
        "setting:notify.all", "setting:notify.needs", "setting:notify.quiet.urgent", "setting:notify.reminders", "setting:notify.settled",
        "setting:order.enabled", "setting:order.estimates", "setting:plan.routing", "setting:recall.bots", "setting:restart.continue", "setting:settle.done",
        "setting:settle.idle.minutes", "setting:settle.personal.minutes", "setting:sidebar.attention", "setting:sidebar.groups", "setting:sidebar.view",
        "setting:telemetry.reset", "setting:telemetry.share", "setting:text.model", "setting:text.provider", "setting:thread.env", "setting:ui.theme",
        "setting:eda.backend", "setting:update.channel", "setting:viewer.board3d", "setting:viewer.designMode", "setting:viewer.mech", "setting:voice.always",
        "setting:voice.cmd.auto", "setting:voice.cmd.cancel", "setting:voice.cmd.newline", "setting:voice.cmd.scratch", "setting:voice.cmd.send",
        "setting:voice.device", "setting:voice.engine", "setting:voice.eot", "setting:voice.eot.jev", "setting:voice.eot.threshold", "setting:voice.model",
        "solidcraft-path", "telemetry-on", "tz-set", "voice-jev-model", "voice-op", "voice-phrases", "voice-term"];
    const FIELDS: &[&str] = &["whurl", "whsec", "qfrom", "qto", "tzname", "kname", "kval", "vterm", "tskey", "vjevmodel", "vphrase", "ringq", "rtext", "btitle", "kpath",
        "fpath", "scpath", "bstart", "maddr", "mcode"];
    const OLD_PAGES: &[&str] = &["appearance", "threads", "notifications", "timezone", "agents", "writing", "keys", "mcp", "voice", "rules", "usage", "git", "cad", "browser",
        "mouse", "ordering", "devices", "machines", "network", "setup", "privacy", "about", "developer", "web", "ring", "import"];
    #[test] fn settings_inventory_is_all_still_reachable() {
        let (st, none) = (State::default(), json!({}));
        let mut keys: Vec<(String, &str)> = vec![];
        for (id, _) in PAGES {
            for r in rows_of(&st, &none, &none, id) {
                for b in r["buttons"].as_array().into_iter().flatten() {
                    let a = s(b, "action");
                    keys.push((if a == "setting" { format!("setting:{}", s(b, "value").split('=').next().unwrap_or("")) } else { a.to_string() }, id));
                }
                for f in r["fields"].as_array().into_iter().flatten() { keys.push((format!("field:{}", s(f, "name")), id)); }
                if let Some(sel) = r["select"].as_object() {
                    if let Some(a) = sel.get("action").and_then(Value::as_str).filter(|x| !x.is_empty()) { keys.push((a.to_string(), id)); }
                    if let Some(fid) = sel.get("id").and_then(Value::as_str).filter(|x| !x.is_empty()) { keys.push((format!("field:{fid}"), id)); }
                }
            }
        }
        let lost = "a setting was lost from Settings: put it back on a page (results/53-inventory.md of night n1128 lists where it was)";
        for k in INVENTORY { assert!(keys.iter().any(|(x, _)| x == k), "{k}: {lost}"); }
        for f in FIELDS { assert!(keys.iter().any(|(x, _)| *x == format!("field:{f}")), "field {f}: {lost}"); }
        for old in OLD_PAGES { assert!(PAGES.iter().any(|(id, _)| *id == canon(old)), "the old page id {old} opens no page: {lost}"); }
    }
    #[test] fn advanced_rows_come_last_and_keep_their_order() {
        let (st, none) = (State::default(), json!({}));
        let labels = |r: &[Value]| r.iter().map(|x| s(x, "label").to_string()).collect::<Vec<_>>();
        for (id, _) in PAGES {
            let r = rows_of(&st, &none, &none, id);
            if let Some(at) = r.iter().position(|x| x["adv"] == true) { assert!(r[at..].iter().all(|x| x["adv"] == true), "{id}: a row after Advanced is not under it: {:?}", labels(&r)); }
            // a heading under Advanced heads rows under Advanced, never nothing
            if let Some(last) = r.last() { assert!(!(last["adv"] == true && s(last, "note").is_empty() && last["buttons"] == json!([]) && last["fields"].is_null()), "{id}: ends on an empty Advanced heading"); }
        }
        let n = labels(&rows_of(&st, &none, &none, "notifications")); assert_eq!(&n[n.len() - 3..], ["Webhook", "Address", "Secret file"]);
        let g = rows_of(&st, &none, &none, "general");
        assert!(g.iter().any(|x| x["label"] == "Zoom direction" && x["adv"] == true));
        assert!(g.iter().any(|x| x["label"] == "Push commits to the remote automatically" && x["adv"] == true));
        assert!(g.iter().any(|x| x["label"] == "Hub default theme" && x["adv"].is_null()));
        let a = labels(&rows_of(&st, &none, &none, "about"));
        assert!(a[0].starts_with("Hub: Backplane ") && a[1] == "Update channel" && a.iter().position(|l| l == "Network").map(|i| a[i + 1].starts_with("Tailscale: ")) == Some(true), "{a:?}");
    }
    #[test] fn the_phones_voice_page_ends_with_the_advanced_rows_and_keeps_the_others_in_order() {
        let labels = |r: &[Value]| r.iter().map(|x| s(x, "label").to_string()).collect::<Vec<_>>();
        let p: crate::voice::page::Prefs = [("voice.e.kicad".to_string(), "KiCad = key cad".to_string())].into_iter().collect();
        let (plain, reply) = (crate::voice::page::rows(&p, &json!({}), "", ""), crate::voice::page::phone_rows(&p, &json!({})));
        assert_eq!(reply.len(), plain.len(), "the same rows");
        let at = reply.iter().position(|x| x["adv"] == true).expect("rows under Advanced");
        assert!(reply[at..].iter().all(|x| x["adv"] == true), "{:?}", labels(&reply));
        let adv = labels(&reply[at..]);
        assert_eq!(adv, ["Dictionary", "Learned fixes", "How eager", "End of turn: Jev (TypeSafe)", "Voice commands", "Send after silence"]);
        assert_eq!(labels(&reply[..at]), labels(&plain).into_iter().filter(|l| !adv.contains(l)).collect::<Vec<_>>(), "every other row keeps its order");
        assert_eq!(labels(&reply[..2]), ["Speech to text", "Local model"]);
        // the desktop's Voice page folds the same rows (after its Ring part)
        let desk = rows_of(&st(&[]), &json!({}), &json!({}), "voice");
        assert_eq!(desk.iter().filter(|x| x["adv"] == true).map(|x| s(x, "label").to_string()).collect::<Vec<_>>(), adv);
    }
    #[test] fn the_phones_notifications_and_machines_carry_the_same_marks() {
        let n = mark_adv("notifications", notifications(&st(&[]), &json!({}), &json!({})));
        assert_eq!((s(n.last().unwrap(), "label"), n.iter().filter(|x| x["adv"] == true).count()), ("iPhones that hear a push", 1), "none yet: rarely needed");
        let d = rows_of(&st(&[]), &json!({}), &json!({}), "notifications");
        assert_eq!(d.iter().filter(|x| x["adv"] == true).map(|x| s(x, "label")).collect::<Vec<_>>(), ["iPhones that hear a push", "Webhook", "Address", "Secret file"]);
        // Machines: renaming, removing and this machine staying on fold; a machine the person called "Rename a machine" does not, nor does the uberbot's row
        let linked = json!([{"id": "m1", "name": "Rename a machine", "url": "http://h.example:3787", "state": "paired"}]);
        let r = crate::net::machinespage::page(&crate::net::machinespage::Facts { d: &json!({"linked": linked}), info: &json!({"home.move": r#"{"state":"failed","note":"no room"}"#}), uber: true, home_at: "", stays_on: false, hidden: vec!["m1".into()], bot: "", tools: vec![] }, &|_| String::new());
        let m = mark_adv("machines", r.clone());
        let adv: Vec<&Value> = m.iter().filter(|x| x["adv"] == true).collect();
        assert_eq!(adv.iter().map(|x| s(x, "label")).collect::<Vec<_>>(), ["Rename a machine", "Remove Rename a machine", "This machine stays on"], "{m:?}");
        assert_eq!(adv[0]["buttons"][0]["action"], "machine-rename", "the rename, not the machine");
        assert!(m.iter().any(|x| x["label"] == "Rename a machine" && x["adv"].is_null() && x["machine"] == "m1") && m.iter().any(|x| x["label"] == "Uberbot" && x["adv"].is_null()) && m.iter().any(|x| x["label"] == "Uberbot move" && x["adv"].is_null()));
        assert_eq!(m.len(), r.len());
        // the other phone pages are as they were
        let plain: Vec<Value> = r.iter().filter(|x| x["adv"].is_null()).cloned().collect();
        for page in ["devices", "ring", "browser"] { assert_eq!(mark_adv(page, plain.clone()), plain, "{page}"); }
    }
    #[test] fn quiet_hours_save_with_one_box_edited() {
        // a box sent empty (the one the person did not touch) is the saved end, else the default's; both empty change nothing
        assert_eq!(quiet_save("", "23:00", ""), Ok(Some("23:00-07:00".into())), "only From");
        assert_eq!(quiet_save("21:30-06:00", "", "06:30"), Ok(Some("21:30-06:30".into())), "only Until, the saved From");
        assert_eq!(quiet_save("off", "23:00", ""), Ok(Some("23:00-07:00".into())), "off: the default's other end");
        assert_eq!(quiet_save("21:30-06:00", "", " "), Ok(None), "both empty: as it is");
        // a typed one still has to be right, and the two ends differ
        for (a, b) in [("25:00", ""), ("", "7:00"), ("07:00", ""), ("23:00", "23:00"), ("23:00", "x")] { assert!(quiet_save("", a, b).is_err(), "{a}-{b}"); }
        // the desktop: Save sends the boxes as they stand (the one not touched empty), and the page says whether the hub can take them
        let sess = |from: &str| json!({"open": {"settings": true}, "drafts": {"@settings.page": "notifications", "@f.qfrom": from}, "rid": 5});
        let note = |saved: &str, from: &str| {
            let mut s2 = sess(from); let o = act("h", &s2, "notify-quiet", "save").unwrap();
            let sent = o.cmds[0]["text"].as_str().unwrap().to_string(); assert!(sent.contains(&format!(r#""qfrom":"{from}""#)) && sent.contains(r#""qto":"""#), "{sent}");
            s2["drafts"]["@quiet.err"] = o.patch["drafts"]["@quiet.err"].clone();
            let rows = notifications(&st(&[("notify.quiet", saved)]), &s2, &json!({}));
            s(rows.iter().find(|r| r["label"] == "Quiet from and until").unwrap(), "note").to_string()
        };
        assert_eq!(note("", "23:00"), "", "only From edited: saved");
        assert_eq!(note("23:00-07:00", "23:00"), "", "and once the hub has it");
        assert_eq!(note("", "25:00"), "Use 24-hour HH:MM (start and end must differ).");
        assert_eq!(note("", "07:00"), "Use 24-hour HH:MM (start and end must differ).", "the same as the saved Until");
    }
    #[test] fn the_menu_says_other_names_each_page_is_found_by() {
        let v = view(&st(&[]), &json!({}), &json!({}));
        let aka = |page: &str| v["rows"].as_array().unwrap().iter().find(|r| r["buttons"][0]["value"] == page).unwrap()["aka"].as_str().unwrap().to_string();
        assert!(aka("about").lines().any(|l| l == "About and updates"), "{}", aka("about"));
        assert!(aka("notifications").lines().any(|l| l == "Time zone")); assert!(aka("agents").lines().any(|l| l == "Writing"));
        assert!(AKA.iter().all(|(id, _)| PAGES.iter().any(|(p, _)| p == id)), "every aka names a page");
    }
    #[test] fn a_changed_choice_is_marked_with_the_press_that_puts_it_back() {
        let chip_row = |cur: &str| row("Board 3D", "", chips(&["native", "kicad-cli"], cur, "viewer.board3d"));
        let mut r = vec![chip_row("kicad-cli")]; mark_changed(&mut r, &[chip_row("native")]);
        assert_eq!((r[0]["changed"].as_bool(), &r[0]["reset"]), (Some(true), &json!({"action": "setting", "value": "viewer.board3d=native"})));
        // the same choice as a fresh hub: nothing
        let mut r = vec![chip_row("native")]; mark_changed(&mut r, &[chip_row("native")]); assert!(r[0]["changed"].is_null() && r[0]["reset"].is_null());
        // values that carry more than the choice (a mouse input's whole scheme): changed, and no Reset that would put back the rest too
        let input = |lit: usize, scheme: &str| row("Left drag", "", ["Pan", "Rotate"].iter().enumerate().map(|(i, a)| btn(a, "setting", &format!("mouse.2d={scheme}{i}"), i == lit)).collect());
        let mut r = vec![input(1, "mine"), input(0, "mine")]; mark_changed(&mut r, &[input(0, "kicad"), input(0, "kicad")]);
        assert_eq!((r[0]["changed"].as_bool(), r[0]["reset"].is_null()), (Some(true), true)); assert!(r[1]["changed"].is_null(), "the second Left drag lights what a fresh hub does");
        // a row with a field, one that lights nothing, one a fresh hub does not have: nothing
        let typed = |v: &str| row_f("Time zone", "", vec![field("tzname", "", v)], vec![btn("Set", "tz-set", "", true)]);
        let mut r = vec![typed("Europe/Helsinki"), row("Price estimates", "", vec![]), chip_row("kicad-cli")];
        mark_changed(&mut r, &[typed(""), row("Price estimates", "", chips(&["on", "off"], "on", "order.estimates"))]);
        assert!(r.iter().all(|x| x["changed"].is_null()), "{r:?}");
    }
    #[test] fn the_cad_page_marks_only_what_was_changed_there() {
        let r = page_rows(&st(&[("viewer.mech", "backplane")]), "cad", json!({}));
        let marked: Vec<&str> = r.iter().filter(|x| x["changed"] == true).map(|x| s(x, "label")).collect();
        assert_eq!(marked, ["Mech tab"]);
        assert_eq!(by(&r, "Mech tab")["reset"], json!({"action": "setting", "value": "viewer.mech=solidcraft"}));
        assert!(page_rows(&st(&[]), "cad", json!({})).iter().all(|x| x["changed"].is_null()), "a fresh hub has changed nothing");
        // a mouse input changed: that row is marked; its Reset is the fresh press while nothing else differs (each value carries the whole
        // scheme), and none once two inputs are changed (a press would put the other back too; the preset row does that)
        let other = |r: &[Value], l: &str| by(r, l)["buttons"].as_array().unwrap().iter().find(|b| b["on"] != true).unwrap()["value"].as_str().unwrap().split_once('=').unwrap().1.to_string();
        let one = other(&page_rows(&st(&[]), "mouse", json!({})), "Left drag");
        let m = page_rows(&st(&[("mouse.2d", &one)]), "mouse", json!({}));
        let marked: Vec<&str> = m.iter().filter(|x| x["changed"] == true).map(|x| s(x, "label")).collect();
        assert_eq!(marked, ["Left drag"], "{one}"); assert_eq!(by(&m, "Left drag")["reset"]["value"], by(&page_rows(&st(&[]), "mouse", json!({})), "Left drag")["buttons"].as_array().unwrap().iter().find(|b| b["on"] == true).unwrap()["value"]);
        let two = other(&m, "Right drag");
        let m = page_rows(&st(&[("mouse.2d", &two)]), "mouse", json!({}));
        let marked: Vec<&str> = m.iter().filter(|x| x["changed"] == true).map(|x| s(x, "label")).collect();
        assert_eq!(marked, ["Left drag", "Right drag"], "{two}"); assert!(m.iter().filter(|x| x["changed"] == true).all(|x| x["reset"].is_null()));
    }
    #[test] fn switches_say_on_and_off_and_the_hubs_theme_says_dark_and_light() {
        let words = |r: &Value| r["buttons"].as_array().unwrap().iter().map(|b| s(b, "label").to_string()).collect::<Vec<_>>();
        let n = page_rows(&st(&[]), "notifications", json!({}));
        for l in ["Needs me", "Everything", "Quiet hours", "Urgent asks come through"] { assert_eq!(words(by(&n, l)), ["On", "Off"], "{l}"); }
        assert_eq!(by(&n, "Quiet hours")["buttons"][1]["value"], "off", "the values stay");
        let q = by(&n, "Quiet from and until"); assert_eq!((q["fields"][0]["hint"].as_str(), q["fields"][1]["hint"].as_str()), (Some("From, 22:00"), Some("Until, 07:00")));
        assert_eq!((q["fields"][0]["w"].as_u64(), q["fields"][1]["w"].as_u64()), (Some(6), Some(6)), "two short boxes: one line on the desktop");
        let c = page_rows(&st(&[]), "cad", json!({}));
        assert_eq!(words(by(&c, "KiCad over its API")), ["On", "Off"]); assert_eq!(by(&c, "KiCad over its API")["buttons"][0]["value"], "kicad.ipc=on");
        let t = page_rows(&st(&[]), "threads", json!({}));
        assert_eq!(words(by(&t, "Continue after a restart")), ["On", "Off"]);
        let acc = page_rows(&st(&[]), "accounts", json!({})); assert_eq!(words(by(&acc, "Failover order")), ["On", "Off"]);
        let a = page_rows(&st(&[]), "agents", json!({}));
        let th = by(&page_rows(&st(&[("ui.theme", "light")]), "appearance", json!({})), "Hub default theme").clone();
        assert_eq!(words(&th), ["Dark", "Light"]); assert_eq!((th["buttons"][1]["value"].as_str(), th["buttons"][1]["on"].as_bool()), (Some("ui.theme=light"), Some(true)));
        // the paragraphs that open a group are said to be so, and stay rows
        assert_eq!(by(&a, "Standing rules")["intro"], true); assert!(by(&n, "Phones")["intro"].is_null());
    }
    #[test] fn the_last_failover_row_says_why_it_cannot_be_added() {
        let info = json!({"models": r#"{"claude":["opus"],"codex":["gpt-6"]}"#});
        let last = |kv: &[(&str, &str)]| fallback(&st(kv), &info).last().cloned().unwrap();
        let r = last(&[]); assert_eq!((s(&r, "label"), s(&r, "note"), r["buttons"].as_array().unwrap().len()), ("codex", "Already in the order.", 0));
        let r = last(&[("fallback.chain", "claude")]); assert_eq!((s(&r, "note"), s(&r["buttons"][0], "label")), ("", "Add to the order"));
        let r = last(&[("fallback.add.model", "gpt-6"), ("fallback.chain", "claude")]); assert_eq!(s(&r, "note"), "", "{r}");
    }
    #[test] fn budgets_and_limits_master_toggle_defaults_on_and_toggles_off() {
        let rows = page_rows(&st(&[]), "accounts", json!({}));
        let r = by(&rows, "Budgets and limits");
        assert_eq!(r["buttons"][0]["label"], "On");
        assert_eq!(r["buttons"][0]["on"], true, "on by default for safe guardrails");
        assert_eq!(r["buttons"][0]["value"], "limits.budgets=on");
        assert_eq!(r["buttons"][1]["label"], "Off");
        assert_eq!(r["buttons"][1]["on"], false);
        assert_eq!(r["buttons"][1]["value"], "limits.budgets=off");
        let off_rows = page_rows(&st(&[("limits.budgets", "off")]), "accounts", json!({}));
        let r_off = by(&off_rows, "Budgets and limits");
        assert_eq!(r_off["buttons"][0]["on"], false);
        assert_eq!(r_off["buttons"][1]["on"], true);
    }
    #[test] fn task_budget_setting_defaults_off_and_validates_inputs() {
        let rows = page_rows(&st(&[]), "accounts", json!({}));
        let r = by(&rows, "Default per-task budget (USD)");
        assert_eq!(r["buttons"][1]["label"], "Off");
        assert_eq!(r["buttons"][1]["on"], true, "off by default");
        assert_eq!(r["fields"][0]["value"], "");
        // Save valid custom USD
        let ok = act("h", &json!({"rid": 1, "drafts": {"@f.tbudget": "$12.50"}}), "task-budget", "save").unwrap();
        assert_eq!(ok.cmds[0]["text"].as_str().unwrap().contains("\"value\":\"12.50\""), true, "{:?}", ok.cmds);
        // Reject negative input
        let bad = act("h", &json!({"rid": 1, "drafts": {"@f.tbudget": "-5"}}), "task-budget", "save").unwrap();
        assert!(bad.cmds.is_empty());
        assert!(!bad.patch["drafts"]["@tbudget.err"].as_str().unwrap_or("").is_empty());
        // Preset chip and Off chip
        let p = act("h", &json!({"rid": 1, "drafts": {}}), "task-budget", "10").unwrap();
        assert_eq!(p.cmds[0]["text"].as_str().unwrap().contains("\"value\":\"10\""), true);
        let off = act("h", &json!({"rid": 1, "drafts": {}}), "task-budget", "off").unwrap();
        assert_eq!(off.cmds[0]["text"].as_str().unwrap().contains("\"value\":\"\""), true);
    }
    #[test] fn quota_stop_settings_default_off_and_validate_inputs() {
        let rows = page_rows(&st(&[]), "accounts", json!({}));
        for label in ["Unattended 5-hour usage stop (%)", "Unattended weekly usage stop (%)"] {
            let r = by(&rows, label);
            assert_eq!(r["buttons"][1]["label"], "Off");
            assert_eq!(r["buttons"][1]["on"], true, "{label} off by default");
            assert_eq!(r["fields"][0]["value"], "");
        }
        // Save valid custom % on 5-hour
        let ok = act("h", &json!({"rid": 1, "drafts": {"@f.q5h": "80%"}}), "quota-stop-5h", "save").unwrap();
        assert_eq!(ok.cmds[0]["text"].as_str().unwrap().contains("\"value\":\"80\""), true, "{:?}", ok.cmds);
        // Reject >= 100 or negative
        let bad = act("h", &json!({"rid": 1, "drafts": {"@f.q5h": "100"}}), "quota-stop-5h", "save").unwrap();
        assert!(bad.cmds.is_empty());
        assert!(!bad.patch["drafts"]["@q5h.err"].as_str().unwrap_or("").is_empty());
        // Preset chip and Off chip on weekly
        let p = act("h", &json!({"rid": 1, "drafts": {}}), "quota-stop-weekly", "75").unwrap();
        assert_eq!(p.cmds[0]["text"].as_str().unwrap().contains("\"value\":\"75\""), true);
        let off = act("h", &json!({"rid": 1, "drafts": {}}), "quota-stop-weekly", "off").unwrap();
        assert_eq!(off.cmds[0]["text"].as_str().unwrap().contains("\"value\":\"\""), true);
    }
    #[test] fn semantic_goal_queries_match_menu_rows_or_pages() {
        let menu = view(&st(&[]), &json!({}), &json!({}));
        let rows = menu["rows"].as_array().unwrap();
        let matches_query = |q: &str| -> Vec<String> {
            let terms: Vec<String> = q.trim().to_lowercase().split_whitespace().map(str::to_string).collect();
            let mut hits = Vec::new();
            for r in rows {
                let page_id = s(r, "buttons");
                let _ = page_id;
                let id = r["buttons"][0]["value"].as_str().unwrap_or("");
                let page_ctx = format!("{} {}", s(r, "label"), s(r, "aka").replace('\n', " ")).to_lowercase();
                let words: Vec<&str> = r["words"].as_str().unwrap_or("").split('\n').collect();
                let notes: Vec<&str> = r["notes"].as_str().unwrap_or("").split('\n').collect();
                let alsos: Vec<&str> = r["also"].as_str().unwrap_or("").split('\n').collect();
                let mut row_hit = false;
                for (i, w) in words.iter().enumerate() {
                    if w.is_empty() { continue; }
                    let row_ctx = format!("{} {} {}", w, notes.get(i).copied().unwrap_or(""), alsos.get(i).copied().unwrap_or("")).to_lowercase();
                    let full_ctx = format!("{row_ctx} {page_ctx}");
                    if terms.iter().all(|t| full_ctx.contains(t)) && terms.iter().any(|t| row_ctx.contains(t)) {
                        hits.push(format!("{id}:{w}"));
                        row_hit = true;
                    }
                }
                if !row_hit && terms.iter().all(|t| page_ctx.contains(t)) {
                    hits.push(format!("{id}:<page>"));
                }
            }
            hits
        };
        for q in ["dark mode", "api key", "font size", "do not disturb", "sleep", "cad", "voice", "mic", "proxy", "theme dark", "quiet night", "kicad path", "budget", "spend limit", "cost cap", "max cost", "task budget", "quota", "usage reserve", "5-hour", "weekly limit", "unattended"] {
            let got = matches_query(q);
            assert!(!got.is_empty(), "expected semantic settings match for query {q:?}");
        }
        assert!(matches_query("spend limit").contains(&"accounts:Default per-task budget (USD)".to_string()));
        assert!(matches_query("cost cap").contains(&"accounts:Default per-task budget (USD)".to_string()));
        assert!(matches_query("5-hour").contains(&"accounts:Unattended 5-hour usage stop (%)".to_string()));
        assert!(matches_query("weekly reserve").contains(&"accounts:Unattended weekly usage stop (%)".to_string()));
        assert!(matches_query("tray").contains(&"general:Show tray icon".to_string()));
        assert!(matches_query("menu bar").contains(&"general:Show tray icon".to_string()));
    }

    #[test] fn appearance_includes_show_tray_icon_toggle_default_on() {
        let mut st = State::default();
        let rows = threads_core(&st);
        let tray = rows.iter().find(|r| r["label"] == "Show tray icon").expect("Show tray icon row");
        assert_eq!(tray["buttons"][0]["value"], "tray.enabled=on");
        assert_eq!(tray["buttons"][0]["on"], true);
        assert_eq!(tray["buttons"][1]["value"], "tray.enabled=off");
        assert_eq!(tray["buttons"][1]["on"], false);

        st.settings.insert("tray.enabled".into(), "off".into());
        let rows2 = threads_core(&st);
        let tray2 = rows2.iter().find(|r| r["label"] == "Show tray icon").expect("Show tray icon row");
        assert_eq!(tray2["buttons"][0]["on"], false);
        assert_eq!(tray2["buttons"][1]["on"], true);
    }

    #[test] fn fleet_update_start_scopes_to_machine_when_value_is_set() {
        let out_one = act("h1", &json!({"rid": 10}), "fleet-update-start", "p-cloud-1").expect("handled");
        assert_eq!(out_one.cmds.len(), 1);
        let msg_one: Value = serde_json::from_str(out_one.cmds[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(msg_one["m"], "fleet.update.start");
        assert_eq!(msg_one["p"], json!({"machines": ["p-cloud-1"]}));

        let out_all = act("h1", &json!({"rid": 11}), "fleet-update-start", "").expect("handled");
        assert_eq!(out_all.cmds.len(), 1);
        let msg_all: Value = serde_json::from_str(out_all.cmds[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(msg_all["m"], "fleet.update.start");
        assert_eq!(msg_all["p"], json!({}));
    }

    #[test] fn usage_cache_and_optimized_parity_and_invalidation() {
        // Verify state/mod.rs guardrail key literals stay in sync with agents::{quota,budget} constants
        assert_eq!(crate::agents::quota::FIVE_HOUR_KEY, "quota.stop.five_hour_pct");
        assert_eq!(crate::agents::quota::WEEKLY_KEY, "quota.stop.weekly_pct");
        assert_eq!(crate::agents::budget::DEFAULT_KEY, "task.budget.default_usd");

        let mut s = State::new();
        let today = crate::state::fam::day_of(crate::hub::now_ms() / 1000);
        for i in 0..12usize {
            let tid = format!("t{i:02}");
            s.apply(&json!({"$": "ThreadCreated", "id": tid, "project": "p1", "title": if i == 3 { "".to_string() } else { format!("Thread {i:02} with a very long title that exceeds forty-two characters easily") }, "at": 100 + i as u64}));
            s.apply(&json!({"$": "ProviderSet", "id": tid, "provider": if i % 2 == 0 { "claude" } else { "codex" }, "model": if i % 3 == 0 { "claude-opus-4-6" } else { "" }, "at": 100 + i as u64}));
            s.apply(&json!({"$": "SettingSet", "key": format!("tok.t.{tid}"), "value": format!("{}/{}/5000/1000/2000/0/{}/{}/{}", i + 1, 1000 * (i + 1), (i as u64 + 1) * 10_000_000, i + 1, i + 1), "at": 200}));
            if i % 3 == 1 {
                s.apply(&json!({"$": "SettingSet", "key": format!("tok.tm.{tid}"), "value": format!("claude|claude-sonnet-4-5\t{}/1000/2000/500/500/0/{}/{}/{}/0/0\ncodex|default\t1/500/0/0/200/0/1000000/1/1/0/0", i + 1, (i as u64 + 1) * 4_000_000, i + 1, i + 1), "at": 201}));
            }
            if i % 4 == 0 {
                s.apply(&json!({"$": "SettingSet", "key": format!("tok.td.{tid}"), "value": format!("{today}|2/4000/1000/500/500/0/5000000/2/2"), "at": 202}));
            }
            if i % 2 == 0 {
                s.apply(&json!({"$": "SettingSet", "key": format!("effort.{tid}"), "value": "high", "at": 203}));
            }
            if i % 5 == 0 {
                s.apply(&json!({"$": "SettingSet", "key": format!("speed.{tid}"), "value": "fast", "at": 204}));
            }
        }
        // Deleted thread must be excluded
        s.apply(&json!({"$": "ThreadDeleted", "id": "t11", "at": 210}));

        // Reference uncached calculation matching the original algorithm
        let ref_usage = |st: &State| -> Vec<Value> {
            use super::super::tokstats::{human, model_nice, money, num, usd};
            let ep = format!("{}{}", set(st, "tok.epoch", ""), set(st, "tok.recount", ""));
            let pre = if ep.is_empty() { "tok.".to_string() } else { format!("tok.{ep}.") };
            let mut per: std::collections::BTreeMap<String, [u64; 7]> = Default::default();
            let mut by_model: std::collections::BTreeMap<String, (u64, u64, u64, u64)> = Default::default();
            let mut threads_rank: Vec<(String, String, u64, u64, u64, u64)> = vec![];
            let mut today_tot = [0u64; 4];
            let parse_n = |v: &str| -> Vec<u64> { v.split('/').map(|x| x.parse().unwrap_or(0)).collect() };
            let mut add = |pv: &str, v: &str| {
                let n = parse_n(v);
                if n.first().copied().unwrap_or(0) == 0 { return }
                let a = per.entry(pv.to_string()).or_default();
                for (i, k) in [0usize, 1, 2, 3, 4, 6, 7].into_iter().enumerate() { a[i] += n.get(k).copied().unwrap_or(0); }
            };
            for (id, t) in st.threads.iter().filter(|(_, t)| !t.deleted) {
                let Some(v) = st.settings.get(&format!("{pre}t.{id}")) else { continue };
                let n = parse_n(v);
                let turns = n.first().copied().unwrap_or(0);
                if turns == 0 { continue }
                let tok: u64 = [1usize, 2, 3, 4].iter().map(|k| n.get(*k).copied().unwrap_or(0)).sum();
                let cost = n.get(6).copied().unwrap_or(0);
                let ct = n.get(7).copied().unwrap_or(0);
                let mix = super::super::tokstats::mix_lines(st.settings.get(&format!("{pre}tm.{id}")).map(String::as_str).unwrap_or(""));
                if mix.is_empty() {
                    add(&t.provider, v);
                    let mname = if t.model.is_empty() { if t.provider.is_empty() { "Unknown".into() } else { t.provider.clone() } } else { model_nice(&t.model).0 };
                    let e = by_model.entry(mname).or_default();
                    e.0 += turns; e.1 += tok; e.2 += cost; e.3 += ct;
                } else {
                    for (pv, mo, tv, _, _) in &mix {
                        add(pv, tv);
                        let mn = parse_n(tv);
                        let mturns = mn.first().copied().unwrap_or(0);
                        let mtok: u64 = [1usize, 2, 3, 4].iter().map(|k| mn.get(*k).copied().unwrap_or(0)).sum();
                        let mcost = mn.get(6).copied().unwrap_or(0);
                        let mct = mn.get(7).copied().unwrap_or(0);
                        let mname = if mo.is_empty() || mo == "default" { super::super::tokstats::agent_name(pv) } else { model_nice(mo).0 };
                        let e = by_model.entry(mname).or_default();
                        e.0 += mturns; e.1 += mtok; e.2 += mcost; e.3 += mct;
                    }
                }
                if let Some(td) = st.settings.get(&format!("{pre}td.{id}")) {
                    let mut it = td.splitn(3, '|');
                    if it.next() == Some(today.as_str()) {
                        let dn = parse_n(it.next().unwrap_or(""));
                        if dn.first().copied().unwrap_or(0) > 0 {
                            today_tot[0] += dn[0];
                            today_tot[1] += [1usize, 2, 3, 4].iter().map(|k| dn.get(*k).copied().unwrap_or(0)).sum::<u64>();
                            today_tot[2] += dn.get(6).copied().unwrap_or(0);
                            today_tot[3] += dn.get(7).copied().unwrap_or(0);
                        }
                    }
                }
                let mut tags = vec![];
                if !t.model.is_empty() { tags.push(model_nice(&t.model).0); } else if !t.provider.is_empty() { tags.push(t.provider.clone()); }
                let eff = set(st, &format!("effort.{id}"), "");
                if !eff.is_empty() { tags.push(eff.to_string()); }
                let spd = set(st, &format!("speed.{id}"), "");
                if !spd.is_empty() { tags.push(crate::agents::speed::label(spd).to_string()); }
                let title = if t.title.trim().is_empty() { id.clone() } else { t.title.trim().chars().take(42).collect() };
                threads_rank.push((title, tags.join("/"), turns, tok, cost, ct));
            }
            let line = |a: &[u64; 7]| format!("{} turn{} · input {} · cache read {} · cache write {} · output {} · {}", num(a[0]), if a[0] == 1 { "" } else { "s" }, num(a[1]), num(a[2]), num(a[3]), num(a[4]), if a[6] == 0 { "cost not reported".to_string() } else { usd(a[5]) });
            if per.is_empty() { return vec![row("Tokens and cost", "No turns counted yet.", vec![])] }
            let mut all = [0u64; 7]; for a in per.values() { for i in 0..7 { all[i] += a[i]; } }
            let total_tok = all[1] + all[2] + all[3] + all[4];
            let turns = |n: u64| format!("{} turn{}", num(n), if n == 1 { "" } else { "s" });
            let cost = |c: u64, ct: u64| if ct == 0 { "cost not reported".to_string() } else { money(c) };
            let share = |l: &str, note: String, c: u64, ct: u64, most: u64| { let mut r = row(l, &note, vec![]); if ct > 0 && most > 0 { r["meter"] = json!(c as f64 / most as f64); } r };
            let mut v: Vec<Value> = vec![];
            if today_tot[0] > 0 { v.push(row("Today", &format!("{} · {} tokens · {}", turns(today_tot[0]), human(today_tot[1]), cost(today_tot[2], today_tot[3])), vec![])); }
            v.push(row("All threads", &format!("{} · {} tokens · {}", turns(all[0]), human(total_tok), cost(all[5], all[6])), vec![]));
            if !by_model.is_empty() {
                let mut ms: Vec<(String, u64, u64, u64, u64)> = by_model.into_iter().map(|(m, (tr, tk, c, ct))| (m, tr, tk, c, ct)).collect();
                ms.sort_by(|a, b| b.3.cmp(&a.3).then(b.2.cmp(&a.2)).then(a.0.cmp(&b.0)));
                v.push(head("By model"));
                let most = ms.iter().take(5).filter(|m| m.4 > 0).map(|m| m.3).max().unwrap_or(0);
                for (m, tr, tk, c, ct) in ms.into_iter().take(5) { v.push(share(&m, format!("{} · {} · {}", turns(tr), human(tk), cost(c, ct)), c, ct, most)); }
            }
            if !threads_rank.is_empty() {
                threads_rank.sort_by(|a, b| b.4.cmp(&a.4).then(b.3.cmp(&a.3)).then(a.0.cmp(&b.0)));
                v.push(head("Top threads by spend"));
                let most = threads_rank.iter().take(5).filter(|t| t.5 > 0).map(|t| t.4).max().unwrap_or(0);
                for (title, meta, tr, tk, c, ct) in threads_rank.into_iter().take(5) {
                    let m = if meta.is_empty() { String::new() } else { format!("{meta} · ") };
                    v.push(share(&title, format!("{m}{} · {} · {}", turns(tr), human(tk), cost(c, ct)), c, ct, most));
                }
            }
            v.push(fold("Token breakdown", &format!("{} tokens", human(total_tok))));
            for (p, a) in &per { v.push(adv(row(if p.is_empty() { "Unknown provider" } else { p }, &line(a), vec![]))); }
            v.push(adv(row("Every provider", &line(&all), vec![])));
            v
        };

        let expected0 = ref_usage(&s);
        let got_miss = usage(&s);
        let got_hit = usage(&s);
        assert_eq!(got_miss, expected0, "optimized usage miss must match reference");
        assert_eq!(got_hit, expected0, "cached usage hit must match reference");

        // Non-usage settings must NOT bump settings_usage_rev
        let rev0 = s.settings_usage_rev;
        s.apply(&json!({"$": "SettingSet", "key": "ui.theme", "value": "dark", "at": 220}));
        s.apply(&json!({"$": "SettingSet", "key": "told.x.t00", "value": "1", "at": 221}));
        assert_eq!(s.settings_usage_rev, rev0, "unrelated settings must not invalidate usage cache");

        // Quota/budget/rename/tok mutations MUST invalidate and match reference
        s.apply(&json!({"$": "SettingSet", "key": crate::agents::quota::FIVE_HOUR_KEY, "value": "75", "at": 230}));
        assert_ne!(s.settings_usage_rev, rev0);
        assert_eq!(usage(&s), ref_usage(&s), "quota change must invalidate usage cache");

        let rev1 = s.settings_usage_rev;
        s.apply(&json!({"$": "ThreadRenamed", "id": "t10", "title": "Renamed Top Thread", "at": 231}));
        assert_ne!(s.settings_usage_rev, rev1);
        assert_eq!(usage(&s), ref_usage(&s), "thread rename must invalidate usage cache");
    }
}
