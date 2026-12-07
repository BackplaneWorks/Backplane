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

/// Derive a complete `TraySnapshot` purely from hub `State` and runtime health flags.
pub fn snapshot(
    st: &State,
    degraded: bool,
    degraded_reason: String,
    safe_mode: bool,
    listen: &str,
    tailnet_url: Option<&str>,
    supervised: bool,
) -> TraySnapshot {
    let mut working_count = 0usize;
    let mut needs: Vec<NeedsYouItem> = Vec::new();

    for (id, t) in &st.threads {
        if t.deleted || st.run_hidden(id) {
            continue;
        }
        // Swarm member threads are represented by their swarm row below.
        if visible::swarm_member(st, id) {
            continue;
        }
        let w = visible::status(st, id);
        if matches!(w, "running" | "monitoring") {
            working_count += 1;
        }
        let is_needs = visible::needs_you(
            w,
            visible::own(st, id),
            visible::looked(st, id),
            visible::settled(st, id),
        );
        if is_needs {
            let kind = if visible::wants_person(st, id) {
                if t.pending > 0 { NeedsKind::Approval } else { NeedsKind::Question }
            } else {
                NeedsKind::Stopped
            };
            let title = if t.title.trim().is_empty() { id.clone() } else { t.title.clone() };
            needs.push(NeedsYouItem { id: id.clone(), title, kind, activity: t.activity });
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

    let status = if safe_mode || degraded {
        TrayStatus::Error
    } else if total_needs_you > 0 {
        TrayStatus::NeedsYou
    } else if working_count > 0 {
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

    let enabled = enabled_from_setting(st.settings.get(SETTING_ENABLED).map(String::as_str));

    TraySnapshot {
        status,
        working_count,
        needs_you: needs,
        total_needs_you,
        degraded,
        degraded_reason,
        safe_mode,
        url_label,
        enabled,
        supervised,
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
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sanitize_strips_markdown_urls_and_truncates_long_titles() {
        assert_eq!(
            sanitize_title("**Fix** `auth` in [PR #42](https://github.com/org/repo/pull/42)", 44),
            "Fix auth in PR #42"
        );
        assert_eq!(
            sanitize_title("Check https://example.com/very/long/path?token=abc&x=1 please", 44),
            "Check example.com please"
        );
        let long = "Investigate intermittent SPI DMA underrun on STM32H743 rev V when running high-speed ADC capture alongside USB HS bulk transfers";
        let out = sanitize_title(long, 44);
        assert!(out.chars().count() <= 44, "got {} chars: {out:?}", out.chars().count());
        assert!(out.ends_with('…'), "expected ellipsis: {out:?}");
        assert!(!out.contains('\n'));
        assert_eq!(sanitize_title("   \n\t  ", 44), "Untitled thread");
    }

    #[test]
    fn menu_prefixes_needs_you_caps_at_five_and_warns_on_stop() {
        let needs: Vec<NeedsYouItem> = (1..=7)
            .map(|i| NeedsYouItem {
                id: format!("t{i}"),
                title: format!("**Task {i}** with https://example.com/a/b/c"),
                kind: if i <= 2 { NeedsKind::Approval } else if i <= 5 { NeedsKind::Question } else { NeedsKind::Stopped },
                activity: 100 + i as u64,
            })
            .collect();
        let snap = TraySnapshot {
            status: TrayStatus::NeedsYou,
            working_count: 2,
            needs_you: needs[..5].to_vec(),
            total_needs_you: 7,
            degraded: false,
            degraded_reason: String::new(),
            safe_mode: false,
            url_label: "https://box.tailnet.ts.net".into(),
            enabled: true,
            supervised: true,
        };
        assert_eq!(snap.status_line(), "Backplane · 2 working · 7 needs you");
        let items = snap.menu_items();
        assert_eq!(items[0], MenuItem::Header("Backplane · 2 working · 7 needs you".into()));
        assert_eq!(
            items[1],
            MenuItem::Action {
                id: MenuAction::OpenUrl("https://box.tailnet.ts.net".into()),
                label: "Open box.tailnet.ts.net".into(),
                enabled: true,
            }
        );
        assert!(items.iter().any(|m| matches!(m, MenuItem::Action { label, .. } if label.starts_with("Approve: "))));
        assert!(items.iter().any(|m| matches!(m, MenuItem::Action { label, .. } if label.starts_with("Question: "))));
        assert!(items.iter().any(|m| matches!(m, MenuItem::Action { label, .. } if label == "2 more…")));
        assert!(items.iter().any(|m| matches!(m, MenuItem::Action { label, .. } if label == "Settings…")));
        let expected_hide = if cfg!(target_os = "macos") { "Hide menu bar icon" } else { "Hide tray icon" };
        assert!(items.iter().any(|m| matches!(m, MenuItem::Action { label, .. } if label == expected_hide)));
        assert!(items.iter().any(|m| matches!(m, MenuItem::Action { label, .. } if label == "Restart hub (stops 2 running)")));
        assert!(items.iter().any(|m| matches!(m, MenuItem::Action { label, .. } if label == "Quit Backplane (stops 2 running)")));
        for item in &items {
            if let MenuItem::Action { label, .. } = item {
                assert!(!label.contains("**"), "raw md in {label:?}");
                assert!(!label.contains("https://"), "raw url in {label:?}");
            }
        }
    }

    #[test]
    fn snapshot_derives_idle_working_needs_and_degraded_with_counts() {
        let mut st = State::new();
        let idle = snapshot(&st, false, String::new(), false, "127.0.0.1:3799", None, false);
        assert_eq!(idle.status, TrayStatus::Idle);
        assert_eq!(idle.status_line(), "Backplane · Idle");
        assert!(idle.url_label.is_empty(), "loopback URL should not be shown as dead subtitle");
        assert!(idle.enabled);

        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Build firmware","at":10}));
        st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"running","at":11}));
        let working = snapshot(&st, false, String::new(), false, "127.0.0.1:3799", None, false);
        assert_eq!(working.status, TrayStatus::Working);
        assert_eq!(working.working_count, 1);
        assert_eq!(working.status_line(), "Backplane · 1 working");

        st.apply(&json!({"$":"AskOpened","id":"a1","thread":"t1","at":12}));
        let needs = snapshot(&st, false, String::new(), false, "127.0.0.1:3799", Some("https://bp.ts.net"), true);
        assert_eq!(needs.status, TrayStatus::NeedsYou);
        assert_eq!(needs.total_needs_you, 1);
        assert_eq!(needs.needs_you[0].id, "t1");
        assert_eq!(needs.url_label, "https://bp.ts.net");
        assert_eq!(needs.tooltip(), "Backplane · 1 needs you\nhttps://bp.ts.net");

        let err = snapshot(&st, true, "Unavailable: agents".into(), false, "127.0.0.1:3799", None, false);
        assert_eq!(err.status, TrayStatus::Error);
        assert_eq!(err.status_line(), "Backplane · Degraded · 1 needs you");
        assert_eq!(err.health_subtitle().as_deref(), Some("Unavailable: agents"));

        st.apply(&json!({"$":"SettingSet","key":"tray.enabled","value":"off","at":13}));
        let off = snapshot(&st, false, String::new(), false, "127.0.0.1:3799", None, false);
        assert!(!off.enabled);
    }
}
