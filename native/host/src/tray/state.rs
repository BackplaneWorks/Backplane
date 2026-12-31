//! Pure tray state, menu model, and title sanitization shared identically across Linux, macOS, and Windows.
//!
//! Note on localization: `backplane-hub` owns no client locale table (clients translate UI copy
//! via `i18n/{en,es,ja}.msg`, including `gpui.tray.show` / `gpui.tray.show.note` for Settings),
//! so the hub-hosted OS tray menu uses concise, consistent English strings across all 3 platforms.
use crate::state::visible;
use crate::state::State;

/// Maximum number of `Needs you` items shown directly in the tray menu before collapsing the rest into `"N more…"`.
pub const MAX_NEEDS_YOU_MENU: usize = 5;
/// Maximum character length of a sanitized thread title in the tray menu.
pub const MAX_TITLE_CHARS: usize = 44;
/// Setting key persisted via `SettingSet` (`"off"` hides the tray icon; `""` or `"on"` shows it).
pub const SETTING_ENABLED: &str = "tray.enabled";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrayStatus {
    Idle,
    Working,
    NeedsYou,
    Error,
}

impl TrayStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::NeedsYou => "needs-you",
            Self::Error => "error",
        }
    }

    /// Freedesktop SNI `Status` property value.
    #[cfg(target_os = "linux")]
    pub fn sni_status(self) -> &'static str {
        match self {
            Self::NeedsYou | Self::Error => "NeedsAttention",
            Self::Idle | Self::Working => "Active",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeedsKind {
    Approval,
    Question,
    Stopped,
}

impl NeedsKind {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Approval => "Approve: ",
            Self::Question => "Question: ",
            Self::Stopped => "Stopped: ",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeedsYouItem {
    pub id: String,
    pub title: String,
    pub kind: NeedsKind,
    pub activity: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraySnapshot {
    pub status: TrayStatus,
    pub working_count: usize,
    pub needs_you: Vec<NeedsYouItem>,
    pub total_needs_you: usize,
    pub degraded: bool,
    pub degraded_reason: String,
    pub safe_mode: bool,
    pub url_label: String,
    pub enabled: bool,
    pub supervised: bool,
}

impl Default for TraySnapshot {
    fn default() -> Self {
        Self {
            status: TrayStatus::Idle,
            working_count: 0,
            needs_you: Vec::new(),
            total_needs_you: 0,
            degraded: false,
            degraded_reason: String::new(),
            safe_mode: false,
            url_label: String::new(),
            enabled: true,
            supervised: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuAction {
    OpenApp,
    OpenUrl(String),
    OpenThread(String),
    OpenSettings,
    HideTray,
    RestartHub,
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Header(String),
    Subtitle(String),
    Separator,
    Action { id: MenuAction, label: String, enabled: bool },
}

impl TraySnapshot {
    /// Primary single-line status summary used in the disabled menu header and OS tooltip.
    /// Keeps working/needs-you counts visible even when degraded or in safe mode.
    pub fn status_line(&self) -> String {
        let mut parts = vec!["Backplane".to_string()];
        if self.safe_mode {
            parts.push("Safe mode".into());
        } else if self.degraded {
            parts.push("Degraded".into());
        }
        if self.working_count > 0 {
            parts.push(format!("{} working", self.working_count));
        }
        if self.total_needs_you > 0 {
            parts.push(format!("{} needs you", self.total_needs_you));
        }
        if parts.len() == 1 {
            parts.push("Idle".into());
        }
        parts.join(" · ")
    }

    /// Plain-language health detail shown under the header when degraded or in safe mode.
    pub fn health_subtitle(&self) -> Option<String> {
        if self.safe_mode {
            return Some("Agents paused — restart to resume".into());
        }
        if self.degraded {
            if self.degraded_reason.trim().is_empty() {
                return Some("Some hub services are degraded".into());
            }
            return Some(sanitize_title(&self.degraded_reason, MAX_TITLE_CHARS));
        }
        None
    }

    /// Tooltip body (status line + optional health/URL on a second line).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn tooltip(&self) -> String {
        let mut lines = vec![self.status_line()];
        if let Some(h) = self.health_subtitle() {
            lines.push(h);
        }
        if !self.url_label.is_empty() {
            lines.push(self.url_label.clone());
        }
        lines.join("\n")
    }

    /// Canonical menu item list rendered identically on Linux, macOS, and Windows.
    pub fn menu_items(&self) -> Vec<MenuItem> {
        let mut items = Vec::with_capacity(14);
        items.push(MenuItem::Header(self.status_line()));
        if let Some(health) = self.health_subtitle() {
            items.push(MenuItem::Subtitle(health));
        }
        if !self.url_label.is_empty() {
            let short = self
                .url_label
                .strip_prefix("https://")
                .or_else(|| self.url_label.strip_prefix("http://"))
                .unwrap_or(&self.url_label)
                .trim_end_matches('/');
            items.push(MenuItem::Action {
                id: MenuAction::OpenUrl(self.url_label.clone()),
                label: format!("Open {short}"),
                enabled: true,
            });
        }
        if !self.needs_you.is_empty() {
            items.push(MenuItem::Separator);
            for item in self.needs_you.iter().take(MAX_NEEDS_YOU_MENU) {
                let prefix = item.kind.prefix();
                let title = sanitize_title(&item.title, MAX_TITLE_CHARS);
                items.push(MenuItem::Action {
                    id: MenuAction::OpenThread(item.id.clone()),
                    label: format!("{prefix}{title}"),
                    enabled: true,
                });
            }
            if self.total_needs_you > MAX_NEEDS_YOU_MENU {
                let extra = self.total_needs_you - MAX_NEEDS_YOU_MENU;
                items.push(MenuItem::Action {
                    id: MenuAction::OpenApp,
                    label: format!("{extra} more…"),
                    enabled: true,
                });
            }
        }
        items.push(MenuItem::Separator);
        items.push(MenuItem::Action {
            id: MenuAction::OpenApp,
            label: "Open Backplane".into(),
            enabled: true,
        });
        items.push(MenuItem::Action {
            id: MenuAction::OpenSettings,
            label: "Settings…".into(),
            enabled: true,
        });
        let hide_label = if cfg!(target_os = "macos") {
            "Hide menu bar icon"
        } else {
            "Hide tray icon"
        };
        items.push(MenuItem::Action {
            id: MenuAction::HideTray,
            label: hide_label.into(),
            enabled: true,
        });
        items.push(MenuItem::Separator);
        let restart_label = if self.working_count > 0 {
            format!("Restart hub (stops {} running)", self.working_count)
        } else {
            "Restart hub".into()
        };
        let quit_label = if self.working_count > 0 {
            format!("Quit Backplane (stops {} running)", self.working_count)
        } else {
            "Quit Backplane".into()
        };
        items.push(MenuItem::Action {
            id: MenuAction::RestartHub,
            label: restart_label,
            enabled: true,
        });
        items.push(MenuItem::Action {
            id: MenuAction::Quit,
            label: quit_label,
            enabled: true,
        });
        items
    }
}

/// Whether `tray.enabled` setting value enables the tray icon (default: enabled).
pub fn enabled_from_setting(v: Option<&str>) -> bool {
    !matches!(v.map(str::trim), Some("off" | "false" | "0"))
}

/// Format degraded subsystem list into a concise human-readable line.
pub fn format_degraded_reason(items: &[(String, String)]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let names: Vec<&str> = items.iter().map(|(w, _)| w.as_str()).take(3).collect();
    if items.len() > 3 {
        format!("Unavailable: {}, +{} more", names.join(", "), items.len() - 3)
    } else {
        format!("Unavailable: {}", names.join(", "))
    }
}

/// Pure state-derived portion of `TraySnapshot`, independent of runtime health/network flags.
/// Cacheable by `(st.state_id, st.sidebar_rev)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayStateSummary {
    pub working_count: usize,
    pub needs_you: Vec<NeedsYouItem>,
    pub total_needs_you: usize,
    pub enabled: bool,
}

impl TrayStateSummary {
    pub fn into_snapshot(
        self,
        degraded: bool,
        degraded_reason: String,
        safe_mode: bool,
        listen: &str,
        tailnet_url: Option<&str>,
        supervised: bool,
    ) -> TraySnapshot {
        let status = if safe_mode || degraded {
            TrayStatus::Error
        } else if self.total_needs_you > 0 {
            TrayStatus::NeedsYou
        } else if self.working_count > 0 {
            TrayStatus::Working
        } else {
            TrayStatus::Idle
        };

        // Show remote/tailnet URL only (loopback 127.0.0.1 is noise for a local user).
        let _ = listen;
        let url_label = tailnet_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_default();

        TraySnapshot {
            status,
            working_count: self.working_count,
            needs_you: self.needs_you,
            total_needs_you: self.total_needs_you,
            degraded,
            degraded_reason,
            safe_mode,
            url_label,
            enabled: self.enabled,
            supervised,
        }
    }
}

/// Derive the state-dependent portion of `TraySnapshot` in O(active + abnormal_since_looked)
/// using `PebbleIndex` sparse sets (`carry_wait_threads`, `active_task_parents`, `abnormal_non_settled_since`),
/// avoiding O(all tasks), BTreeMap prefix scans, and O(16k) `by_activity_slots` scans under `state.read()`.
pub fn state_summary(st: &State) -> TrayStateSummary {
    let mut working_count = 0usize;
    let mut needs: Vec<NeedsYouItem> = Vec::new();
    let skip_bits = crate::state::PB_RUN | crate::state::PB_LIVE_SWARM_MEMBER;
    let mut uber_resolved: Option<Option<&str>> = None;
    let mut kbuf = String::new();

    // Collect every thread that could match `running | monitoring | needs | abnormal(w) && !settled && !looked`.
    let mut cands: crate::state::FastSet<&str> = crate::state::FastSet::with_capacity_and_hasher(64, Default::default());
    for id in st.pebble.attention_candidates() {
        cands.insert(id);
    }
    for id in st.pebble.busy_turn_threads() {
        cands.insert(id);
    }
    for id in st.pebble.carry_wait_threads() {
        cands.insert(id);
    }
    for id in st.pebble.nonempty_bg_threads() {
        cands.insert(id);
    }
    for id in st.pebble.nonempty_watch_threads() {
        cands.insert(id);
    }
    for id in st.pebble.order_waits() {
        cands.insert(id);
    }
    for parent in st.pebble.active_task_parents() {
        cands.insert(parent);
    }
    let since = st.pebble.looked_since();
    for id in st.pebble.abnormal_non_settled_since(since) {
        cands.insert(id);
    }

    for id in cands {
        let Some((id_key, t)) = st.threads.get_key_value(id) else {
            continue;
        };
        if t.deleted || (t.pebble_bits & skip_bits) != 0 || crate::state::is_mail_run_id(id) {
            continue;
        }
        let w = visible::status_of_thread_bits(t);
        if matches!(w, "running" | "monitoring") {
            working_count += 1;
        }
        let is_needs = if w == "needs" {
            true
        } else if visible::abnormal(w)
            && !visible::settled_of_thread(t)
            && !visible::looked_of_thread(st, id, t)
        {
            let uber = *uber_resolved.get_or_insert_with(|| {
                let ub = st.settings.get("uber.bot").map(String::as_str).unwrap_or("");
                st.bots_nav.get(ub).map(|b| b.thread.as_str()).filter(|s| !s.is_empty())
            });
            visible::own_fast(st, id, uber, &mut kbuf)
        } else {
            false
        };
        if is_needs {
            let kind = if visible::wants_person_of_thread(st, id, t) {
                if t.pending > 0 { NeedsKind::Approval } else { NeedsKind::Question }
            } else {
                NeedsKind::Stopped
            };
            let title = if t.title.trim().is_empty() { id_key.clone() } else { t.title.clone() };
            needs.push(NeedsYouItem { id: id_key.clone(), title, kind, activity: t.activity });
        }
    }

    // Include live swarms (their members were skipped above).
    for sw in crate::sidebar::live_swarms(st) {
        if sw.working > 0 {
            working_count += sw.working;
        } else if sw.monitoring {
            working_count += 1;
        }
        if sw.asking || sw.need.is_some() {
            let title = if sw.title.trim().is_empty() { sw.id.clone() } else { sw.title.clone() };
            needs.push(NeedsYouItem {
                id: sw.nav,
                title,
                kind: NeedsKind::Question,
                activity: sw.activity,
            });
        }
    }

    // Sort: Approvals first, then Questions, then Stopped; newest activity first within each tier.
    needs.sort_by(|a, b| {
        let rank = |k: NeedsKind| match k {
            NeedsKind::Approval => 0u8,
            NeedsKind::Question => 1u8,
            NeedsKind::Stopped => 2u8,
        };
        rank(a.kind)
            .cmp(&rank(b.kind))
            .then_with(|| b.activity.cmp(&a.activity))
            .then_with(|| a.id.cmp(&b.id))
    });

    let total_needs_you = needs.len();
    needs.truncate(MAX_NEEDS_YOU_MENU);

    let enabled = enabled_from_setting(st.settings.get(SETTING_ENABLED).map(String::as_str));

    TrayStateSummary {
        working_count,
        needs_you: needs,
        total_needs_you,
        enabled,
    }
}


/// Strip Markdown syntax, raw URLs, and control characters from a thread title and truncate cleanly with `…`.
pub fn sanitize_title(raw: &str, max_chars: usize) -> String {
    let mut s = strip_markdown_links(raw);
    s = strip_raw_urls(&s);

    // Strip inline markdown delimiters (`**`, `__`, `~~`, `` ` ``, `*`).
    let mut plain = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\r' || c == '\n' || c == '\t' || c.is_control() {
            plain.push(' ');
            i += 1;
            continue;
        }
        if c == '`' {
            i += 1;
            continue;
        }
        if (c == '*' || c == '_' || c == '~') && i + 1 < chars.len() && chars[i + 1] == c {
            i += 2;
            continue;
        }
        if c == '*' {
            i += 1;
            continue;
        }
        plain.push(c);
        i += 1;
    }

    // Strip leading heading / blockquote / bullet prefixes (`# `, `> `, `- `).
    let mut trimmed = plain.trim();
    loop {
        if let Some(rest) = trimmed.strip_prefix('#') {
            trimmed = rest.trim_start_matches('#').trim_start();
        } else if let Some(rest) = trimmed.strip_prefix("> ") {
            trimmed = rest.trim_start();
        } else if let Some(rest) = trimmed.strip_prefix("- ") {
            trimmed = rest.trim_start();
        } else {
            break;
        }
    }

    // Collapse consecutive whitespace.
    let mut collapsed = String::with_capacity(trimmed.len());
    let mut prev_ws = false;
    for c in trimmed.chars() {
        if c.is_whitespace() {
            if !prev_ws {
                collapsed.push(' ');
                prev_ws = true;
            }
        } else {
            collapsed.push(c);
            prev_ws = false;
        }
    }
    let collapsed = collapsed.trim();
    if collapsed.is_empty() {
        return "Untitled thread".into();
    }

    let limit = max_chars.max(4);
    let count = collapsed.chars().count();
    if count <= limit {
        return collapsed.to_string();
    }

    let cut_chars = limit - 1;
    let byte_idx = collapsed
        .char_indices()
        .nth(cut_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(collapsed.len());
    let prefix = &collapsed[..byte_idx];
    let snapped = match prefix.rfind(' ') {
        Some(sp) if prefix[sp..].chars().count() <= 10 && sp > 0 => &prefix[..sp],
        _ => prefix,
    };
    format!("{}…", snapped.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':' | '-')))
}

fn strip_markdown_links(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let is_img = bytes[i] == b'!' && i + 1 < bytes.len() && bytes[i + 1] == b'[';
        if bytes[i] == b'[' || is_img {
            let start = if is_img { i + 2 } else { i + 1 };
            if let Some(rel_close) = input[start..].find("](") {
                let text_end = start + rel_close;
                let url_start = text_end + 2;
                if let Some(rel_paren) = input[url_start..].find(')') {
                    let label = &input[start..text_end];
                    out.push_str(label);
                    i = url_start + rel_paren + 1;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_raw_urls(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, tok) in input.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let clean = tok.trim_matches(|c: char| matches!(c, '<' | '>' | '(' | ')' | ',' | '.'));
        if let Some(rest) = clean.strip_prefix("https://").or_else(|| clean.strip_prefix("http://")) {
            let host = rest.split(['/', '?', '#']).next().unwrap_or("");
            if !host.is_empty() {
                out.push_str(host);
            }
        } else {
            out.push_str(tok);
        }
    }
    out
}

#[cfg(test)]
mod perf_parity_tests {
    use super::*;
    use serde_json::json;

    fn state_summary_full_scan_oracle(st: &State) -> TrayStateSummary {
        let mut working_count = 0usize;
        let mut needs: Vec<NeedsYouItem> = Vec::new();
        let skip_bits = crate::state::PB_RUN | crate::state::PB_LIVE_SWARM_MEMBER;
        let mut uber_resolved: Option<Option<&str>> = None;
        let mut kbuf = String::new();

        for (id, t) in &st.threads {
            if t.deleted || (t.pebble_bits & skip_bits) != 0 || crate::state::is_mail_run_id(id) {
                continue;
            }
            let w = visible::status_of_thread_bits(t);
            if matches!(w, "running" | "monitoring") {
                working_count += 1;
            }
            let is_needs = if w == "needs" {
                true
            } else if visible::abnormal(w)
                && !visible::settled_of_thread(t)
                && !visible::looked_of_thread(st, id, t)
            {
                let uber = *uber_resolved.get_or_insert_with(|| {
                    let ub = st.settings.get("uber.bot").map(String::as_str).unwrap_or("");
                    st.bots_nav.get(ub).map(|b| b.thread.as_str()).filter(|s| !s.is_empty())
                });
                visible::own_fast(st, id, uber, &mut kbuf)
            } else {
                false
            };
            if is_needs {
                let kind = if visible::wants_person_of_thread(st, id, t) {
                    if t.pending > 0 { NeedsKind::Approval } else { NeedsKind::Question }
                } else {
                    NeedsKind::Stopped
                };
                let title = if t.title.trim().is_empty() { id.clone() } else { t.title.clone() };
                needs.push(NeedsYouItem { id: id.clone(), title, kind, activity: t.activity });
            }
        }
        for sw in crate::sidebar::live_swarms(st) {
            if sw.working > 0 { working_count += sw.working; } else if sw.monitoring { working_count += 1; }
            if sw.asking || sw.need.is_some() {
                let title = if sw.title.trim().is_empty() { sw.id.clone() } else { sw.title.clone() };
                needs.push(NeedsYouItem { id: sw.nav, title, kind: NeedsKind::Question, activity: sw.activity });
            }
        }
        needs.sort_by(|a, b| {
            let rank = |k: NeedsKind| match k { NeedsKind::Approval => 0u8, NeedsKind::Question => 1u8, NeedsKind::Stopped => 2u8 };
            rank(a.kind).cmp(&rank(b.kind)).then_with(|| b.activity.cmp(&a.activity)).then_with(|| a.id.cmp(&b.id))
        });
        let total_needs_you = needs.len();
        needs.truncate(MAX_NEEDS_YOU_MENU);
        let enabled = enabled_from_setting(st.settings.get(SETTING_ENABLED).map(String::as_str));
        TrayStateSummary { working_count, needs_you: needs, total_needs_you, enabled }
    }

    #[test]
    fn state_summary_parity_and_bench_15k_threads() {
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/r","at":100}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.looked.since","value":"50000","at":50000}));

        // Populate 15,000 historical threads (below looked.since)
        for i in 0..15_000u64 {
            let id = format!("th-{i:05}");
            let at = 1000 + (i % 40_000);
            st.apply(&json!({"$":"ThreadCreated","id":id,"project":"p1","title":format!("T {i}"),"at":at}));
            if i % 10 == 0 {
                st.apply(&json!({"$":"TurnChanged","thread":id,"state":"failed","at":at + 1}));
            } else {
                st.apply(&json!({"$":"TurnChanged","thread":id,"state":"completed","at":at + 1}));
            }
        }

        // Add active/edge-case threads covering every status branch
        for (id, state, at) in [
            ("live-run", "running", 60_000u64),
            ("live-fail", "failed", 60_001),
            ("live-int", "interrupted", 60_002),
            ("live-carry", "interrupted", 60_003),
            ("live-cut", "interrupted", 60_004),
            ("live-ask", "completed", 60_005),
            ("live-pend", "completed", 60_006),
            ("live-bg", "completed", 60_007),
            ("live-task-parent", "completed", 60_008),
            ("live-task-child", "running", 60_009),
            ("live-del", "running", 60_010),
        ] {
            st.apply(&json!({"$":"ThreadCreated","id":id,"project":"p1","title":id,"at":at}));
            st.apply(&json!({"$":"TurnChanged","thread":id,"state":state,"at":at + 1}));
        }
        st.apply(&json!({"$":"SettingSet","key":"carry.wait.live-carry","value":"1","at":60_020}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.cut.live-cut","value":"1","at":60_021}));
        st.apply(&json!({"$":"AskOpened","id":"a1","thread":"live-ask","at":60_022}));
        st.apply(&json!({"$":"PendingChanged","thread":"live-pend","count":2,"at":60_023}));
        st.apply(&json!({"$":"SettingSet","key":"bg.live-bg","value":"1\tsh\trunning","at":60_024}));
        st.apply(&json!({"$":"TaskDelegated","task":"tk1","parent":"live-task-parent","child":"live-task-child","at":60_025}));
        st.apply(&json!({"$":"ThreadDeleted","id":"live-del","at":60_026}));

        // Check parity before and after settling / looking / closing ask
        assert_eq!(state_summary(&st), state_summary_full_scan_oracle(&st), "parity before transitions");
        st.apply(&json!({"$":"ThreadSettled","id":"live-fail","manual":true,"at":60_030}));
        assert_eq!(state_summary(&st), state_summary_full_scan_oracle(&st), "parity after settle");
        st.apply(&json!({"$":"SettingSet","key":"sidebar.looked.live-int","value":"60040","at":60_040}));
        assert_eq!(state_summary(&st), state_summary_full_scan_oracle(&st), "parity after looked");
        st.apply(&json!({"$":"AskClosed","id":"a1","at":60_050}));
        assert_eq!(state_summary(&st), state_summary_full_scan_oracle(&st), "parity after ask close");

        // Also test `sidebar.looked.since == 0` with thousands of settled historical threads and terminal tasks,
        // plus PebbleIndex rebuild parity.
        let mut st2 = State::new();
        st2.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/r","at":100}));
        for i in 0..15_000u64 {
            let id = format!("hist-{i:05}");
            let at = 1000 + i;
            st2.apply(&json!({"$":"ThreadCreated","id":id,"project":"p1","title":format!("H {i}"),"at":at}));
            if i % 10 == 0 {
                st2.apply(&json!({"$":"TurnChanged","thread":id,"state":"failed","at":at + 1}));
                st2.apply(&json!({"$":"ThreadSettled","id":id,"manual":false,"at":at + 2}));
            } else {
                st2.apply(&json!({"$":"TurnChanged","thread":id,"state":"completed","at":at + 1}));
            }
            if i < 5_000 {
                let tid = format!("tk-{i:05}");
                st2.apply(&json!({"$":"TaskDelegated","task":tid,"parent":id,"child":format!("c-{i:05}"),"at":at + 3}));
                st2.apply(&json!({"$":"TaskStateSet","task":tid,"state":"done","at":at + 4}));
            }
        }
        st2.apply(&json!({"$":"ThreadCreated","id":"open-fail","project":"p1","title":"Open Fail","at":50_000}));
        st2.apply(&json!({"$":"TurnChanged","thread":"open-fail","state":"failed","at":50_001}));
        st2.apply(&json!({"$":"ThreadCreated","id":"open-int","project":"p1","title":"Open Int","at":50_002}));
        st2.apply(&json!({"$":"TurnChanged","thread":"open-int","state":"interrupted","at":50_003}));
        assert_eq!(state_summary(&st2), state_summary_full_scan_oracle(&st2), "parity with looked_since=0 and 5k terminal tasks");
        st2.pebble = crate::state::pebble::PebbleIndex::rebuild_from(&st2);
        assert_eq!(state_summary(&st2), state_summary_full_scan_oracle(&st2), "parity after PebbleIndex::rebuild_from");

        // Microbenchmark at 15,000 threads + 5,000 terminal tasks with looked_since=0
        let iters = 200usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(state_summary_full_scan_oracle(&st2));
        }
        let full_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(state_summary(&st2));
        }
        let fast_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!(
            "BENCH Target #3 tray::state_summary (15,000 threads, 5k terminal tasks, looked_since=0, {iters} iters): full_scan={full_us:.1}us indexed={fast_us:.1}us speedup={:.1}x",
            full_us / fast_us.max(0.01)
        );
    }
}

