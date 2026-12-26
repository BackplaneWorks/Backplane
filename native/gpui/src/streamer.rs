//! Streamer mode: while it is on, what would identify the person or open their accounts is not drawn. Every string gpui lays out goes
//! through `Masker::edits` (the vendored gpui's text filter, `gpui::set_text_filter`); editable fields and the terminal use `same_width`,
//! which keeps each string's length so carets and cells stay where they are. The identifiers come from the hub (`privacy.ids`: account
//! emails, Google accounts, machine names, the hub's home and user) and from this computer (its home, user and host name); patterns catch
//! the rest (any email, home path, tailnet name, IP address, phone number, key-shaped token, a link's secret, a pairing code).
//! A pure function: the same identifiers and text give the same edits. On or off, and why, is decided here too (`Mode::on`).
use std::ops::Range;
use std::sync::{Arc, RwLock};

/// What one match becomes. Placeholders say what was there without any of it.
pub const EMAIL: &str = "•••@•••";
pub const HOME: &str = "~";
pub const MACHINE: &str = "machine";
pub const USER: &str = "user";
pub const HIDDEN: &str = "•••";
pub const IP: &str = "•.•.•.•";
pub const TAILNET: &str = "•••.ts.net";

/// A project's title and folder basename for Streamer Mode masking.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectId { pub title: String, pub folder: String }

/// The last directory name of a project root path (`/a/b/my-proj/` -> `my-proj`); empty for a drive root or blank.
pub fn folder_basename(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed.ends_with(':') { return String::new() }
    trimmed.rsplit(['/', '\\']).next().unwrap_or("").trim().to_string()
}

fn push_project(list: &mut Vec<ProjectId>, title: &str, folder: &str) {
    let (t, f) = (title.trim(), folder.trim());
    if t.is_empty() && f.is_empty() { return }
    if f.is_empty() && matches!(t.to_ascii_lowercase().as_str(), "scratch" | "chats" | "chats with no project") { return } // i18n-ok: sentinel names compared
    if !t.is_empty() {
        if let Some(existing) = list.iter_mut().find(|p| p.title.eq_ignore_ascii_case(t)) {
            if existing.folder.is_empty() && !f.is_empty() { existing.folder = f.to_string(); }
            if f.is_empty() || existing.folder.eq_ignore_ascii_case(f) { return }
        }
    }
    if list.iter().any(|p| p.title.eq_ignore_ascii_case(t) && p.folder.eq_ignore_ascii_case(f)) { return }
    list.push(ProjectId { title: t.to_string(), folder: f.to_string() });
}

fn push_unique_ci(list: &mut Vec<String>, s: &str) {
    let s = s.trim();
    if !s.is_empty() && !list.iter().any(|x| x.eq_ignore_ascii_case(s)) { list.push(s.to_string()); }
}

/// The person's own identifiers. `names`: machine and host names, the person's name (whole words, any case); `users`: login names
/// (whole words when 4+ characters, else only as `user@` and in home paths); `emails` are masked by the email pattern anyway and also
/// matched exactly (an address the pattern misses, a quoted one).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ids {
    pub emails: Vec<String>,
    pub names: Vec<String>,
    pub users: Vec<String>,
    pub homes: Vec<String>,
    /** account labels, in the hub's order: drawn "account N" */
    pub labels: Vec<String>,
    pub projects: Vec<ProjectId>,
    pub groups: Vec<String>,
} // i18n-ok: a doc word
impl Ids {
    /// The hub's `privacy.ids` answer.
    pub fn from_hub(v: &serde_json::Value) -> Ids {
        let l = |k: &str| v[k].as_array().into_iter().flatten().filter_map(|x| x.as_str()).map(str::to_string).collect::<Vec<_>>();
        let mut projects = vec![];
        for p in v["projects"].as_array().into_iter().flatten() {
            if let Some(s) = p.as_str() { push_project(&mut projects, s, ""); }
            else { push_project(&mut projects, p["title"].as_str().unwrap_or(""), p["folder"].as_str().unwrap_or("")); }
        }
        projects.sort_by(|a, b| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()).then(a.folder.to_ascii_lowercase().cmp(&b.folder.to_ascii_lowercase())));
        let mut groups = vec![];
        for g in l("groups") { push_unique_ci(&mut groups, &g); }
        groups.sort_by_key(|g| g.to_ascii_lowercase());
        Ids { emails: l("emails"), names: l("names"), users: l("users"), homes: l("homes"), labels: l("labels"), projects, groups }
    }
    /// Projects, groups, and thread combo account details from the hub's current screen payload (`self.data`).
    pub fn from_screen(data: &serde_json::Value) -> Ids {
        let mut ids = Ids::default();
        if !data.is_object() { return ids }
        let folder_of = |v: &serde_json::Value| {
            let r = v["root"].as_str().filter(|s| !s.is_empty()).or_else(|| v["folder"].as_str()).unwrap_or("");
            folder_basename(r)
        };
        for s in data["sections"].as_array().into_iter().flatten() {
            match s["kind"].as_str().unwrap_or("") {
                "projects" => {
                    for p in s["rows"].as_array().into_iter().flatten() {
                        push_project(&mut ids.projects, p["title"].as_str().unwrap_or(""), &folder_of(p));
                    }
                }
                "threads" => {
                    for t in s["rows"].as_array().into_iter().flatten() {
                        if t["chat"] != true {
                            push_project(&mut ids.projects, t["project"].as_str().unwrap_or(""), "");
                        }
                    }
                }
                _ => {}
            }
            if s["group"].as_str().is_some_and(|g| !g.is_empty()) || s["id"].as_str().is_some_and(|id| id.starts_with("group:")) {
                if let Some(t) = s["title"].as_str() { push_unique_ci(&mut ids.groups, t); }
            }
        }
        for p in data["projects"].as_array().into_iter().flatten() {
            push_project(&mut ids.projects, p["title"].as_str().unwrap_or(""), &folder_of(p));
        }
        for p in [&data["projectPage"]["project"], &data["thread"]["project"]] {
            if p.is_object() { push_project(&mut ids.projects, p["title"].as_str().unwrap_or(""), &folder_of(p)); }
        }
        for j in data["jump"].as_array().into_iter().flatten() {
            if j["kind"] == "project" {
                push_project(&mut ids.projects, j["label"].as_str().unwrap_or(""), "");
            }
        }
        for arr in [&data["groupsTo"], &data["projectPage"]["moveTo"]] {
            for g in arr.as_array().into_iter().flatten() {
                if let Some(l) = g["label"].as_str() { push_unique_ci(&mut ids.groups, l); }
            }
        }
        let combo = &data["thread"]["combo"];
        let combo_email = combo["email"].as_str().unwrap_or("").trim();
        if !combo_email.is_empty() { push_unique_ci(&mut ids.emails, combo_email); }
        let combo_acct = combo["account"].as_str().unwrap_or("").trim();
        if !combo_acct.is_empty() && !matches!(combo_acct.to_ascii_lowercase().as_str(), "default" | "account" | "default login" | "saved account") { // i18n-ok: generic account words compared
            if combo_acct.contains('@') {
                push_unique_ci(&mut ids.emails, combo_acct);
            } else if combo_email.split('@').next().map_or(true, |l| !l.eq_ignore_ascii_case(combo_acct)) {
                push_unique_ci(&mut ids.labels, combo_acct);
            }
        }
        ids.projects.sort_by(|a, b| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()).then(a.folder.to_ascii_lowercase().cmp(&b.folder.to_ascii_lowercase())));
        ids.groups.sort_by_key(|g| g.to_ascii_lowercase());
        ids
    }
    /// Account emails, names and labels from the client's `accounts` RPC snapshot.
    pub fn from_accounts(snap: &serde_json::Value) -> Ids {
        let mut ids = Ids::default();
        if !snap.is_object() { return ids }
        for p in snap["profiles"].as_array().into_iter().flatten() {
            if let Some(e) = p["identity"]["email"].as_str() { push_unique_ci(&mut ids.emails, e); }
            if let Some(e) = p["allowance"]["email"].as_str() { push_unique_ci(&mut ids.emails, e); }
            if let Some(n) = p["identity"]["name"].as_str() { push_unique_ci(&mut ids.names, n); }
            if let Some(l) = p["label"].as_str() { push_unique_ci(&mut ids.labels, l); }
        }
        for (_, d) in snap["default_login"].as_object().into_iter().flatten() {
            if let Some(e) = d["email"].as_str() { push_unique_ci(&mut ids.emails, e); }
            if let Some(n) = d["name"].as_str() { push_unique_ci(&mut ids.names, n); }
        }
        if let Some(e) = snap["default_allowance"]["email"].as_str() { push_unique_ci(&mut ids.emails, e); }
        if let Some(e) = snap["default_allowance_codex"]["email"].as_str() { push_unique_ci(&mut ids.emails, e); }
        ids
    }
    /// This computer's own: its home folder, login name and host name.
    pub fn local() -> Ids {
        let mut ids = Ids::default();
        if let Some(h) = crate::plat::user_home() { ids.homes.push(h.to_string_lossy().into_owned()); }
        for k in ["USER", "USERNAME", "LOGNAME"] { if let Ok(u) = std::env::var(k) { ids.users.push(u) } } // i18n-ok: environment names
        if let Some(h) = host_name() { ids.names.push(h) }
        ids
    }
    pub fn merge(&mut self, o: Ids) {
        for (a, b) in [(&mut self.emails, o.emails), (&mut self.names, o.names), (&mut self.users, o.users), (&mut self.homes, o.homes), (&mut self.labels, o.labels)] {
            for x in b { push_unique_ci(a, &x); }
        }
        for p in o.projects { push_project(&mut self.projects, &p.title, &p.folder); }
        self.projects.sort_by(|a, b| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()).then(a.folder.to_ascii_lowercase().cmp(&b.folder.to_ascii_lowercase())));
        for g in o.groups { push_unique_ci(&mut self.groups, &g); }
        self.groups.sort_by_key(|g| g.to_ascii_lowercase());
    }
}

#[cfg(unix)]
fn host_name() -> Option<String> {
    let mut b = [0u8; 256];
    // SAFETY: the buffer is ours and its length is passed.
    if unsafe { libc::gethostname(b.as_mut_ptr() as *mut libc::c_char, b.len()) } != 0 { return None }
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    let h = String::from_utf8_lossy(&b[..n]).into_owned();
    Some(h.split('.').next().unwrap_or("").to_string()).filter(|h| !h.is_empty() && h != "localhost")
}
#[cfg(windows)]
fn host_name() -> Option<String> { std::env::var("COMPUTERNAME").ok().filter(|h| !h.is_empty()) }

/// Common email local-parts that should not be masked as standalone words in ordinary text.
const GENERIC_LOCAL: &[&str] = &[
    "admin", "administrator", "root", "user", "info", "support", "help", "sales", "contact", "hello",
    "mail", "email", "team", "billing", "noreply", "no-reply", "postmaster", "webmaster", "hostmaster",
    "abuse", "security", "privacy", "accounts", "account", "service", "services", "office", "work",
    "home", "personal", "default", "claude", "codex", "build", "test", "demo", "guest", "member",
    "owner", "staff", "engineering", "design", "product", "hardware", "firmware", "software",
    "backplane", "system", "notifications", "alerts", "news", "updates", "feedback", "jobs",
    "careers", "press", "media", "legal", "finance", "orders", "order", "shop", "store", "github", "gitlab",
];

/// Common project/folder words that should still be masked in explicit project slots, but not in free prose.
const GENERIC_PROJECT: &[&str] = &[
    "backplane", "project", "projects", "group", "groups", "chats", "quick chats", "scratch", "default", // i18n-ok: generic filter words compared
    "untitled", "pinned", "recent", "quiet", "active", "archived", "settled", "running", "snoozed",
    "needs you", "all projects", "documents", "desktop", "downloads", "repos", "workspace", "work", // i18n-ok: generic filter words compared
    "code", "dev", "src", "home", "tmp", "temp", "test", "tests", "docs", "doc", "app", "web", "api",
    "lib", "bin", "out", "dist", "build", "hardware", "firmware", "software", "board", "boards", "mech",
    "extra", "mfg", "local", "share", "cache", "config", "settings", "main", "master", "personal",
    "private", "public", "shared", "common", "core", "notes", "tools", "scripts", "demo", "example",
    "examples", "sample", "samples", "template", "templates", "sandbox", "playground", "archive",
    "backup", "client", "clients", "server", "mobile", "android", "ios", "linux", "macos", "windows",
    "kicad", "solidcraft", "freecad", "altium", "claude", "codex", "user", "users", "admin", "root",
    "model", "models", "thread", "threads", "account", "accounts", "machine", "viewer", "files",
    "terminal", "browser", "plan", "review", "order",
];

/// Additional group words (beyond `GENERIC_PROJECT`) that should stay unmasked in free prose.
const GENERIC_GROUP_EXTRA: &[&str] = &[
    "other", "misc", "general", "office", "team", "internal", "external", "cloud", "infra", "ops",
];

/// The identifiers made ready for matching (lower case, too-short ones dropped).
#[derive(Debug, Clone, Default)]
pub struct Masker {
    pub counts: (usize, usize, usize),
    words: Vec<(String, &'static str)>,
    users: Vec<String>,
    homes: Vec<String>,
    /** (label, "account N"): exact case, whole words */
    labels: Vec<(String, String)>,
    /** (local_part, "account N"): lowercase, whole words, from email-shaped labels */
    ci_labels: Vec<(String, String)>,
    /** (lowercase title/folder/group, "Project N" / "Group N"): non-generic free-text matches */
    text_words: Vec<(String, String)>,
    /** exact lowercase project title or folder basename -> "Project N" */
    project_exact: std::collections::HashMap<String, String>,
    /** exact lowercase group name -> "Group N" */
    group_exact: std::collections::HashMap<String, String>,
} // i18n-ok: a doc word
impl Masker {
    pub fn new(ids: &Ids) -> Masker {
        let mut words: Vec<(String, &'static str)> = vec![];
        for e in &ids.emails {
            if e.contains('@') && e.len() >= 3 {
                words.push((e.to_ascii_lowercase(), EMAIL));
                if let Some((local, _)) = e.split_once('@') {
                    let local = local.trim().to_ascii_lowercase();
                    if local.chars().count() >= 4 && !GENERIC_LOCAL.contains(&local.as_str()) {
                        words.push((local, USER));
                    }
                }
            }
        }
        // a machine called by a common word ("desktop", "laptop") names nobody, and masking the word would garble ordinary text
        const GENERIC: &[&str] = &["desktop", "laptop", "server", "workstation", "computer", "home", "office", "mini", "macbook", "imac", "ubuntu", "debian", "fedora", "arch", "raspberrypi", "router", "nas", "localhost", "machine", "user"];
        for n in &ids.names { if n.chars().count() >= 3 && !GENERIC.contains(&n.trim().to_ascii_lowercase().as_str()) {
            // a machine's address or tailnet name is drawn as the patterns draw one, so the same thing always looks the same
            let with = if n.parse::<std::net::IpAddr>().is_ok() { IP } else if n.to_ascii_lowercase().ends_with(".ts.net") { TAILNET } else if n.trim().contains(' ') { HIDDEN } else { MACHINE };
            words.push((n.to_ascii_lowercase(), with)) } }
        let users: Vec<String> = ids.users.iter().filter(|u| !u.is_empty() && !matches!(u.as_str(), "root" | "user" | "admin")).map(|u| u.to_ascii_lowercase()).collect();
        for u in &users { if u.chars().count() >= 4 { words.push((u.clone(), USER)) } }
        // the longest first: "boat-hub" before "boat"
        words.sort_by(|a, b| b.0.len().cmp(&a.0.len())); words.dedup_by(|a, b| a.0 == b.0);
        let homes = ids.homes.iter().map(|h| h.trim_end_matches(['/', '\\']).to_string()).filter(|h| h.len() >= 3).collect();
        // an account's label is the person's own word for it ("Work", "alex-max"): exact case, whole words; a provider's name is no label to hide
        let mut labels = vec![];
        let mut ci_labels = vec![];
        for (i, l) in ids.labels.iter().enumerate() {
            if matches!(l.to_ascii_lowercase().as_str(), "claude" | "codex" | "default" | "default account") { continue } // i18n-ok: provider names compared
            let acct = crate::i18n::tf("gpui.streamer.account", &[("n", (i + 1).into())]);
            if l.contains('@') {
                if let Some((local, _)) = l.split_once('@') {
                    let local_low = local.trim().to_ascii_lowercase();
                    if local_low.chars().count() >= 4 && !GENERIC_LOCAL.contains(&local_low.as_str()) {
                        ci_labels.push((local_low, acct));
                    }
                }
            } else if l.chars().count() >= 3 {
                labels.push((l.clone(), acct));
            }
        }
        labels.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        labels.dedup_by(|a, b| a.0 == b.0);
        ci_labels.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        ci_labels.dedup_by(|a, b| a.0 == b.0);

        let mut projs = vec![];
        for p in &ids.projects { push_project(&mut projs, &p.title, &p.folder); }
        projs.sort_by(|a, b| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()).then(a.folder.to_ascii_lowercase().cmp(&b.folder.to_ascii_lowercase())));
        let mut groups = vec![];
        for g in &ids.groups { push_unique_ci(&mut groups, g); }
        groups.sort_by_key(|g| g.to_ascii_lowercase());

        let mut project_exact = std::collections::HashMap::new();
        let mut group_exact = std::collections::HashMap::new();
        let mut text_words: Vec<(String, String)> = vec![];
        for (i, p) in projs.iter().enumerate() {
            let placeholder = crate::i18n::tf("gpui.streamer.project", &[("n", (i + 1).into())]);
            for raw in [p.title.as_str(), p.folder.as_str()] {
                let key = raw.trim().to_ascii_lowercase();
                if key.is_empty() { continue }
                project_exact.entry(key.clone()).or_insert_with(|| placeholder.clone());
                if key.chars().count() >= 3 && !GENERIC_PROJECT.contains(&key.as_str()) {
                    if key.contains(' ') {
                        for sep in ["-", "_", "%20"] { text_words.push((key.replace(' ', sep), placeholder.clone())); }
                    }
                    text_words.push((key, placeholder.clone()));
                }
            }
        }
        for (i, g) in groups.iter().enumerate() {
            let placeholder = crate::i18n::tf("gpui.streamer.group", &[("n", (i + 1).into())]);
            let key = g.trim().to_ascii_lowercase();
            if key.is_empty() { continue }
            group_exact.entry(key.clone()).or_insert_with(|| placeholder.clone());
            if key.chars().count() >= 3 && !GENERIC_PROJECT.contains(&key.as_str()) && !GENERIC_GROUP_EXTRA.contains(&key.as_str()) {
                text_words.push((key, placeholder));
            }
        }
        text_words.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        text_words.dedup_by(|a, b| a.0 == b.0);

        Masker { counts: (ids.projects.len(), ids.labels.len(), ids.groups.len()), words, users, homes, labels, ci_labels, text_words, project_exact, group_exact }
    }

    /// Every part of `s` to hide, with what is drawn instead: sorted, not overlapping, each on character boundaries.
    pub fn edits(&self, s: &str) -> Vec<(Range<usize>, String)> {
        if s.len() < 2 { return vec![] }
        let mut found: Vec<(Range<usize>, &str)> = vec![];
        let lower = s.to_ascii_lowercase(); // (the same byte offsets: only ASCII changes)
        for h in &self.homes { for (i, _) in s.match_indices(h.as_str()) { let e = i + h.len(); if e >= s.len() || !path_char(s.as_bytes()[e]) { found.push((i..e, HOME)) } } }
        home_paths(&lower, &mut found);
        emails(s, &mut found);
        tailnet(&lower, &mut found);
        for (l, with) in &self.ci_labels { for (i, _) in lower.match_indices(l.as_str()) { if word_at(&lower, i, l.len()) { found.push((i..i + l.len(), with.as_str())) } } }
        for (l, with) in &self.labels { for (i, _) in s.match_indices(l.as_str()) { if word_at(s, i, l.len()) { found.push((i..i + l.len(), with.as_str())) } } }
        for (w, with) in &self.words { for (i, _) in lower.match_indices(w.as_str()) { if word_at(&lower, i, w.len()) { found.push((i..i + w.len(), *with)) } } }
        for (w, with) in &self.text_words { for (i, _) in lower.match_indices(w.as_str()) { if word_at(&lower, i, w.len()) { found.push((i..i + w.len(), with.as_str())) } } }
        for u in &self.users { for (i, _) in lower.match_indices(u.as_str()) {
            let end = i + u.len();
            if word_at(&lower, i, u.len()) && lower[end..].starts_with('@') { found.push((i..end, USER)) }
        } }
        ipv4(s, &mut found); ipv6(s, &mut found);
        keys(s, &mut found); url_secrets(&lower, &mut found); phones(s, &mut found); codes(&lower, s, &mut found); invites(s, &mut found); hex_secrets(s, &mut found);
        // The terminal and editable controls pre-mask values at fixed width.
        // The global text filter must not collapse their masks to three dots.
        found.retain(|(r, _)| !s[r.clone()].chars().all(|c| matches!(c, '*' | '•')));
        merge(found)
    }
    /// `s` as drawn.
    pub fn mask(&self, s: &str) -> String { apply(s, &self.edits(s)) }
    /// Explicit project slot (header, sidebar, palette, breadcrumb): masks even short or generic project names to `Project N`.
    pub fn mask_project(&self, s: &str) -> String {
        let key = s.trim().to_ascii_lowercase();
        if let Some(p) = self.project_exact.get(&key) { return p.clone() }
        self.mask(s)
    }
    /// Explicit group slot (sidebar group header, Move to group menu): masks even short or generic group names to `Group N`.
    pub fn mask_group(&self, s: &str) -> String {
        let key = s.trim().to_ascii_lowercase();
        if let Some(g) = self.group_exact.get(&key) { return g.clone() }
        self.mask(s)
    }
    /// Explicit project file name (detached KiCad window title): masks stem if it matches a project, preserving extension.
    pub fn mask_project_file(&self, filename: &str) -> String {
        if let Some((stem, ext)) = filename.rsplit_once('.') {
            let key = stem.trim().to_ascii_lowercase();
            if let Some(p) = self.project_exact.get(&key) {
                return format!("{p}.{ext}");
            }
        }
        self.mask_project(filename)
    }
    /// `s` with each hidden byte drawn as one `•`-like ASCII mark, so its length (and every caret and cell position) is kept:
    /// for editable text and the terminal's grid. `cells`: one mark per character instead of per byte (a terminal cell is a character).
    pub fn same_width(&self, s: &str, cells: bool) -> String {
        let mut out = String::with_capacity(s.len()); let mut at = 0;
        for (r, _) in self.edits(s) {
            out.push_str(&s[at..r.start]);
            let n = if cells { s[r.clone()].chars().count() } else { r.len() };
            out.extend(std::iter::repeat(if cells { '•' } else { '*' }).take(n)); at = r.end;
        }
        out.push_str(&s[at..]); out
    }
}

/// `s` with the edits made.
pub fn apply(s: &str, edits: &[(Range<usize>, String)]) -> String {
    let mut out = String::with_capacity(s.len()); let mut at = 0;
    for (r, with) in edits { out.push_str(&s[at..r.start]); out.push_str(with); at = r.end; }
    out.push_str(&s[at..]); out
}

/// Overlapping finds become one: the earliest start wins and the span grows to cover the others; its placeholder is the widest find's.
fn merge(mut f: Vec<(Range<usize>, &str)>) -> Vec<(Range<usize>, String)> {
    f.sort_by(|a, b| a.0.start.cmp(&b.0.start).then(b.0.end.cmp(&a.0.end)));
    let mut out: Vec<(Range<usize>, &str, usize)> = vec![];
    for (r, w) in f {
        if r.is_empty() { continue }
        match out.last_mut() {
            Some(last) if r.start < last.0.end => { if r.end > last.0.end { if r.len() > last.2 { last.1 = w; last.2 = r.len(); } last.0.end = r.end; } }
            _ => { let n = r.len(); out.push((r, w, n)) }
        }
    }
    out.into_iter().map(|(r, w, _)| (r, w.to_string())).collect()
}

fn is_word(c: u8) -> bool { c.is_ascii_alphanumeric() || c >= 0x80 }
/// Whether `n` bytes at `i` stand as a word of their own (no letter or digit just before or after; a `-` joins words: "boat-hub2").
fn word_at(s: &str, i: usize, n: usize) -> bool {
    let b = s.as_bytes();
    let before = i == 0 || !(is_word(b[i - 1]) || (b[i - 1] == b'-' && i >= 2 && is_word(b[i - 2])));
    let after = i + n >= b.len() || !(is_word(b[i + n]) || (b[i + n] == b'-' && i + n + 1 < b.len() && is_word(b[i + n + 1])));
    before && after && s.is_char_boundary(i) && s.is_char_boundary(i + n)
}
fn path_char(c: u8) -> bool { !(c.is_ascii_whitespace() || matches!(c, b'/' | b'\\' | b'"' | b'\'' | b'`' | b')' | b']' | b'>' | b'<' | b',' | b';' | b':' | b'*' | b'|')) }

/// `/home/NAME`, `/Users/NAME`, `X:\Users\NAME` (either slash): the folder of any user, drawn `~`.
fn home_paths<'a>(s: &str, out: &mut Vec<(Range<usize>, &'a str)>) {
    let b = s.as_bytes();
    for pre in ["/home/", "/users/", ":\\users\\", ":/users/", "\\\\users\\\\"] {
        for (i, _) in s.match_indices(pre) {
            let start = if pre.starts_with(':') { if i == 0 || !b[i - 1].is_ascii_alphabetic() { continue } i - 1 } else { i };
            let mut e = i + pre.len(); while e < b.len() && path_char(b[e]) { e += 1 }
            if e > i + pre.len() && s.is_char_boundary(e) { out.push((start..e, HOME)) }
        }
    }
}

fn local_char(c: u8) -> bool { c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'%' | b'+' | b'-') }
fn domain_char(c: u8) -> bool { c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-') }
/// name@domain.tld (the domain has a dot and ends in two letters or more); `git@` is a protocol, not a person.
fn emails<'a>(s: &str, out: &mut Vec<(Range<usize>, &'a str)>) {
    let b = s.as_bytes();
    for (at, _) in s.match_indices('@') {
        let mut l = at; while l > 0 && local_char(b[l - 1]) { l -= 1 }
        while l < at && b[l] == b'.' { l += 1 }
        let mut r = at + 1; while r < b.len() && domain_char(b[r]) { r += 1 }
        while r > at + 1 && matches!(b[r - 1], b'.' | b'-') { r -= 1 }
        if l == at || r == at + 1 { continue }
        let dom = &s[at + 1..r];
        let Some(dot) = dom.rfind('.') else { continue };
        let tld = &dom[dot + 1..];
        if tld.len() < 2 || !tld.bytes().all(|c| c.is_ascii_alphabetic()) || dot == 0 { continue }
        if &s[l..at] == "git" { continue }
        out.push((l..r, EMAIL));
    }
}
/// Any `NAME.TAILNET.ts.net` (the tailnet's name identifies its owner).
fn tailnet<'a>(lower: &str, out: &mut Vec<(Range<usize>, &'a str)>) {
    let b = lower.as_bytes();
    for (i, _) in lower.match_indices(".ts.net") {
        let end = i + 7; if end < b.len() && domain_char(b[end]) && b[end] != b'.' { continue }
        let mut l = i; while l > 0 && domain_char(b[l - 1]) { l -= 1 }
        if l < i { out.push((l..end, TAILNET)) }
    }
}
fn digits_at(b: &[u8], i: usize) -> usize { b[i..].iter().take_while(|c| c.is_ascii_digit()).count() }
/// A.B.C.D (each 0-255, not inside a longer dotted number), with a `:port` after it; loopback and 0.0.0.0 stay (they name nothing).
fn ipv4<'a>(s: &str, out: &mut Vec<(Range<usize>, &'a str)>) {
    let b = s.as_bytes(); let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() || (i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'.')) { i += 1; continue }
        let (start, mut j, mut parts, mut ok) = (i, i, 0, true);
        while parts < 4 {
            let n = digits_at(b, j);
            if n == 0 || n > 3 || s[j..j + n].parse::<u32>().map_or(true, |v| v > 255) { ok = false; break }
            j += n; parts += 1;
            if parts < 4 { if j < b.len() && b[j] == b'.' { j += 1 } else { ok = false; break } }
        }
        if ok && (j >= b.len() || !(b[j].is_ascii_alphanumeric() || (b[j] == b'.' && j + 1 < b.len() && b[j + 1].is_ascii_digit()))) {
            let ip = &s[start..j];
            let context = s[..start].trim_end_matches([' ', '\t', '\x60', '*']);
            let prior = context.rsplit(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default();
            let version = ["version", "ver", "kicad", "release", "build"].iter().any(|v| prior.eq_ignore_ascii_case(v))
                || s[j..].strip_prefix('-').is_some_and(|rest| rest.starts_with("bp.") || rest.starts_with("rc.") || rest.starts_with("beta.") || rest.starts_with("alpha."));
            let subnet = ip.parse::<std::net::Ipv4Addr>().is_ok_and(|addr| {
                let bits = u32::from(addr);
                bits.leading_ones() >= 8 && bits.leading_ones() + bits.trailing_zeros() == 32
            });
            if !version && !subnet && !ip.starts_with("127.") && !ip.starts_with("0.") {
                let mut e = j; if e + 1 < b.len() && b[e] == b':' && b[e + 1].is_ascii_digit() { e += 1 + digits_at(b, e + 1) }
                out.push((start..e, IP));
            }
            i = j;
        } else { i = j.max(i + 1) }
    }
}
/// Parse compressed and full IPv6, excluding loopback and the unspecified address.
fn ipv6<'a>(s: &str, out: &mut Vec<(Range<usize>, &'a str)>) {
    let b = s.as_bytes(); let mut i = 0;
    while i < b.len() {
        if !(b[i].is_ascii_hexdigit() || b[i] == b':') || (i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b':')) { i += 1; continue }
        let mut j = i; while j < b.len() && (b[j].is_ascii_hexdigit() || b[j] == b':') { j += 1 }
        let t = &s[i..j];
        let after_ok = j >= b.len() || !(b[j].is_ascii_alphanumeric() || b[j] == b'_');
        if after_ok && t.contains(':') && t != "::1" && t != "::" && t.parse::<std::net::Ipv6Addr>().is_ok() {
            out.push((i..j, IP));
        }
        i = j.max(i + 1);
    }
}
/// Tokens shaped like a provider's key (and what follows `Bearer `).
fn keys<'a>(s: &str, out: &mut Vec<(Range<usize>, &'a str)>) {
    static CREDENTIAL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(||
        /* i18n-ok: credential detection pattern */ regex::Regex::new(r#"(?i)(?:\b(?:bearer|authorization:[ \t]*basic)[ \t]+|\b(?:[\w-]*[_-])?(?:api[_-]?key|access[_-]?token|refresh[_-]?token|token|secret|password|passwd|signature|session[_-]?id|client[_-]?secret|otp)["']?[ \t]*[:=][ \t]*["']?)([^\s"'\x60,;&<>)\]}]+)|\b(?:https?|ssh|ftp)://([^/\s?#]+)@|\b((?:sk-(?:proj-|ant-)?|gh[pousr]_|github_pat_|xox[baprs]-|glpat-|hf_|tskey-|AIza|AKIA|ASIA|npm_|pypi-|eyJ)[a-z0-9_.+/=-]{10,})"#).expect("credential pattern"));
    for captures in CREDENTIAL.captures_iter(s) {
        if let Some(value) = captures.iter().skip(1).flatten().next() {
            let prefix = s[captures.get(0).unwrap().start()..value.start()].trim_end();
            let key = prefix.trim_end_matches([':', '=']).trim_end();
            // Unquoted type annotations and boolean assignments are common in snippets.
            if matches!(key, "token" | "secret" | "password" | "signature")
                && (matches!(value.as_str(), "true" | "false" | "null" | "None" | "undefined" | "String" | "string" | "bool" | "boolean" | "number")
                    || value.as_str().starts_with("fn(")
                    || (value.as_str().ends_with('(') && s[value.end()..].starts_with(')'))
                    || ["cfg.", "config.", "self.", "this."].iter().any(|p| value.as_str().starts_with(p))) { continue }
            out.push((value.range(), HIDDEN));
        }
    }
}
/// A machine invite `bp1:<url>:<peer>:<64 hex>` (`net/sign.rs::invite_make`; the url holds colons itself): the last two colon fields are hidden, `bp1:<url>:` stays.
fn invites<'a>(s: &str, out: &mut Vec<(Range<usize>, &'a str)>) {
    let b = s.as_bytes();
    for (i, _) in s.match_indices("bp1:") {
        if i > 0 && is_word(b[i - 1]) { continue }
        let mut e = i; while e < b.len() && !(b[e].is_ascii_whitespace() || matches!(b[e], b'"' | b'\'' | b'`' | b')' | b']' | b'>' | b'<' | b',')) { e += 1 }
        let cols: Vec<usize> = s[i + 4..e].match_indices(':').map(|(k, _)| i + 4 + k).collect();
        if cols.len() >= 2 && cols[cols.len() - 2] > i + 4 { out.push((cols[cols.len() - 2] + 1..e, HIDDEN)) }
    }
}
/// A bare hex secret of exactly 32, 48 or 64 characters (hub token, device token, peer secret), on its own; 40 (a git SHA) and short SHAs stay.
fn hex_secrets<'a>(s: &str, out: &mut Vec<(Range<usize>, &'a str)>) {
    let b = s.as_bytes(); let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_hexdigit() { i += 1; continue }
        let mut j = i; while j < b.len() && b[j].is_ascii_hexdigit() { j += 1 }
        let alone = (i == 0 || !(is_word(b[i - 1]) || b[i - 1] == b'_')) && (j >= b.len() || !(is_word(b[j]) || b[j] == b'_'));
        if alone && matches!(j - i, 32 | 48 | 64) { out.push((i..j, HIDDEN)) }
        i = j;
    }
}
/// A link's secret part: the value after `token=`, `invite=`, `code=`, `key=` ... in a query or a `#` fragment.
fn url_secrets<'a>(lower: &str, out: &mut Vec<(Range<usize>, &'a str)>) {
    const KEYS: [&str; 10] = ["token=", "invite=", "code=", "key=", "secret=", "auth=", "password=", "sig=", "access_token=", "otp="];
    let b = lower.as_bytes();
    for k in KEYS { for (i, _) in lower.match_indices(k) {
        if i == 0 || !matches!(b[i - 1], b'?' | b'&' | b'#' | b'_') { continue }
        let s0 = i + k.len(); let mut e = s0;
        while e < b.len() && !(b[e].is_ascii_whitespace() || matches!(b[e], b'&' | b'#' | b'"' | b'\'' | b')' | b'>' | b'<' | b'`')) { e += 1 }
        if e > s0 && lower.is_char_boundary(e) { out.push((s0..e, HIDDEN)) }
    } }
}
/// Phone numbers: `+` and 8 to 15 digits (spaces, dots, dashes and brackets between), or the North American `(555) 123-4567` / `555-123-4567`.
fn phones<'a>(s: &str, out: &mut Vec<(Range<usize>, &'a str)>) {
    let b = s.as_bytes(); let mut i = 0;
    while i < b.len() {
        let intl = b[i] == b'+' && i + 1 < b.len() && b[i + 1].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_alphanumeric());
        let nanp = (b[i] == b'(' || b[i].is_ascii_digit()) && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'.' | b'-' | b'/' | b':')));
        if !intl && !nanp { i += 1; continue }
        let mut j = if intl { i + 1 } else { i }; let (mut digits, mut last_digit) = (0, j);
        while j < b.len() && (b[j].is_ascii_digit() || matches!(b[j], b' ' | b'-' | b'.' | b'(' | b')')) {
            if b[j].is_ascii_digit() { digits += 1; last_digit = j + 1 }
            if b[j] == b' ' && j + 1 < b.len() && b[j + 1] == b' ' { break }
            j += 1;
        }
        let t = &s[i..last_digit];
        let ok = if intl { (8..=15).contains(&digits) } else { digits == 10 && (is_nanp(t)) };
        let after_ok = last_digit >= b.len() || !b[last_digit].is_ascii_alphanumeric();
        if ok && after_ok { out.push((i..last_digit, HIDDEN)); i = last_digit } else { i += 1 }
    }
}
fn is_nanp(t: &str) -> bool {
    let shape: String = t.chars().map(|c| if c.is_ascii_digit() { 'd' } else { c }).collect();
    matches!(shape.as_str(), "(ddd) ddd-dddd" | "(ddd)ddd-dddd" | "ddd-ddd-dddd" | "ddd.ddd.dddd")
}
/// A pairing or sign-in code: the word after "code" ("Short code K7QP2MXA", "Code: ABCD-EFGH"), letters and digits, 6 to 12 of them.
fn codes<'a>(lower: &str, s: &str, out: &mut Vec<(Range<usize>, &'a str)>) {
    let b = s.as_bytes();
    /* i18n-ok: match the machine invitation format */ for (at, _) in lower.match_indices(" · enter it with ") {
        let start = lower[..at].rfind('\n').map_or(0, |i| i + 1);
        if at > start && !s[start..at].contains(char::is_whitespace) { out.push((start..at, HIDDEN)); }
    }
    for (i, _) in lower.match_indices("code") {
        if i > 0 && is_word(b[i - 1]) { continue }
        let mut j = i + 4; if j < b.len() && b[j] == b':' { j += 1 }
        if j >= b.len() || b[j] != b' ' { continue } j += 1;
        let mut e = j; while e < b.len() && (b[e].is_ascii_uppercase() || b[e].is_ascii_digit() || b[e] == b'-') { e += 1 }
        let n = s[j..e].bytes().filter(|c| *c != b'-').count();
        if (6..=12).contains(&n) && (e >= b.len() || !is_word(b[e])) { out.push((j..e, HIDDEN)) }
    }
}

// ---- on or off ---------------------------------------------------------------------------------------------------------------------------

/// What the person chose on this device (local settings) and what the platform saw.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Mode { pub manual: bool, pub auto_share: bool, pub auto_apps: bool }
/// What the detector saw: a screen-cast session (portal / PipeWire), or a capture app by name.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Seen { pub share: bool, pub app: Option<String> }
impl Mode {
    /// On, and why (the indicator's words): the person's switch, a shared screen, or a recording app.
    pub fn on(&self, seen: &Seen) -> Option<String> {
        if self.manual { return Some(String::new()) }
        if self.auto_share && seen.share { return Some("screen shared".into()) }
        if self.auto_apps { if let Some(a) = &seen.app { return Some(a.clone()) } }
        None
    }
}

/// The masker in force (None: off). gpui's filter reads it for every string it lays out.
static ACTIVE: RwLock<Option<Arc<Masker>>> = RwLock::new(None);
pub fn active() -> Option<Arc<Masker>> { ACTIVE.read().ok().and_then(|g| g.clone()) }
pub fn is_on() -> bool { ACTIVE.read().map_or(false, |g| g.is_some()) }
/// Turn masking on with these identifiers, or off. gpui's text filter follows; the caller redraws every window.
pub fn set(m: Option<Masker>) {
    let m = m.map(Arc::new);
    if let Ok(mut g) = ACTIVE.write() { *g = m.clone() }
    gpui::set_text_filter(m.map(|m| Arc::new(move |s: &str| m.edits(s)) as gpui::TextFilter));
}
/// A string drawn through anything that is not a gpui text element (a window title): masked while on.
pub fn shown(s: &str) -> String { active().map_or_else(|| s.to_string(), |m| m.mask(s)) }
/// An explicit project slot (sidebar, header breadcrumb, command palette): masked to `Project N` while on.
pub fn project_shown(s: &str) -> String { active().map_or_else(|| s.to_string(), |m| m.mask_project(s)) }
/// An explicit group slot (sidebar group header, Move to group): masked to `Group N` while on.
pub fn group_shown(s: &str) -> String { active().map_or_else(|| s.to_string(), |m| m.mask_group(s)) }
/// An explicit project file name (detached KiCad window title): masked stem + extension while on.
pub fn project_file_shown(s: &str) -> String { active().map_or_else(|| s.to_string(), |m| m.mask_project_file(s)) }
/// Editable text and terminal rows: masked to the same length while on.
pub fn same_width(s: &str, cells: bool) -> Option<String> { active().map(|m| m.same_width(s, cells)).filter(|t| t != s) }

// ---- what the platform can see -------------------------------------------------------------------------------------------------------------

/// Watching for a screen being captured. What each platform can and cannot see is said in Settings (`what_auto_sees`).
pub mod detect {
    use super::Seen;
    /// Known recording and streaming programs, by process name (Linux `comm` is cut to 15 bytes), and the name the indicator shows.
    pub const APPS: &[(&str, &str)] = &[
        ("obs", "OBS"), ("obs-browser-pag", "OBS"), ("obs64.exe", "OBS"), ("obs32.exe", "OBS"), ("OBS", "OBS"), ("Streamlabs OBS.exe", "Streamlabs"), ("Streamlabs Desktop", "Streamlabs"), // i18n-ok: program names
        ("simplescreenrec", "SimpleScreenRecorder"), ("kazam", "Kazam"), ("vokoscreenNG", "vokoscreen"), ("peek", "Peek"), ("kooha", "Kooha"), ("gpu-screen-reco", "GPU Screen Recorder"), // i18n-ok: program names
        ("wf-recorder", "wf-recorder"), ("recordmydesktop", "recordMyDesktop"), ("byzanz-record", "Byzanz"), // i18n-ok: program names
        ("Loom", "Loom"), ("Loom.exe", "Loom"), ("ScreenFlow", "ScreenFlow"), ("CleanShot X", "CleanShot"), ("Kap", "Kap"), ("Ecamm Live", "Ecamm Live"), // i18n-ok: program names
        ("XSplit.Core.exe", "XSplit"), ("bdcam.exe", "Bandicam"), ("CamtasiaRecorder.exe", "Camtasia"), // i18n-ok: program names
    ];
    /// The indicator's name for a process name, if it is a known capture app.
    pub fn app_of(name: &str) -> Option<&'static str> { APPS.iter().find(|(p, _)| *p == name).map(|(_, n)| *n) }
    /// `ffmpeg -f x11grab …` / `-f gdigrab` / avfoundation screen input is a recording too.
    pub fn grabbing(cmdline: &str) -> bool { cmdline.contains("x11grab") || cmdline.contains("gdigrab") || cmdline.contains("kmsgrab") }

    /// From `pw-dump`'s JSON: a PipeWire video source that is no camera (no device behind it) and is being read now. That is what a
    /// portal screen cast (GNOME, KDE, wlroots, Hyprland) makes while OBS, a browser or a meeting app takes the screen.
    pub fn screencast_in(pw_dump: &str) -> bool {
        let Ok(serde_json::Value::Array(objs)) = serde_json::from_str::<serde_json::Value>(pw_dump) else { return false };
        objs.iter().any(|o| {
            let (info, props) = (&o["info"], &o["info"]["props"]);
            o["type"] == "PipeWire:Interface:Node" && props["media.class"] == "Video/Source" && info["state"] == "running"
                && props.get("device.id").is_none() && props.get("device.api").is_none() && !props["node.name"].as_str().map_or(false, |n| n.starts_with("v4l2_") || n.starts_with("libcamera"))
        })
    }

    /// One `pw-dump --monitor` kept open: it says each change of PipeWire's as it happens, so a whole `pw-dump` is read when a video source
    /// changed, not every few seconds (900 programs started an hour). It ends with this value.
    pub struct Monitor { child: std::process::Child, woke: async_channel::Receiver<()> }
    impl Monitor {
        /// None where there is no `pw-dump` (or not on Linux): the caller looks every time, as it would without a monitor.
        pub fn start() -> Option<Monitor> { if cfg!(target_os = "linux") { Self::of("pw-dump") } else { None } }
        fn of(program: &str) -> Option<Monitor> {
            use std::process::{Command, Stdio};
            let mut cmd = Command::new(program); cmd.arg("--monitor").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
            // it must not outlive a window that was killed: the system ends it with the thread that started it, which is the one that reads it
            #[cfg(target_os = "linux")] unsafe { use std::os::unix::process::CommandExt; cmd.pre_exec(|| { if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 { return Err(std::io::Error::last_os_error()) } Ok(()) }); }
            let (tx, woke) = async_channel::bounded(1); let (give, got) = std::sync::mpsc::channel();
            // ends, and with it the channel, when the program does
            let read = move || { let Ok(mut child) = cmd.spawn() else { return }; let Some(out) = child.stdout.take() else { return }; if give.send(child).is_err() { return }
                let mut lines = std::io::BufReader::new(out); let mut l = vec![];
                while { l.clear(); std::io::BufRead::read_until(&mut lines, b'\n', &mut l).is_ok_and(|n| n > 0) } { if names_video(&l) && tx.try_send(()).is_err_and(|e| e.is_closed()) { break } } };
            std::thread::Builder::new().name("pw-monitor".into()).spawn(read).ok()?;
            Some(Monitor { child: got.recv().ok()?, woke })
        }
        #[cfg(test)] pub fn of_test(program: &str) -> Option<Monitor> { Self::of(program) }
        pub fn woke(&self) -> async_channel::Receiver<()> { self.woke.clone() }
        pub fn live(&self) -> bool { !self.woke.is_closed() }
    }
    impl Drop for Monitor { fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); } }
    /// A line of an object `screencast_in` may count: its class comes with every change of it.
    fn names_video(line: &[u8]) -> bool { line.windows(12).any(|w| w == b"Video/Source") } // i18n-ok: PipeWire's class name
    /// Whether to look for a screen cast now: the monitor named a video source, there is no monitor, a cast is on (its end is looked for), or none
    /// was looked for in `AT_LEAST`.
    pub fn due(woke: bool, live: bool, shared: bool, last: Option<std::time::Duration>) -> bool { woke || !live || shared || last.is_none_or(|t| t >= AT_LEAST) }
    /// How long a look can wait on the monitor's word alone; and how long after one ended another is started.
    pub const AT_LEAST: std::time::Duration = std::time::Duration::from_secs(60);
    /// The least time between two looks the monitor asked for.
    pub const APART: std::time::Duration = std::time::Duration::from_secs(1);

    /// What can be seen now. `share`: look for screen casts; `apps`: look for capture apps. Blocking (reads /proc, runs `pw-dump`): call it off the UI thread.
    pub fn look(share: bool, apps: bool) -> Seen {
        let mut seen = Seen::default();
        #[cfg(target_os = "linux")] {
            if share { seen.share = std::process::Command::new("pw-dump").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok().filter(|o| o.status.success()).map_or(false, |o| screencast_in(&String::from_utf8_lossy(&o.stdout))); }
            if apps { seen.app = linux_app(); }
        }
        #[cfg(target_os = "macos")] { let _ = share; if apps { seen.app = mac_app(); } }
        #[cfg(windows)] { let _ = share; if apps { seen.app = win_app(); } }
        seen
    }
    #[cfg(target_os = "linux")]
    fn linux_app() -> Option<String> {
        for e in std::fs::read_dir("/proc").ok()?.flatten() {
            let name = e.file_name(); let Some(pid) = name.to_str().filter(|n| n.bytes().all(|b| b.is_ascii_digit())) else { continue };
            let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            if let Some(a) = app_of(comm.trim_end()) { return Some(a.to_string()) }
            if comm.trim_end() == "ffmpeg" && grabbing(&std::fs::read(format!("/proc/{pid}/cmdline")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()) { return Some("ffmpeg".into()) }
        }
        None
    }
    #[cfg(target_os = "macos")]
    fn mac_app() -> Option<String> {
        let mut pids = vec![0 as libc::pid_t; 8192];
        // SAFETY: the buffer and its size in bytes are ours; proc_name writes at most the length given.
        let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr() as *mut libc::c_void, (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int) };
        for &pid in pids.iter().take(n.max(0) as usize) {
            let mut b = [0u8; 256];
            let l = unsafe { libc::proc_name(pid, b.as_mut_ptr() as *mut libc::c_void, b.len() as u32) };
            if l > 0 { if let Some(a) = app_of(&String::from_utf8_lossy(&b[..l as usize])) { return Some(a.to_string()) } }
        }
        None
    }
    #[cfg(windows)]
    fn win_app() -> Option<String> {
        use windows_sys::Win32::{Foundation::{CloseHandle, INVALID_HANDLE_VALUE}, System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS}};
        // SAFETY: a snapshot handle we close; the entry's size is set as the API asks.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0); if snap == INVALID_HANDLE_VALUE { return None }
            let mut e: PROCESSENTRY32W = std::mem::zeroed(); e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut found = None; let mut ok = Process32FirstW(snap, &mut e) != 0;
            while ok { let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len()); if let Some(a) = app_of(&String::from_utf16_lossy(&e.szExeFile[..n])) { found = Some(a.to_string()); break } ok = Process32NextW(snap, &mut e) != 0; }
            CloseHandle(snap); found
        }
    }
    /// What auto-detect can see on this platform, as Settings says it.
    pub fn what_auto_sees() -> &'static str {
        /* i18n-ok: drawn through trs by row_el */
        if cfg!(target_os = "linux") { "Sees screens shared through the desktop portal. OBS on X11 needs the recording-app switch." } // i18n-ok: drawn through trs by row_el
        else if cfg!(target_os = "macos") { "macOS does not report sharing. Use the recording-app switch." } // i18n-ok: drawn through trs by row_el
        else { "Windows does not report sharing. Use the recording-app switch." } // i18n-ok: drawn through trs by row_el
    }
}

// ---- in the window ---------------------------------------------------------------------------------------------------------------------------

/// The window's streamer state: the hub's identifiers, what the detector saw, why it is on.
#[derive(Default)]
pub struct Ui { pub revealed: Option<(String, String)>, pub hub: Ids, pub seen: Seen, /** turned off by hand while auto-detect saw this: off until it sees something else */ pub dismissed: Option<Seen>, pub why: Option<String>, pub asked: Option<std::time::Instant>, pub watching: bool, pub applied: Option<Ids> }
pub const TAG: &str = "privacy";
/// How often the detector looks (it notifies only on a change; for a screen cast, see `detect::due`), and how often the hub's identifiers are asked again while on.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(4);
const ASK_EVERY: std::time::Duration = std::time::Duration::from_secs(300);

impl crate::Backplane {
    fn streamer_mode(&self) -> Mode { Mode { manual: self.local.streamer, auto_share: self.local.streamer_share, auto_apps: self.local.streamer_apps } }
    /// Masking on or off from the switch and what was seen; every window redrawn when that, or the identifiers, changed.
    pub fn streamer_apply(&mut self, cx: &mut gpui::Context<Self>) {
        let ui = &mut self.screens.streamer;
        if ui.dismissed.as_ref().map_or(false, |d| *d != ui.seen) { ui.dismissed = None; }
        let mode = self.streamer_mode();
        let why = if !mode.manual && self.screens.streamer.dismissed.is_some() { None } else { mode.on(&self.screens.streamer.seen) };
        let ids = why.as_ref().map(|_| {
            let mut i = Ids::local();
            i.merge(self.screens.streamer.hub.clone());
            i.merge(Ids::from_screen(&self.data));
            i.merge(Ids::from_accounts(&self.screens.acct.snap));
            i
        });
        let ui = &mut self.screens.streamer;
        if !crate::screens::viewer::is_open(&self.data["thread"]) { ui.revealed = None; }
        let changed = ui.why != why || ui.applied != ids;
        if why.is_some() && ui.asked.map_or(true, |t| t.elapsed() > ASK_EVERY) {
            ui.asked = Some(std::time::Instant::now());
            let _ = self.tx.try_send(crate::hub::Command::Rpc("privacy.ids".into(), crate::screens::settings::Secret(serde_json::json!({})), TAG));
        }
        let ui = &mut self.screens.streamer;
        if changed {
            if why.is_none() { ui.revealed = None; }
            set(ids.as_ref().map(Masker::new)); ui.why = why; ui.applied = ids;
            self.ui_epoch += 1; cx.refresh_windows();
            if let (Some(h), Some(p)) = (self.screens.kicad_window, self.screens.kicad.clone()) {
                let title = crate::viewers::kicad_pane::window_title(&p.read(cx).project);
                let _ = h.update(cx, |_, w, _| w.set_window_title(&title));
            }
            if let (Some(h), Some(p)) = (self.screens.solidcraft_window, self.screens.solidcraft.clone()) {
                let title = crate::viewers::solidcraft_pane::window_title(&p.read(cx).root);
                let _ = h.update(cx, |_, w, _| w.set_window_title(&title));
            }
            eprintln!("GPUI_LOG {}", serde_json::json!({"streamer": self.screens.streamer.why.is_some()}));
        }
        if (self.local.streamer_share || self.local.streamer_apps) && !self.screens.streamer.watching { self.streamer_watch(cx) }
    }
    /// The hub's `privacy.ids` answer.
    pub fn streamer_ids(&mut self, v: &serde_json::Value, cx: &mut gpui::Context<Self>) { self.screens.streamer.hub = Ids::from_hub(v); self.streamer_apply(cx); }
    /// A new connection: the hub's identifiers may differ (another hub), so they are asked again.
    pub fn streamer_hello(&mut self, cx: &mut gpui::Context<Self>) { self.screens.streamer.asked = None; if self.screens.streamer.why.is_some() { self.streamer_apply(cx) } }
    /// Look every few seconds while an automatic turn-on is chosen; the loop ends when neither is.
    fn streamer_watch(&mut self, cx: &mut gpui::Context<Self>) {
        self.screens.streamer.watching = true;
        cx.spawn(async move |weak, cx| {
            let (mut monitor, mut tried, mut looked): (Option<detect::Monitor>, Option<std::time::Instant>, Option<std::time::Instant>) = (None, None, None); let mut woke = false;
            loop {
            let Ok((share, apps)) = weak.update(cx, |this, _| (this.local.streamer_share, this.local.streamer_apps)) else { return };
            if !share && !apps { let _ = weak.update(cx, |this, cx| { this.screens.streamer.watching = false; this.screens.streamer.seen = Seen::default(); this.streamer_apply(cx) }); return }
            if !share { monitor = None; looked = None; tried = None; }
            else if !monitor.as_ref().is_some_and(detect::Monitor::live) && tried.is_none_or(|t| t.elapsed() >= detect::AT_LEAST) { // before the look: what changes after it is said
                tried = Some(std::time::Instant::now()); monitor = None; monitor = cx.background_executor().spawn(async { detect::Monitor::start() }).await;
            }
            let Ok(was) = weak.update(cx, |this, _| this.screens.streamer.seen.share) else { return };
            let casts = share && detect::due(woke, monitor.as_ref().is_some_and(detect::Monitor::live), was, looked.map(|t| t.elapsed()));
            if casts { looked = Some(std::time::Instant::now()); }
            let mut seen = cx.background_executor().spawn(async move { detect::look(casts, apps) }).await;
            if share && !casts { seen.share = was; }
            if weak.update(cx, |this, cx| if this.screens.streamer.seen != seen { this.screens.streamer.seen = seen; this.streamer_apply(cx) }).is_err() { return }
            let next = cx.background_executor().timer(LOOK_EVERY);
            woke = match monitor.as_ref().map(detect::Monitor::woke) {
                Some(rx) => { let said = std::pin::pin!(rx.recv()); match futures_util::future::select(said, next).await {
                    futures_util::future::Either::Left((Ok(()), _)) => { // a source that changes all the time is looked at once a second, not without a pause
                        if let Some(left) = looked.and_then(|t| detect::APART.checked_sub(t.elapsed())) { cx.background_executor().timer(left).await } true }
                    futures_util::future::Either::Left((Err(_), next)) => { next.await; false } // it ended: looked for every time until another runs
                    futures_util::future::Either::Right(_) => false } }
                None => { next.await; false }
            };
            }
        }).detach();
    }
    /// The palette's and the indicator's switch: on by hand, or off. Off while auto-detect sees a capture holds until it sees something
    /// else (the capture ends, or another starts): the person's word wins while that capture lasts.
    pub fn streamer_toggle(&mut self, cx: &mut gpui::Context<Self>) {
        let on = self.screens.streamer.why.is_some();
        self.local.streamer = !on;
        self.screens.streamer.dismissed = on.then(|| self.screens.streamer.seen.clone());
        self.local.save(); self.streamer_apply(cx); cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn m() -> Masker {
        Masker::new(&Ids { emails: vec!["person@example.com".into(), "build@example.net".into()], names: vec!["boat-hub".into(), "deskbox".into(), "Alex Example".into()],
            users: vec!["h".into(), "i2cjak".into()], homes: vec!["/home/h".into()], labels: vec![], ..Default::default() })
    }
    fn none_left(out: &str) { for bad in ["person@", "example.com", "example.net", "boat-hub", "deskbox", "/home/h", "i2cjak", "tail9f3a", "100.64.84.41", "sk-ant-", "K7QP2MXA", "555", "4155550123"] { assert!(!out.to_lowercase().contains(&bad.to_lowercase()), "{bad} left in {out:?}"); } }

    #[test] fn a_quiet_hour_starts_few_programs() {
        use std::time::Duration; use detect::{due, AT_LEAST};
        // an hour of LOOK_EVERY with a monitor that says nothing: a look a minute, where each tick was one
        let (mut n, mut last) = (0, None::<Duration>); let mut t = Duration::ZERO;
        while t < Duration::from_secs(3600) { if due(false, true, false, last.map(|l| t - l)) { n += 1; last = Some(t) } t += LOOK_EVERY }
        assert_eq!(n, 60); assert!(AT_LEAST <= Duration::from_secs(60));
        let now = Some(Duration::ZERO);
        assert!(due(true, true, false, now), "a video source changed"); assert!(due(false, false, false, now), "no monitor: every time"); assert!(due(false, true, true, now), "the end of a cast"); assert!(!due(false, true, false, now));
    }
    #[cfg(unix)] #[test] fn the_monitor_wakes_for_video_and_says_when_it_ended() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::tmp::dir("pwmon"); let f = d.join("pw");
        let run = |body: &str| { std::fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap(); std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
            // a file just written may still be open in a child another test is starting
            (0..50).find_map(|_| detect::Monitor::of_test(f.to_str().unwrap()).or_else(|| { std::thread::sleep(std::time::Duration::from_millis(20)); None })).unwrap() };
        let m = run(r#"echo '    "media.class": "Audio/Sink",'; echo '  "info": null'; exec sleep 0.3"#); assert!(m.woke().recv_blocking().is_err(), "sound wakes nothing; then it ended"); assert!(!m.live());
        let m = run(r#"for i in 1 2 3; do echo '    "media.class": "Video/Source",'; done; exec sleep 60"#); assert!(m.woke().recv_blocking().is_ok()); assert!(m.live());
        let t = std::time::Instant::now(); drop(m); assert!(t.elapsed().as_secs() < 30, "it is ended with the watch");
        assert!(detect::Monitor::of_test("/nonexistent/pw-dump").is_none());
    }

    #[test] fn shared_streamer_examples() {
        let cases: Vec<[String; 2]> = serde_json::from_str(include_str!("../../../test/streamer-parity.json")).unwrap();
        let masker = Masker::new(&Ids::default());
        for [raw, expected] in cases { assert_eq!(masker.mask(&raw), expected, "{raw}"); }
    }

    #[test] fn private_contexts_do_not_hide_versions() {
        let m = m();
        for s in ["Authorization: Bearer tinyFixture", "bearer  tinyFixture", "API_KEY=tinyFixture", "https://sam:tinyFixture@server/path",
                  "fd12::4", r"c:\users\tinyFixture\file", "github_pat_tinyFixture"] {
            let masked = m.mask(s);
            assert!(!masked.contains("tinyFixture") && !masked.contains("fd12"), "{masked}");
            assert_eq!(m.same_width(s, false).len(), s.len());
        }
        assert_eq!(m.mask("KiCad 10.99.0.1 and version 1.2.3.4"), "KiCad 10.99.0.1 and version 1.2.3.4");
        assert_eq!(m.mask("connect 10.99.0.1"), "connect •.•.•.•");
    }

    #[test] fn each_identifier_type_is_masked_in_plain_text() {
        let m = m();
        assert_eq!(m.mask("signed in as person@example.com (max)"), "signed in as •••@••• (max)");
        assert_eq!(m.mask("mail from Someone.Else+tag@example.co.uk today"), "mail from •••@••• today", "any email, not only the person's");
        assert_eq!(m.mask("git@github.com:org/repo"), "git@github.com:org/repo", "a git remote names no person");
        assert_eq!(m.mask("saved to /home/h/Documents/Backplane/x.kicad_pcb"), "saved to ~/Documents/Backplane/x.kicad_pcb");
        assert_eq!(m.mask("/home/someone/.cache"), "~/.cache", "any user's home");
        assert_eq!(m.mask(r"C:\Users\Alex\AppData"), r"~\AppData");
        assert_eq!(m.mask("/Users/hx/Library"), "~/Library");
        assert_eq!(m.mask("h@deskbox:~$ ls"), "user@machine:~$ ls", "a shell prompt: a short login name only before @");
        assert_eq!(m.mask("the h key, the hub"), "the h key, the hub", "a one-letter login is no word to mask");
        assert_eq!(m.mask("run it on boat-hub, not boat"), "run it on machine, not boat");
        assert_eq!(m.mask("BOAT-HUB is up"), "machine is up", "any case");
        assert_eq!(m.mask("boat-hubs and boat-hub2"), "boat-hubs and boat-hub2", "whole words only");
        assert_eq!(m.mask("commits by i2cjak"), "commits by user");
        let g = Masker::new(&Ids { names: vec!["desktop".into(), "Laptop".into()], ..Default::default() });
        assert_eq!(g.mask("a Desktop app on the laptop"), "a Desktop app on the laptop", "a machine called by a common word names nobody");
        let n = Masker::new(&Ids { names: vec!["100.64.84.41".into(), "tail9e0cf2.ts.net".into()], ..Default::default() });
        assert_eq!(n.mask("ssh build@100.64.84.41 on tail9e0cf2.ts.net"), "ssh build@•.•.•.• on •••.ts.net", "a machine's address looks like any address");
        assert_eq!(m.mask("Alex Example wrote"), "••• wrote", "a person's name");
        assert_eq!(m.mask("open https://boat-hub.tail9f3a.ts.net:8443/x"), "open https://•••.ts.net:8443/x");
        assert_eq!(m.mask("hub at 100.64.84.41:3799 and 192.168.1.20"), "hub at •.•.•.• and •.•.•.•");
        assert_eq!(m.mask("listen 127.0.0.1:3787 and 0.0.0.0"), "listen 127.0.0.1:3787 and 0.0.0.0", "loopback names nothing");
        assert_eq!(m.mask("version 1.2.3 and 2026.11.13"), "version 1.2.3 and 2026.11.13");
        assert_eq!(m.mask("addr fd7a:115c:a1e0::5a01:2b3c up"), "addr •.•.•.• up");
        assert_eq!(m.mask("at 12:30:45 use std::sync::Arc"), "at 12:30:45 use std::sync::Arc");
        assert_eq!(m.mask("key sk-ant-api03-AbCdEfGhIjKlMnOpQrSt end"), "key ••• end");
        assert_eq!(m.mask("ghp_0123456789abcdef0123 and tskey-auth-kAbc123456789012"), "••• and •••");
        assert_eq!(m.mask("Authorization: Bearer abcdefghijklmnop1234"), "Authorization: Bearer •••");
        assert_eq!(m.mask("sk-learn is a library"), "sk-learn is a library", "short tokens are words");
        assert_eq!(m.mask("http://h:3799/pair#invite=Zx81kQ_secret&x=1"), "http://h:3799/pair#invite=•••&x=1");
        assert_eq!(m.mask("https://x/?a=1&token=abc123"), "https://x/?a=1&token=•••");
        assert_eq!(m.mask("call +1 415 555 0123 or (415) 555-0123 or 415-555-0123"), "call ••• or ••• or •••");
        assert_eq!(m.mask("+49 30 1234567"), "•••");
        assert_eq!(m.mask("R1 4700, C3 100nF, 0603, LM358-DR"), "R1 4700, C3 100nF, 0603, LM358-DR", "part values are no phone numbers");
        assert_eq!(m.mask("Short code K7QP2MXA, for ten minutes"), "Short code •••, for ten minutes");
        assert_eq!(m.mask("Code: ABCD-EFGH"), "Code: •••");
        assert_eq!(m.mask("the code is fine"), "the code is fine");
    }
    #[test] fn invites_and_bare_hex_secrets_are_hidden() {
        let m = m();
        let sec = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        let inv = format!("bp1:https://hub.example.org:8443:peer-7:{sec}");
        assert_eq!(m.mask(&format!("paste {inv} now")), "paste bp1:https://hub.example.org:8443:••• now");
        assert_eq!(m.mask("bp1:http://x:1:id:ab"), "bp1:http://x:1:•••");
        for n in [32, 48, 64] { let h = "a1".repeat(n / 2); assert_eq!(m.mask(&format!("tok {h}.")), "tok •••.", "{n}"); }
        let sha = "3245f6fef0123456789abcdef0123456789abcde";
        assert_eq!(m.mask(&format!("commit {sha} 3245f6fef 3245f6f")), format!("commit {sha} 3245f6fef 3245f6f"));
        let long = "a1".repeat(33);
        assert_eq!(m.mask(&format!("x{} {long}", "a1".repeat(16))), format!("x{} {long}", "a1".repeat(16)));
        assert_eq!(m.mask("ghp_0123456789abcdef0123 and tskey-auth-kAbc123456789012"), "••• and •••");
    }
    #[test] fn the_same_identifiers_in_markdown_are_masked_in_every_piece_drawn() {
        let m = m();
        let md = "**Signed in** as `person@example.com` on _boat-hub_.\n\n- path: [/home/h/x](file:///home/h/x)\n- ip: `100.64.84.41`\n\n```\nh@deskbox:~$ cat ~/.ssh/config\n```\n> mail Someone@example.org or +1 415 555 0123";
        none_left(&m.mask(md));
        // as the client draws it: the hub's markdown nodes become spans, each drawn as its own text
        let nodes: Vec<serde_json::Value> = serde_json::from_str(r#"[{"tag":"p","kids":[{"tag":"strong","kids":[{"text":"Signed in"}]},{"text":" as "},{"tag":"code","kids":[{"text":"person@example.com"}]},{"text":" on "},{"tag":"em","kids":[{"text":"boat-hub"}]},{"text":"."}]},
            {"tag":"ul","kids":[{"tag":"li","kids":[{"text":"path: "},{"tag":"a","href":"file:///home/h/x","kids":[{"text":"/home/h/x"}]}]},{"tag":"li","kids":[{"text":"ip: "},{"tag":"code","kids":[{"text":"100.64.84.41"}]}]}]},
            {"tag":"pre","kids":[{"tag":"code","kids":[{"text":"h@deskbox:~$ cat ~/.ssh/config"}]}]}]"#).unwrap();
        for b in crate::screens::md::parse(&nodes) { let t = crate::screens::md::block_text(&b); none_left(&m.mask(&t)); }
        for n in &nodes { for s in crate::screens::md::spans(std::slice::from_ref(n)) { none_left(&m.mask(&s.text)); } }
    }
    #[test] fn gpuis_index_map_turns_indices_both_ways_around_replaced_pieces() {
        // "ab[cdef]gh[ij]k" drawn "ab[X]gh[YYYY]k": a click on the drawn text lands on the original's index, a link's range is drawn where it is
        let m = gpui::TextMap(vec![(2..6, 2..3), (8..10, 5..9)]);
        assert_eq!([0, 2, 4, 6, 8, 10, 11].map(|i| m.to_shown(i)), [0, 2, 2, 3, 5, 9, 10]);
        assert_eq!([0, 2, 3, 5, 7, 9, 10].map(|i| m.to_orig(i)), [0, 2, 6, 8, 8, 10, 11]);
    }
    #[test] fn same_width_keeps_every_offset() {
        let m = m();
        for s in ["cd /home/h/x && ssh h@deskbox", "ä person@example.com ü", "nothing here"] {
            assert_eq!(m.same_width(s, false).len(), s.len(), "{s}"); assert_eq!(m.same_width(s, true).chars().count(), s.chars().count(), "{s}");
            none_left(&m.same_width(s, false));
        }
        assert_eq!(m.same_width("ssh h@deskbox", true), "ssh •@•••••••");
    }
    #[test] fn terminal_masks_keep_their_width_through_the_global_filter() {
        let m = m();
        for raw in ["bearer fixtureOnly", "url?token=fixtureOnly", "API_KEY=fixtureOnly"] {
            let cells = m.same_width(raw, true);
            assert!(!cells.contains("fixtureOnly"));
            assert_eq!(m.mask(&cells), cells);
            assert_eq!(cells.chars().count(), raw.chars().count());
        }
    }
    #[test] fn email_local_parts_and_composer_chip_are_masked_without_breaking_generic_words() {
        let m = Masker::new(&Ids {
            emails: vec!["alex.rivera@example.com".into(), "ops@example.com".into(), "admin@example.com".into(), "support@example.com".into(), "build@example.com".into()],
            ..Default::default()
        });
        assert_eq!(m.mask("Fable 5.2 (1M) · alex.rivera · 0%"), "Fable 5.2 (1M) · user · 0%");
        assert_eq!(m.mask("Fable 5.2 (1M) · ALEX.RIVERA · 0%"), "Fable 5.2 (1M) · user · 0%");
        assert_eq!(m.mask("alex.rivera@example.com"), "•••@•••");
        assert_eq!(m.mask("ops admin support build"), "ops admin support build");

        let m_label = Masker::new(&Ids {
            emails: vec!["alex.rivera@example.com".into()],
            labels: vec!["alex.rivera@example.com".into()],
            ..Default::default()
        });
        assert_eq!(m_label.mask("Fable 5.2 (1M) · alex.rivera · 0%"), "Fable 5.2 (1M) · account 1 · 0%");
        assert_eq!(m_label.mask("alex.rivera@example.com"), "•••@•••");
    }
    #[test] fn project_names_folders_and_groups_are_deterministically_masked() {
        let mut ids_a = Ids::default();
        ids_a.merge(Ids {
            projects: vec![
                ProjectId { title: "Orion Health".into(), folder: "orion-health-fw".into() },
                ProjectId { title: "Acme_DK".into(), folder: "acme_dk".into() },
                ProjectId { title: "AI".into(), folder: "ai".into() },
                ProjectId { title: "Test".into(), folder: "test".into() },
                ProjectId { title: "Backplane".into(), folder: "Backplane".into() },
                ProjectId { title: "NorthStar".into(), folder: "northstar".into() },
            ],
            groups: vec!["Personal".into(), "ClientAlpha".into()],
            ..Default::default()
        });
        let mut ids_b = Ids::default();
        ids_b.merge(Ids {
            projects: vec![
                ProjectId { title: "NorthStar".into(), folder: "northstar".into() },
                ProjectId { title: "Test".into(), folder: "test".into() },
                ProjectId { title: "Backplane".into(), folder: "Backplane".into() },
                ProjectId { title: "AI".into(), folder: "ai".into() },
                ProjectId { title: "Acme_DK".into(), folder: "acme_dk".into() },
                ProjectId { title: "Orion Health".into(), folder: "orion-health-fw".into() },
            ],
            groups: vec!["ClientAlpha".into(), "Personal".into()],
            ..Default::default()
        });
        assert_eq!(ids_a.projects, ids_b.projects);
        assert_eq!(ids_a.groups, ids_b.groups);

        let m = Masker::new(&ids_a);
        // Sorted order: Acme_DK (1), AI (2), Backplane (3), NorthStar (4), Orion Health (5), Test (6)
        // Groups sorted order: ClientAlpha (1), Personal (2)
        assert_eq!(m.mask_project("Acme_DK"), "Project 1");
        assert_eq!(m.mask_project("acme_dk"), "Project 1");
        assert_eq!(m.mask_project("AI"), "Project 2");
        assert_eq!(m.mask_project("Backplane"), "Project 3");
        assert_eq!(m.mask_project("NorthStar"), "Project 4");
        assert_eq!(m.mask_project("Orion Health"), "Project 5");
        assert_eq!(m.mask_project("orion-health-fw"), "Project 5");
        assert_eq!(m.mask_project("Test"), "Project 6");
        assert_eq!(m.mask_project_file("Acme_DK.kicad_pro"), "Project 1.kicad_pro");
        assert_eq!(m.mask_project_file("Test.kicad_pro"), "Project 6.kicad_pro");
        assert_eq!(m.mask_group("ClientAlpha"), "Group 1");
        assert_eq!(m.mask_group("Personal"), "Group 2");

        assert_eq!(m.mask("Fix orion-health-fw power"), "Fix Project 5 power");
        assert_eq!(m.mask("~/clients/orion-health-fw/main.kicad_pcb"), "~/clients/Project 5/main.kicad_pcb");
        assert_eq!(m.mask("Acme_DK.kicad_pro — KiCad · Backplane"), "Project 1.kicad_pro — KiCad · Backplane");
        assert_eq!(m.mask("SolidCraft · Acme_DK — Backplane"), "SolidCraft · Project 1 — Backplane");
        assert_eq!(m.mask("CLIENTALPHA 3"), "Group 1 3");

        // Generic / short project and group names stay intact in ordinary prose
        assert_eq!(m.mask("Backplane runs Test with AI for Personal Home use"), "Backplane runs Test with AI for Personal Home use");

        // Idempotence and same_width invariants
        for s in [
            "Fix orion-health-fw power in Acme_DK",
            "~/clients/orion-health-fw/main.kicad_pcb",
            "CLIENTALPHA 3",
        ] {
            let once = m.mask(s);
            assert_eq!(m.mask(&once), once);
            assert_eq!(m.same_width(s, false).len(), s.len());
            assert_eq!(m.same_width(s, true).chars().count(), s.chars().count());
        }
    }
}
