//! Codex (`codex exec --json`): one process per turn, its lines in "Codex shapes".
//! Grok, Muse, OpenCode, Antigravity, Pi and Oh My Pi report in the same shapes through their own adapters.
use serde_json::{json, Value};
use super::lines::{hub_id, n, s, tool_summary, Cx, Fx};

// Match the Claude MCP allowance for hub tools. External servers keep their own timeouts.
const TOOL_TIMEOUT_SEC: u64 = 86_400;

fn setting(k: String, v: String, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }
pub fn sandbox_for(runtime: &str, resume: bool) -> Vec<String> {
    match (runtime, resume) {
        ("full-access" | "", _) => vec!["--dangerously-bypass-approvals-and-sandbox".into()],
        ("approval-required", false) => vec!["-s".into(), "read-only".into()],
        ("approval-required", true) => vec!["-c".into(), "sandbox_mode=read-only".into()],
        (_, false) => vec!["-s".into(), "workspace-write".into()],
        (_, true) => vec!["-c".into(), "sandbox_mode=workspace-write".into()],
    }
}
pub struct ArgsIn<'a> { pub model: &'a str, pub session: &'a str, /** go on in a copy of `session`, which takes this turn's speed (providers/codex_tier.rs) */ pub fork: bool, pub runtime: &'a str, pub effort: &'a str, pub think: bool, pub images: &'a [String], pub mcp_url: &'a str, pub pcbparts: &'a str, pub prompt: &'a str, /** the list's servers (mcpx gen::codex) */ pub extra: &'a [String], pub denied: super::providers::Denied }
/// The env var the Codex process carries the thread's MCP key in.
pub const BEARER_VAR: &str = "BACKPLANE_MCP_BEARER_TOKEN";
/// `url?k=KEY` as (`url`, `KEY`); no key: (url, "").
pub fn split_key(url: &str) -> (&str, &str) { match url.split_once("?k=") { Some((u, k)) => (u, k), None => (url, "") } }
/// What Codex's env carries for the thread's MCP key (nothing when the url has none).
pub fn bearer_env(url: &str) -> Vec<(String, String)> { let k = split_key(url).1; if k.is_empty() { vec![] } else { vec![(BEARER_VAR.to_string(), k.to_string())] } }
/// Resolves the `CODEX_HOME` directory where Backplane writes its per-turn profile file (`bp-<unique>.config.toml`), on every OS.
/// Must match the `CODEX_HOME` that `proc::spawn_with` hands to `codex`:
/// - Named account (`acct_codex_home` from `acct_env`): that account's `CODEX_HOME` (restored after `STORE_ENV` scrub).
/// - Test mode (stand-in agents): empty so the driver falls back to `proc::run_dir`.
/// - Side-by-side person mode: `<person_home>/.codex`.
/// - Default login: `<user_home>/.codex` — never an inherited `$CODEX_HOME`, because `proc::spawn_with` strips
///   `STORE_ENV` (including `CODEX_HOME`) before spawning default-login agents so they use the user's default login.
pub fn resolve_codex_home(
    acct_codex_home: Option<&str>,
    test_mode: bool,
    person: bool,
    person_home: Option<&std::path::Path>,
    user_home: &str,
) -> String {
    if let Some(dir) = acct_codex_home.filter(|d| !d.is_empty()) { return dir.to_string() }
    if test_mode { return String::new() }
    if person { return person_home.map(|h| h.join(".codex").to_string_lossy().into_owned()).unwrap_or_default() }
    if user_home.is_empty() { return String::new() }
    std::path::Path::new(user_home).join(".codex").to_string_lossy().into_owned()
}
/// Codex MCP approval policy for Backplane's own MCP server (`mcp_servers.backplane`):
/// Backplane enforces its own approval gates server-side, while `codex exec` has no interactive terminal
/// prompt and otherwise cancels MCP tool calls ("interactive approval is unavailable in exec mode").
/// In `approval-required` (`read-only`) threads, `"writes"` still lets read-only tools annotated with
/// `readOnlyHint: true` (e.g. `solidcraft_status`) run without failing while blocking mutating tools.
pub fn backplane_mcp_approval(runtime: &str) -> &'static str {
    if runtime == "approval-required" { "writes" } else { "approve" }
}
/// Whether `e` is an explicit Codex `model_reasoning_effort` value.
/// Accepts any valid lowercase token advertised by Codex CLI (`low`, `medium`, `high`, `xhigh`, `max`,
/// `ultra`, `persistent`, or future harness-defined levels) while leaving empty / `"auto"` / `"default"` /
/// `"off"` to Codex's own configured default and rejecting unsafe tokens.
pub fn effort_ok(e: &str) -> bool {
    !matches!(e, "" | "auto" | "default" | "off") && crate::present::keys::is_valid_effort(e)
}
/// Codex profile TOML (`$CODEX_HOME/<profile>.config.toml`): carries `developer_instructions`, reasoning settings,
/// and all MCP server configs off the command line so argv stays tiny on every OS (never Windows' 32K limit, nor Linux's
/// 128 KiB a single argument may hold: E2BIG).
pub fn profile_toml(a: &ArgsIn) -> String {
    let mut lines: Vec<String> = vec![];
    // what a company's policy takes away. No writes is Codex's read-only sandbox (`args_with_profile`), and `never`: it cannot ask to leave it, nor can a reviewer
    // of the person's own config let it. One tool of Codex's both searches the web and opens pages, so either rule takes it.
    if a.denied.write { lines.push("approval_policy = \"never\"".into()); }
    if a.denied.search || a.denied.fetch { lines.push("web_search = \"disabled\"".into()); }
    if a.denied.shell { lines.push("features.shell_tool = false".into()); }
    if effort_ok(a.effort) { lines.push(format!("model_reasoning_effort = {}", Value::String(a.effort.into()))); }
    if a.think { lines.push("model_reasoning_summary = \"detailed\"".into()); }
    // Never load Codex's built-in ChatGPT Apps/Connectors (`codex_apps`: Gmail, Calendar, etc.):
    // under full-access / --dangerously-bypass-approvals-and-sandbox they bypass Backplane's approval gates.
    lines.push("features.apps = false".into());
    // the key is not in argv or the config file (F-009): the bare endpoint here, the key in the env var Codex sends as `Authorization: Bearer` (`bearer_env`)
    lines.push(format!("mcp_servers.backplane.url = {}", Value::String(split_key(a.mcp_url).0.into())));
    lines.push(format!("mcp_servers.backplane.bearer_token_env_var = \"{BEARER_VAR}\""));
    lines.push(format!("mcp_servers.backplane.default_tools_approval_mode = \"{}\"", backplane_mcp_approval(a.runtime)));
    // a long kicad_edit (a route, a plan_apply) runs past Codex's 60 s default for one tool call: the hub's tools bound themselves
    lines.push(format!("mcp_servers.backplane.tool_timeout_sec = {}", TOOL_TIMEOUT_SEC));
    if !a.pcbparts.is_empty() {
        // at the hub's own address it takes the thread's key, as `backplane` does: by the env var, never written here
        let (url, key) = split_key(a.pcbparts);
        lines.push(format!("mcp_servers.pcbparts.url = {}", Value::String(url.into())));
        if !key.is_empty() { lines.push(format!("mcp_servers.pcbparts.bearer_token_env_var = \"{BEARER_VAR}\"")); }
        lines.push(format!("mcp_servers.pcbparts.default_tools_approval_mode = \"{}\"", backplane_mcp_approval(a.runtime)));
    }
    let mut i = 0;
    while i < a.extra.len() {
        if a.extra[i] == "-c" && i + 1 < a.extra.len() {
            if let Some((k, v)) = a.extra[i + 1].split_once('=') { lines.push(format!("{k} = {v}")); }
            i += 2;
        } else { i += 1; }
    }
    if !a.prompt.is_empty() { lines.push(format!("developer_instructions = {}", Value::String(a.prompt.into()))); }
    lines.join("\n") + "\n"
}
/// Codex.args: head (fresh, resume or fork), sandbox, model, images, with a profile file (`-p <profile>`, [`profile_toml`]) and the prompt on
/// stdin (`-`): instructions, MCP configs, and the prompt/handoff stay completely off argv. Any non-`-c` extra flags stay on argv.
pub fn args_with_profile(a: &ArgsIn, profile: &str) -> Vec<String> {
    let mut v: Vec<String> = vec!["exec".into()];
    if !profile.is_empty() { v.push("-p".into()); v.push(profile.into()); }
    if a.session.is_empty() { v.extend(["--json".into(), "--skip-git-repo-check".into()]); }
    else { v.extend([if a.fork { "fork" } else { "resume" }.into(), a.session.into(), "--json".into(), "--skip-git-repo-check".into()]); }
    v.extend(sandbox_for(if a.denied.write { "approval-required" } else { a.runtime }, !a.session.is_empty()));
    if !a.model.is_empty() { v.push("-m".into()); v.push(a.model.into()) }
    for i in a.images { v.push("--image".into()); v.push(i.clone()) }
    let mut i = 0;
    while i < a.extra.len() {
        if a.extra[i] == "-c" && i + 1 < a.extra.len() { i += 2; }
        else { v.push(a.extra[i].clone()); i += 1; }
    }
    v.push("-".into()); v
}
/// Cap on an MCP tool call's logged summary or error message (characters), matching `bg_outcome` / driver error bounds.
const MCP_SUMMARY_MAX: usize = 600;
/// Cap on `server` / `tool` identifier lengths in `mcp_kind`.
const MCP_IDENT_MAX: usize = 128;
/// Bounded prefix (characters) scanned by `scrub_mcp_text` before clipping, so oversized lines stay O(1)
/// while credentials crossing `MCP_SUMMARY_MAX` are scrubbed completely before truncation.
const MCP_SCRUB_SCAN_MAX: usize = 4096;

fn clip_summary(text: &str, max: usize) -> String {
    if max == 0 { return String::new() }
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_none() { return head }
    let cut: String = head.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

fn clean_ident(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MCP_IDENT_MAX)
        .collect()
}

/// Scrub credentials from an MCP tool summary or error text (case-insensitive, word-bounded, O(1)-bounded):
/// URL userinfo (`://user:pass@`), `Bearer` tokens, sensitive `key=value` / `"key": "value"` / `--flag value`
/// / `Authorization:` / `Cookie:` / `-u user:pass`, JWTs, and long known token prefixes (`sk-`, `ghp_`, `AKIA`, etc.)
/// without mangling ordinary paths such as `/boards/sk-demo/main.kicad_pcb` or non-secret names like `monkey=1`.
fn scrub_mcp_text(text: &str) -> String {
    const AUTH_KEYS: &[&str] = &["authorization", "cookie"];
    const KV_KEYS: &[&str] = &[
        "x-amz-security-token", "x-amz-signature", "x-amz-credential",
        "x-goog-signature", "x-goog-credential",
        "access_token", "refresh_token", "id_token", "auth_token", "session_token", "csrf_token",
        "api_key", "apikey", "api-key", "access_key", "secret_key", "private_key", "signing_key",
        "client_secret", "webhook_secret",
        "credential", "credentials", "signature", "password", "passwd", "secret", "token", "key", "pwd", "sig", "auth",
    ];
    // Keys safe to redact after an unquoted `:` in prose/logs without eating ordinary prose like `auth: failed` or `key: missing`.
    const COLON_KEYS: &[&str] = &[
        "x-amz-security-token", "x-amz-signature", "x-amz-credential",
        "x-goog-signature", "x-goog-credential",
        "access_token", "refresh_token", "id_token", "auth_token", "session_token", "csrf_token",
        "api_key", "apikey", "api-key", "access_key", "secret_key", "private_key", "signing_key",
        "client_secret", "webhook_secret",
        "credential", "credentials", "signature", "password", "passwd", "secret", "token",
    ];
    const PREFIXES: &[&str] = &["github_pat_", "sk-", "ghp_", "gho_", "ghs_", "ghu_", "xoxb-", "xoxp-", "AKIA", "AIza"];
    const PREFIX_MIN_TAIL: usize = 10;

    let mut it = text.chars();
    let cs: Vec<char> = it.by_ref().take(MCP_SCRUB_SCAN_MAX).collect();
    let truncated_scan = it.next().is_some();
    let low: Vec<char> = cs.iter().map(|c| c.to_ascii_lowercase()).collect();
    let len = cs.len();
    let starts_low = |pos: usize, pat: &str| {
        let mut j = pos;
        for pc in pat.chars() {
            if low.get(j) != Some(&pc) { return false }
            j += 1;
        }
        true
    };
    let starts_exact = |pos: usize, pat: &str| {
        let mut j = pos;
        for pc in pat.chars() {
            if cs.get(j) != Some(&pc) { return false }
            j += 1;
        }
        true
    };
    let is_val_stop = |c: char| c.is_whitespace() || matches!(c, '&' | ';' | ',' | ')' | ']' | '}' | '>' | '"' | '\'');
    let consume_quoted = |pos: usize| -> (usize, bool) {
        let q = cs[pos];
        let mut j = pos + 1;
        while j < len {
            if cs[j] == '\\' && j + 1 < len { j += 2; continue }
            if cs[j] == q { return (j + 1, true) }
            j += 1;
        }
        (len, false)
    };
    let consume_token = |mut pos: usize| -> usize {
        while pos < len && !is_val_stop(cs[pos]) { pos += 1; }
        pos
    };
    let consume_value = |pos: usize, out: &mut String| -> usize {
        if pos < len && matches!(cs[pos], '"' | '\'') {
            let q = cs[pos];
            let (end, closed) = consume_quoted(pos);
            out.push(q);
            out.push('…');
            if closed { out.push(q); }
            end
        } else {
            let end = consume_token(pos);
            out.push('…');
            end
        }
    };

    let mut out = String::with_capacity(cs.len().min(MCP_SUMMARY_MAX + 64));
    let mut i = 0;
    while i < len {
        // 1. URL userinfo: `scheme://user:pass@host` -> `scheme://…@host`
        if i > 0 && cs[i - 1].is_ascii_alphanumeric() && starts_exact(i, "://") {
            out.push_str("://");
            i += 3;
            let mut j = i;
            let mut at_pos = None;
            while j < len && !cs[j].is_whitespace() && !matches!(cs[j], '/' | '?' | '#' | '"' | '\'' | ')' | ']' | '>') {
                if cs[j] == '@' { at_pos = Some(j); }
                j += 1;
            }
            if let Some(at) = at_pos {
                out.push('…');
                i = at;
            }
            continue;
        }

        let boundary = i == 0 || !cs[i - 1].is_ascii_alphanumeric();

        // 2. Standalone `Bearer <token>` (case-insensitive)
        if boundary && starts_low(i, "bearer") && i + 6 < len && matches!(cs[i + 6], ' ' | '\t') {
            for &c in &cs[i..i + 6] { out.push(c); }
            let mut j = i + 6;
            while j < len && matches!(cs[j], ' ' | '\t') { out.push(cs[j]); j += 1; }
            if j < len {
                i = consume_value(j, &mut out);
                continue;
            }
        }

        // 3. `-u user:pass` / `--user user:pass` CLI credentials (only when value contains `:`)
        if boundary && ((starts_exact(i, "-u") && i + 2 < len && matches!(cs[i + 2], ' ' | '\t'))
            || (starts_low(i, "--user") && i + 6 < len && matches!(cs[i + 6], ' ' | '\t' | '=')))
        {
            let klen = if cs[i + 1] == 'u' { 2 } else { 6 };
            let mut j = i + klen;
            while j < len && matches!(cs[j], ' ' | '\t' | '=') { j += 1; }
            if j < len {
                let has_colon = if matches!(cs[j], '"' | '\'') {
                    let (e, _) = consume_quoted(j);
                    cs[j + 1..e].contains(&':')
                } else {
                    let e = consume_token(j);
                    cs[j..e].contains(&':')
                };
                if has_colon {
                    for &c in &cs[i..j] { out.push(c); }
                    i = consume_value(j, &mut out);
                    continue;
                }
            }
        }

        // 4. `Authorization` / `Cookie` headers or assignments (`Authorization: Basic ...`, `"authorization": "..."`, `COOKIE=...`)
        if boundary {
            if let Some(&k) = AUTH_KEYS.iter().find(|&&k| starts_low(i, k)) {
                let k_end = i + k.len();
                let open_q = (i > 0 && matches!(cs[i - 1], '"' | '\'')).then(|| cs[i - 1]);
                let mut j = k_end;
                let quoted_key = open_q.is_some_and(|q| cs.get(j) == Some(&q));
                if quoted_key { j += 1; }
                while j < len && matches!(cs[j], ' ' | '\t') { j += 1; }
                if j < len && matches!(cs[j], ':' | '=') {
                    j += 1;
                    while j < len && matches!(cs[j], ' ' | '\t') { j += 1; }
                    for &c in &cs[i..j] { out.push(c); }
                    if j < len && matches!(cs[j], '"' | '\'') {
                        i = consume_value(j, &mut out);
                    } else if k == "cookie" {
                        // Cookie headers carry semicolon-separated (and optionally quoted) `name="val"; name2=val2` pairs:
                        // consume the entire header through CR/LF (or the enclosing quote if wrapped like `-H "Cookie: ..."`).
                        let mut end = j;
                        while end < len && !matches!(cs[end], '\n' | '\r') {
                            if let Some(q) = open_q {
                                if cs[end] == '\\' && end + 1 < len { end += 2; continue }
                                if cs[end] == q { break }
                            }
                            end += 1;
                        }
                        out.push('…');
                        i = end;
                    } else {
                        // Consume scheme + token (e.g. `Basic abc==`, `Bearer xyz`) or header value up to delimiter.
                        let mut end = j;
                        while end < len && !matches!(cs[end], '\n' | '\r' | ',' | ';' | '}' | ']' | ')' | '"' | '\'') {
                            if cs[end].is_whitespace() {
                                let mut next = end;
                                while next < len && matches!(cs[next], ' ' | '\t') { next += 1; }
                                // Keep going across one space only if the first word was an auth scheme (`Bearer`, `Basic`, `Token`, `Digest`).
                                let word: String = low[j..end].iter().collect();
                                if matches!(word.as_str(), "bearer" | "basic" | "token" | "digest") && next < len {
                                    end = consume_token(next);
                                }
                                break;
                            }
                            end += 1;
                        }
                        out.push('…');
                        i = end;
                    }
                    continue;
                }
            }

            // 5. Sensitive key-value pairs (`key=val`, `API_KEY="val"`, `"password": "val"`, `--password val`)
            if let Some(&k) = KV_KEYS.iter().find(|&&k| starts_low(i, k)) {
                let k_end = i + k.len();
                let open_q = (i > 0 && matches!(cs[i - 1], '"' | '\'')).then(|| cs[i - 1]);
                let mut j = k_end;
                let quoted_key = open_q.is_some_and(|q| cs.get(j) == Some(&q));
                if quoted_key { j += 1; }
                let ws_start = j;
                while j < len && matches!(cs[j], ' ' | '\t') { j += 1; }
                let is_eq = j < len && cs[j] == '=';
                let is_colon = j < len && cs[j] == ':' && (quoted_key || COLON_KEYS.contains(&k));
                let is_cli_flag = !quoted_key && !is_eq && !is_colon
                    && i >= 2 && cs[i - 2] == '-' && cs[i - 1] == '-'
                    && j > ws_start && j < len && cs[j] != '-';
                if is_eq || is_colon {
                    j += 1;
                    while j < len && matches!(cs[j], ' ' | '\t') { j += 1; }
                    // Avoid scrubbing null/boolean JSON values like `"token": null` or `"secret": false`.
                    let is_json_null_or_bool = is_colon && (starts_low(j, "null") || starts_low(j, "true") || starts_low(j, "false"));
                    if j < len && !is_json_null_or_bool {
                        for &c in &cs[i..j] { out.push(c); }
                        i = consume_value(j, &mut out);
                        continue;
                    }
                } else if is_cli_flag {
                    for &c in &cs[i..j] { out.push(c); }
                    i = consume_value(j, &mut out);
                    continue;
                }
            }
        }

        // 6. Long known API token prefixes (`sk-...`, `ghp_...`, `AKIA...`, `AIza...`), never consuming `/`
        if i == 0 || (!cs[i - 1].is_ascii_alphanumeric() && cs[i - 1] != '_') {
            if let Some(&p) = PREFIXES.iter().find(|&&p| starts_exact(i, p)) {
                let mut end = i + p.len();
                while end < len && (cs[end].is_ascii_alphanumeric() || matches!(cs[end], '_' | '-' | '.')) {
                    end += 1;
                }
                if end - (i + p.len()) >= PREFIX_MIN_TAIL {
                    out.push_str(p);
                    out.push('…');
                    i = end;
                    continue;
                }
            }
            // 7. Compact JWT (`eyJ<hdr>.eyJ<pay>.<sig>`)
            if starts_exact(i, "eyJ") {
                let mut end = i;
                let mut dots = 0usize;
                while end < len && (cs[end].is_ascii_alphanumeric() || matches!(cs[end], '_' | '-' | '.')) {
                    if cs[end] == '.' { dots += 1; }
                    end += 1;
                }
                if dots == 2 && end - i >= 24 {
                    out.push_str("eyJ…");
                    i = end;
                    continue;
                }
            }
        }

        out.push(cs[i]);
        i += 1;
    }

    if truncated_scan && out.chars().count() < MCP_SUMMARY_MAX {
        out.push('…');
    }
    out
}

/// Format an MCP tool call's `kind` (`mcp__<server>__<tool>`), matching Claude's `tool_use` convention so
/// `present::thread::shown_name` resolves `mcp__backplane__*` and `mcp__pcbparts__*`. If `tool` already carries
/// a valid `mcp__<server>__<name>` prefix, keep it verbatim rather than double-prefixing.
fn mcp_kind(it: &Value) -> String {
    let server = clean_ident(s(it, "server"));
    let tool = clean_ident(s(it, "tool"));
    let already_prefixed = tool
        .strip_prefix("mcp__")
        .and_then(|r| r.split_once("__"))
        .is_some_and(|(sv, tl)| !sv.is_empty() && !tl.is_empty());
    if already_prefixed {
        tool
    } else if !server.is_empty() && !tool.is_empty() {
        format!("mcp__{server}__{tool}")
    } else if !tool.is_empty() {
        tool
    } else {
        "tool".to_string()
    }
}

fn mcp_error(it: &Value) -> Option<String> {
    let status = s(it, "status").trim();
    let err = it.get("error").filter(|e| match e {
        Value::Null | Value::Bool(false) => false,
        Value::Number(num) => num.as_u64() != Some(0) && num.as_i64() != Some(0),
        Value::String(t) => !t.trim().is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        Value::Bool(true) => true,
    });
    let result_err = it
        .get("result")
        .is_some_and(|r| r.get("isError").or_else(|| r.get("is_error")).and_then(Value::as_bool) == Some(true));
    let failed_status = matches!(status, "failed" | "error" | "cancelled" | "canceled" | "declined");
    if !failed_status && err.is_none() && !result_err { return None }
    let raw = err
        .and_then(|e| match e {
            Value::String(t) => Some(t.trim()).filter(|m| !m.is_empty()),
            Value::Object(_) => e
                .get("message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .or_else(|| e.get("error").and_then(Value::as_str).map(str::trim).filter(|m| !m.is_empty())),
            _ => None,
        })
        .unwrap_or(match status {
            "cancelled" | "canceled" => "MCP tool call cancelled",
            "declined" => "MCP tool call declined",
            _ => "MCP tool call failed",
        });
    Some(clip_summary(&scrub_mcp_text(raw), MCP_SUMMARY_MAX))
}

fn mcp_summary(kind: &str, it: &Value) -> String {
    let parsed;
    let args = match it.get("arguments") {
        Some(Value::String(raw)) if matches!(raw.trim().as_bytes().first(), Some(b'{' | b'[')) => {
            parsed = serde_json::from_str::<Value>(raw.trim()).unwrap_or(Value::Null);
            &parsed
        }
        Some(v) => v,
        None => &Value::Null,
    };
    let raw = tool_summary(kind, args);
    if raw == kind || raw.trim().is_empty() {
        String::new()
    } else {
        clip_summary(&scrub_mcp_text(raw.trim()), MCP_SUMMARY_MAX)
    }
}

/// Codex.kind: the line types read (others are ignored).
fn todo_data(it: &Value) -> String {
    let xs: Vec<Value> = it.get("items").and_then(Value::as_array).map(|a| a.iter().enumerate().map(|(i, x)| {
        let st = if x.get("completed").and_then(Value::as_bool).unwrap_or(false) { "completed" } else { let t = s(x, "status"); if t == "completed" || t == "in_progress" { t } else { "pending" } };
        json!({"id":(i + 1).to_string(),"text":s(x, "text"),"form":"","status":st}) }).collect()).unwrap_or_default();
    Value::Array(xs).to_string()
}

impl Cx {
    /// Turn.codex: a turn.completed's usage once (by session and totals), against the session's totals before it.
    fn codex_usage(&mut self, o: &Value, provider: &str, model: &str, at: u64, out: &mut Vec<Value>) {
        let u = o.get("usage").unwrap_or(&Value::Null);
        if u.get("output_tokens").is_none() { return }
        // the model the provider says ran the turn, when it says (grok's `_meta.modelId`), else the thread's
        let model = u.get("model").and_then(Value::as_str).filter(|m| !m.is_empty()).unwrap_or(model);
        // ACP's usage is the turn's own, not the session's running totals: counted as it is, the totals' basis untouched
        if u.get("turn").and_then(Value::as_bool) == Some(true) {
            let (ci, cc, cw, co, ct) = (n(u, "input_tokens"), n(u, "cached_input_tokens"), n(u, "cache_write_input_tokens"), n(u, "output_tokens"), n(u, "reasoning_output_tokens"));
            let key = format!("t:{}:{at}:{ci}/{co}", self.session); if key == self.tok_key { return }
            // input counts its cached part (Codex's shape); more cached than input can only mean an agent that counted them apart
            let input = if cc > ci { ci } else { ci - cc };
            let model = if model.is_empty() { "default" } else { model };
            let est = super::prices::estimate(model, input, cc, cw, co);
            out.push(json!({"$":"TurnUsage","thread":self.thread,"provider":provider,"model":model,"key":key,
                "input":input,"cread":cc,"cwrite":cw,"output":co,"reasoning":ct,"cost":est.unwrap_or(0),"known":format!("irwo{}{}", if u.get("reasoning_output_tokens").is_some() { "t" } else { "" }, if est.is_some() { "ce" } else { "" }),"at":at}));
            self.tok_key = key; return
        }
        let (ci, cc, cw, co, ct) = (n(u, "input_tokens"), n(u, "cached_input_tokens"), n(u, "cache_write_input_tokens"), n(u, "output_tokens"), n(u, "reasoning_output_tokens"));
        let se = self.session.clone(); let key = format!("x:{se}:{ci}/{co}");
        if key == self.tok_key { return }
        if !self.tok_epoch_set { self.tok_epoch_set = true; out.push(setting("tok.epoch".into(), "1".into(), at)) }
        if !self.tok_recount_set { self.tok_recount_set = true; out.push(setting("tok.recount".into(), "b".into(), at)) }
        let cost = lines_nusd(u.get("cost_usd"));
        let pre = format!("x:{se}:"); let seen = self.tok_basis.starts_with(&pre);
        let was: Vec<u64> = if seen { self.tok_basis[pre.len()..].split('/').map(super::lines::num).collect() } else { vec![] };
        let w = |i: usize| was.get(i).copied().unwrap_or(0);
        let basis = format!("x:{se}:{}", [ci, cc, cw, co, ct, cost].iter().map(u64::to_string).collect::<Vec<_>>().join("/"));
        let model = if model.is_empty() { "default" } else { model };
        if !seen {
            out.push(json!({"$":"TurnUsage","thread":self.thread,"provider":provider,"model":model,"key":key,"input":0,"cread":0,"cwrite":0,"output":0,"reasoning":0,"cost":0,"known":"","basis":basis,"at":at}));
        } else {
            let up = ci >= w(0) && cc >= w(1) && cw >= w(2) && co >= w(3) && ct >= w(4);
            let d = |i: usize, v: u64| if up { v - w(i) } else { v };
            let hascost = u.get("cost_usd").is_some();
            let (di, dc) = (d(0, ci), d(1, cc));
            // input counts its cached part (Codex's shape); more cached than input means an agent that counted them apart
            let (input, cread, cwrite, output) = (if dc > di { di } else { di - dc }, dc, d(2, cw), d(3, co));
            // no cost said: the model's API rate from the price table (agents/prices.rs), marked an estimate; else unpriced
            let est = if hascost { None } else { super::prices::estimate(model, input, cread, cwrite, output) };
            out.push(json!({"$":"TurnUsage","thread":self.thread,"provider":provider,"model":model,"key":key,
                "input":input,"cread":cread,"cwrite":cwrite,"output":output,"reasoning":d(4, ct),"cost":if hascost { d(5, cost) } else { est.unwrap_or(0) },
                "known":format!("irwo{}{}", if u.get("reasoning_output_tokens").is_some() { "t" } else { "" }, if hascost { "c" } else if est.is_some() { "ce" } else { "" }),"basis":basis,"at":at}));
        }
        self.tok_key = key; self.tok_basis = basis;
    }

    /// Codex.line.k (Hub.agent_line for a Codex-shaped provider). `provider` and `model` are the thread's; `seq` numbers this thread's ids.
    pub fn codex_line(&mut self, o: &Value, provider: &str, model: &str, at: u64) -> Fx {
        let th = self.thread.clone(); let mut fx = Fx::default(); let out = &mut fx.events;
        match s(o, "type") {
            "thread.started" => {
                self.commands.clear(); // another process: it counts its items from 0 again
                let sid = s(o, "thread_id"); let same = self.session == sid;
                if !same { out.push(json!({"$":"SessionSet","id":th,"session":sid,"at":at})); self.session = sid.to_string(); } // Claude.init.k only; Codex adds no c:0 basis or speed reset
                // where this process's running totals start: a fork's at its source's (counted from 0, the whole conversation would be this turn's usage), a resumed
                // one's where the last turn left them. Not counted here (another account's conversation was, since): what its rollout says (providers/codex_tier.rs),
                // and where that is not known this turn is the baseline
                let (from, totals) = (s(o, "forked_from"), s(o, "totals")); let was = self.tok_basis.strip_prefix(&format!("x:{}:", if from.is_empty() { sid } else { from }));
                let start = match was { Some(_) if same => None, Some(w) => Some(w), None if !totals.is_empty() => Some(totals), None if same || !from.is_empty() => None, None => Some("0/0/0/0/0") };
                if let Some(b) = start.map(|w| format!("x:{sid}:{w}")) { self.tok_basis = b.clone(); out.push(setting(format!("tok.basis.{th}"), b, at)) }
            }
            "item.completed" => {
                let it = o.get("item").unwrap_or(&Value::Null); self.seq += 1; let seq = self.seq; let id = s(it, "id");
                match s(it, "type") {
                    "agent_message" => { out.push(json!({"$":"MessagePosted","thread":th,"msg":if id.is_empty() { hub_id("c", at, seq) } else { format!("{id}-{at}-{seq}") },"role":"assistant","text":s(it, "text"),"at":at})); fx.delta_end = true }
                    "command_execution" => match self.commands.remove(id) { Some(act) => fx.ended = Some(act), None => out.push(command_row(&th, it, at, seq)) },
                    "file_change" => out.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("f", at, seq),"tone":"tool","kind":"edit","summary":it.get("changes").map(|c| c.to_string()).unwrap_or_else(|| "null".into()),"at":at})),
                    "mcp_tool_call" => {
                        let kind = mcp_kind(it);
                        let act = if id.is_empty() { hub_id("m", at, seq) } else { format!("{id}-{at}-{seq}") };
                        if let Some(msg) = mcp_error(it) {
                            out.push(json!({"$":"ActivityLogged","thread":th,"act":act,"tone":"error","kind":kind,"summary":msg,"at":at}));
                        } else {
                            let summary = mcp_summary(&kind, it);
                            out.push(json!({"$":"ActivityLogged","thread":th,"act":act,"tone":"tool","kind":kind,"summary":summary,"at":at}));
                        }
                    }
                    "todo_list" => out.push(json!({"$":"TodosChanged","thread":th,"who":"agent","data":todo_data(it),"at":at})),
                    "reasoning" if self.think && !s(it, "text").trim().is_empty() => out.push(json!({"$":"ActivityLogged","thread":th,"act":format!("think:{}", if id.is_empty() { hub_id("r", at, seq) } else { format!("{id}-{at}-{seq}") }),"tone":"thinking","kind":"thinking","summary":s(it, "text"),"at":at})),
                    _ => {}
                }
            }
            // a command has its row from its start, as Claude's and Antigravity's have: it can run for minutes
            "item.started" if o["item"]["type"] == "command_execution" => {
                let it = &o["item"]; let id = s(it, "id");
                if !id.is_empty() && !self.commands.contains_key(id) { self.seq += 1; let row = command_row(&th, it, at, self.seq); if !s(&row, "summary").is_empty() { self.commands.insert(id.into(), s(&row, "act").into()); out.push(row) } }
            }
            "item.started" | "item.updated" => { let it = o.get("item").unwrap_or(&Value::Null); if s(it, "type") == "todo_list" { out.push(json!({"$":"TodosChanged","thread":th,"who":"agent","data":todo_data(it),"at":at})) } }
            "turn.completed" => { out.push(json!({"$":"TurnChanged","thread":th,"state":"completed","at":at})); self.codex_usage(o, provider, model, at, out); fx.delta_end = true }
            "turn.failed" => {
                let m = o.get("error").and_then(|e| e.get("message")).and_then(Value::as_str).or_else(|| o.get("message").and_then(Value::as_str)).unwrap_or("turn failed");
                self.seq += 1;
                out.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("e", at, self.seq),"tone":"error","kind":provider,"summary":m,"at":at}));
                out.push(json!({"$":"TurnChanged","thread":th,"state":"failed","at":at})); self.codex_usage(o, provider, model, at, out); fx.delta_end = true;
            }
            "item.delta" => { let t = s(o, "text"); if !t.is_empty() { fx.deltas.push(t.to_string()) } }
            "notice" => { self.seq += 1; out.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("n", at, self.seq),"tone":"info","kind":"session","summary":s(o, "message"),"at":at})) }
            "error" => { self.seq += 1; out.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("n", at, self.seq),"tone":"info","kind":"provider","summary":error_text(o),"at":at})) }
            "context.usage" => { let used = n(o, "used"); if used > 0 { out.push(json!({"$":"UsageSet","thread":th,"used":used,"window":n(o, "window"),"at":at})) } }
            _ => {}
        }
        fx
    }
}

fn command_row(th: &str, it: &Value, at: u64, seq: u64) -> Value {
    let id = s(it, "id");
    json!({"$":"ActivityLogged","thread":th,"act":if id.is_empty() { hub_id("x", at, seq) } else { format!("{id}-{at}-{seq}") },"tone":"tool","kind":"shell","summary":super::providers::acp::extract_command(it, true).unwrap_or_else(|| s(it, "command").to_string()),"at":at})
}
fn lines_nusd(v: Option<&Value>) -> u64 { match v { Some(Value::Number(x)) => super::lines::nusd(&x.to_string()), Some(Value::String(x)) => super::lines::nusd(x), _ => 0 } }

/// Codex.error.text: a bounded public notice, never the raw transport text.
pub fn error_text(o: &Value) -> &'static str {
    let m = o.get("message").and_then(Value::as_str).or_else(|| o.get("error").and_then(|e| e.get("message")).and_then(Value::as_str)).unwrap_or("").to_lowercase();
    if m.contains("too many requests") || m.contains("http 429") || m.contains("status: 429") { "Provider is rate limited (HTTP 429). Waiting for the provider to retry; your message is kept." }
    else if m.contains("reconnecting") { "Provider connection interrupted. The provider is retrying; your message is kept." }
    else if m.contains("os error 206") || m.contains("filename or extension is too long") { "Provider hit Windows' command-line or path length limit (os error 206). If the turn fails, try switching runtime to Full access or enabling Windows Long Paths." }
    else { "Provider reported an error. Your message is kept; waiting for the provider's next result." }
}

const WIN_206_HINT_SANDBOX: &str = "Hint (Windows): Codex's Windows sandbox can hit Windows' 32K command-line or 260-char path limit (os error 206). Try switching this thread's runtime to Full access, enabling Windows Long Paths (LongPathsEnabled=1), or moving the project to a shorter path.";
const WIN_206_HINT_FULL: &str = "Hint (Windows): Windows' 260-char path limit or Codex CLI's command-line limit was hit (os error 206). Try enabling Windows Long Paths (LongPathsEnabled=1), moving the project to a shorter path, and updating Codex CLI.";
const PROFILE_HINT: &str = "Hint: Backplane passes Codex its instructions in a per-turn profile file (<CODEX_HOME>/bp-*.config.toml) to keep them off the command line, which they outgrow. Update Codex CLI to v0.167+ (Settings > Agents > Codex) so `-p <profile>` loads profile files.";

/// Detects Codex failure strings with a known way out and returns a concise, actionable hint: on Windows `os error 206` /
/// `filename or extension is too long`; on every OS an older Codex CLI that does not recognize Backplane's `bp-*` profile file.
/// Returns `None` for unrelated errors.
pub fn windows_error_hint(msg: &str, runtime: &str, windows: bool) -> Option<&'static str> {
    let l = msg.to_ascii_lowercase();
    if l.contains("config profile") && l.contains("bp-") && l.contains("not found") {
        return Some(PROFILE_HINT);
    }
    if !windows { return None }
    if l.contains("os error 206") || l.contains("filename or extension is too long") {
        // "" and "full-access" both map to --dangerously-bypass-approvals-and-sandbox (`sandbox()`).
        let full = runtime.is_empty() || runtime == "full-access";
        return Some(if full { WIN_206_HINT_FULL } else { WIN_206_HINT_SANDBOX });
    }
    None
}

/// Appends [`windows_error_hint`] once to a Codex error message (leaves other errors untouched).
pub fn enrich_error(msg: String, runtime: &str, windows: bool) -> String {
    let Some(hint) = windows_error_hint(&msg, runtime, windows) else { return msg };
    if msg.contains("Hint (Windows):") || msg.contains(PROFILE_HINT) { return msg }
    let trimmed = msg.trim_end();
    if trimmed.is_empty() { hint.to_string() } else { format!("{trimmed}\n\n{hint}") }
}

/// A line that ends a Codex tool call: its step waits for it (tool.done), or it is a completed shell/edit item.
pub fn step_for(o: &Value) -> Option<String> {
    match s(o, "type") { "tool.done" => Some(s(o, "id").to_string()).filter(|x| !x.is_empty()), _ => None }
}

// ---- Riding mail: a message for a running Codex turn waits as the setting `ride.<thread>` ----
#[derive(Clone, Copy, PartialEq)]
enum Wake { Normal, Room, Quiet }
fn ride_entries(v: &str) -> Vec<(String, String, Wake)> {
    serde_json::from_str::<Value>(v).ok().and_then(|j| j.as_array().map(|a| a.iter().map(|x| {
        let id = s(x, "id").to_string();
        let quiet = x.get("quiet").and_then(Value::as_bool).unwrap_or(false) || id.starts_with("told:");
        let wake = if quiet { Wake::Quiet } else if x["room"] == true { Wake::Room } else { Wake::Normal };
        (id, s(x, "text").to_string(), wake)
    }).collect())).unwrap_or_default()
}
fn ride_show_entries(xs: &[(String, String, Wake)]) -> String {
    if xs.is_empty() { return String::new() }
    Value::Array(xs.iter().map(|(i, t, wake)| match wake {
        Wake::Quiet => json!({"id":i,"text":t,"quiet":true}),
        Wake::Room => json!({"id":i,"text":t,"room":true}),
        Wake::Normal => json!({"id":i,"text":t}),
    }).collect()).to_string()
}
pub fn ride_read(v: &str) -> Vec<(String, String)> {
    ride_entries(v).into_iter().map(|(i, t, _)| (i, t)).collect()
}
/// Whether the waiting ride carries at least one wake-worthy entry (not solely quiet context notes like `told:` or `ride_note`).
pub fn ride_wakes(v: &str) -> bool { ride_entries(v).iter().any(|(_, _, wake)| *wake != Wake::Quiet) }
/// A deliberate Stop leaves pending room posts for the next real turn. Other wakes keep their usual priority.
pub fn ride_stop_rooms(v: &str) -> Option<String> {
    let mut xs = ride_entries(v);
    if !xs.iter().any(|(_, _, wake)| *wake == Wake::Room) { return None }
    for (_, _, wake) in &mut xs { if *wake == Wake::Room { *wake = Wake::Quiet } }
    Some(ride_show_entries(&xs))
}
pub fn ride_add_room(v: &str, id: &str, text: &str) -> String { ride_append(v, id, text, Wake::Room) }
/// Ride.add: once (a message already there is not added again). The mailroom's `told:` notes (bots/mail/escalate.rs `private_tell`: "your private mailroom just told
/// the person this") fold into ONE waiting entry, the newest's id: they start no turn, so before Nov 20 they waited until the person wrote and arrived 110 and 41 at a time.
pub fn ride_add(v: &str, id: &str, text: &str) -> String { ride_add_k(v, id, text, id.starts_with("told:")) }
/// Ride.add with explicit quietness: `quiet` entries wait for the next Backplane tool result or the next real turn and never start a turn on their own.
pub fn ride_add_k(v: &str, id: &str, text: &str, quiet: bool) -> String {
    ride_append(v, id, text, if quiet { Wake::Quiet } else { Wake::Normal })
}
fn ride_append(v: &str, id: &str, text: &str, wake: Wake) -> String {
    let mut xs = ride_entries(v); if xs.iter().any(|(i, _, _)| i == id) { return ride_show_entries(&xs) }
    if !id.starts_with("told:") { xs.push((id.into(), text.into(), wake)); return ride_show_entries(&xs) }
    let (mut earlier, mut told) = (0, vec![]);
    for t in xs.iter().filter(|(i, _, _)| i.starts_with("told:")).map(|(_, t, _)| t.as_str()).chain([text]) { let (n, mut ys) = told_items(t); earlier += n; told.append(&mut ys) }
    xs.retain(|(i, _, _)| !i.starts_with("told:"));
    let text = if told.len() == 1 && earlier == 0 { text.to_string() } else { told_fold(earlier, &told) };
    xs.push((id.into(), text, Wake::Quiet)); ride_show_entries(&xs)
}
const TOLD_HEAD: &str = "[Backplane] Your private mailroom told the person these in your conversation since your last turn. They are on screen there, and no phone alert went out: only your notify_person reaches their phone, so call it if they must know now. Do not repeat them otherwise, take them into account. If you have nothing to add, end with an empty reply.";
const TOLD_KEEP: usize = 8;
/// a told note's earlier count and told text(s): a single note's body after its first blank line, a folded note's items
fn told_items(t: &str) -> (usize, Vec<String>) {
    let Some(r) = t.strip_prefix(TOLD_HEAD) else { return (0, vec![t.split_once("\n\n").map_or(t, |(_, b)| b).trim().to_string()]) };
    let mut n = 0; let mut out = vec![];
    for x in r.split("\n\n- ").map(str::trim) {
        if let Some(c) = x.strip_prefix("(and ").and_then(|c| c.split(' ').next()).and_then(|c| c.parse::<usize>().ok()) { n = c } else if !x.is_empty() { out.push(x.to_string()) }
    }
    (n, out)
}
fn told_fold(earlier: usize, xs: &[String]) -> String {
    let skip = xs.len().saturating_sub(TOLD_KEEP); let one = |x: &String| x.chars().take(600).collect::<String>().replace("\n\n", "\n");
    let more = if earlier + skip > 0 { format!("\n\n- (and {} earlier, in your conversation)", earlier + skip) } else { String::new() };
    format!("{TOLD_HEAD}{more}\n\n{}", xs[skip..].iter().map(|x| format!("- {}", one(x))).collect::<Vec<_>>().join("\n\n"))
}

/// The ride without the message `id`.
pub fn ride_drop(v: &str, id: &str) -> String { let mut xs = ride_entries(v); xs.retain(|(i, _, _)| i != id); ride_show_entries(&xs) }
pub fn ride_input(v: &str) -> String { ride_read(v).into_iter().map(|(_, t)| t).collect::<Vec<_>>().join("\n\n") }
pub fn ride_block(v: &str) -> String {
    format!("[Backplane] Incoming messages, sent to you while this turn ran. Each is shown to you once; take them into account now:\n\n{}", ride_read(v).into_iter().map(|(_, t)| t).collect::<Vec<_>>().join("\n\n---\n\n"))
}
/// Ride.done: the ride emptied (when `clear_setting` is true), and the log told how much went where.
pub fn ride_done_events(th: &str, v: &str, into: &str, at: u64, clear_setting: bool) -> Vec<Value> {
    let xs = ride_read(v); let last = xs.last().map(|x| x.0.clone()).unwrap_or_default();
    let act = json!({"$":"ActivityLogged","thread":th,"act":format!("ride:{last}"),"tone":"info","kind":"ride","summary":format!("Delivered {into}: {} waiting message(s)", xs.len()),"at":at});
    if clear_setting {
        vec![setting(format!("ride.{th}"), String::new(), at), act]
    } else {
        vec![act]
    }
}
/// Ride.done: the ride emptied, and the log told how much went where.
pub fn ride_done(th: &str, v: &str, into: &str, at: u64) -> Vec<Value> {
    ride_done_events(th, v, into, at, true)
}
pub fn ride_last(v: &str) -> String { ride_read(v).last().map(|x| x.0.clone()).unwrap_or_default() }

#[cfg(test)]
mod tests {
    use super::*;
    fn ev(l: &str) -> Value { serde_json::from_str(l).unwrap() }
    #[test] fn codex_argv_has_no_mcp_key_but_its_env_does() {
        let canary = "CANARY0123456789abcdef"; let url = format!("http://127.0.0.1:9/mcp/t1.2?k={canary}");
        let a = ArgsIn { model: "m", session: "", fork: false, runtime: "auto", effort: "", think: false, images: &[], mcp_url: &url, pcbparts: "https://p", prompt: "P", extra: &[], denied: Default::default() };
        let v = args_with_profile(&a, "bp-1"); assert!(!v.iter().any(|x| x.contains(canary) || x.contains("?k=")), "{v:?}");
        let toml = profile_toml(&a); assert!(!toml.contains(canary) && !toml.contains("?k="), "{toml}");
        assert!(toml.contains("mcp_servers.backplane.url = \"http://127.0.0.1:9/mcp/t1.2\"") && toml.contains(&format!("mcp_servers.backplane.bearer_token_env_var = \"{BEARER_VAR}\"")), "{toml}");
        assert_eq!(bearer_env(&url), vec![(BEARER_VAR.to_string(), canary.to_string())]); assert!(bearer_env("http://u").is_empty());
    }
    #[test] fn resume_never_passes_short_sandbox_flag_and_preserves_sandbox_mode() {
        let base = ArgsIn { model: "m", session: "S", fork: false, runtime: "auto-accept-edits", effort: "high", think: false, images: &[], mcp_url: "http://u", pcbparts: "", prompt: "P", extra: &[], denied: Default::default() };
        let cases: &[(&str, &[&str], &[&str])] = &[
            ("auto-accept-edits", &["-s", "workspace-write"], &["-c", "sandbox_mode=workspace-write"]),
            ("auto", &["-s", "workspace-write"], &["-c", "sandbox_mode=workspace-write"]),
            ("approval-required", &["-s", "read-only"], &["-c", "sandbox_mode=read-only"]),
            ("full-access", &["--dangerously-bypass-approvals-and-sandbox"], &["--dangerously-bypass-approvals-and-sandbox"]),
            ("", &["--dangerously-bypass-approvals-and-sandbox"], &["--dangerously-bypass-approvals-and-sandbox"]),
        ];
        for &(rt, want_fresh, want_resume) in cases {
            let fresh = ArgsIn { session: "", runtime: rt, ..base };
            let resumed = ArgsIn { session: "S", runtime: rt, ..base };
            for (kind, v) in [("args_with_profile", args_with_profile(&fresh, "bp-1"))] {
                assert!(v.windows(want_fresh.len()).any(|w| w == want_fresh), "fresh {kind} runtime={rt:?} missing {want_fresh:?}: {v:?}");
            }
            for (kind, v) in [("args_with_profile", args_with_profile(&resumed, "bp-2"))] {
                let rpos = v.iter().position(|x| x == "resume").unwrap_or_else(|| panic!("{kind} missing resume: {v:?}"));
                let after = &v[rpos + 1..];
                assert!(!after.iter().any(|x| x == "-s" || x == "--sandbox"), "resumed {kind} runtime={rt:?} must not pass -s/--sandbox after resume: {v:?}");
                assert!(after.windows(want_resume.len()).any(|w| w == want_resume), "resumed {kind} runtime={rt:?} missing {want_resume:?}: {v:?}");
                if kind == "args_with_profile" {
                    assert!(!v.iter().any(|x| x.contains('"')), "profile argv must stay quote-free for Windows sh launchers: {v:?}");
                }
            }
        }
    }
    #[test] fn failed_turn_counts_only_reported_usage() {
        for (line, count) in [(r#"{"type":"turn.failed","usage":{"turn":true,"output_tokens":17}}"#, 1), (r#"{"type":"turn.failed"}"#, 0)] {
            let mut c = Cx::new("t"); c.running = true;
            let fx = c.codex_line(&ev(line), "grok", "model", 10);
            assert_eq!(fx.events.iter().filter(|e| e["$"] == "TurnUsage").count(), count);
        }
    }
    #[test] fn antigravity_cli_cumulative_usage_emits_true_per_turn_deltas_and_handles_resets() {
        let mut c = Cx::new("t-agy"); c.running = true;
        let u = |o: &Fx| o.events.iter().find(|e| e["$"] == "TurnUsage").cloned().unwrap();
        // Turn 1: fresh agy conversation starts at 0 basis
        c.codex_line(&ev(r#"{"type":"thread.started","thread_id":"agy-conv-1"}"#), "antigravity", "gemini-4-neon", 10);
        let t1 = u(&c.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":100000,"cached_input_tokens":80000,"output_tokens":1000,"reasoning_output_tokens":200,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 11));
        assert_eq!((t1["input"].as_u64(), t1["cread"].as_u64(), t1["output"].as_u64(), t1["reasoning"].as_u64()), (Some(20_000), Some(80_000), Some(1_000), Some(200)));
        // Turn 2: cumulative conversation totals grow -> only the delta is emitted (not 250k!)
        let t2 = u(&c.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":250000,"cached_input_tokens":210000,"output_tokens":2500,"reasoning_output_tokens":500,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 12));
        assert_eq!((t2["input"].as_u64(), t2["cread"].as_u64(), t2["output"].as_u64(), t2["reasoning"].as_u64()), (Some(20_000), Some(130_000), Some(1_500), Some(300)));
        // Turn 3: compaction / reset drops counters -> takes new reading directly without negative deltas
        let t3 = u(&c.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":40000,"cached_input_tokens":30000,"output_tokens":600,"reasoning_output_tokens":100,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 13));
        assert_eq!((t3["input"].as_u64(), t3["cread"].as_u64(), t3["output"].as_u64(), t3["reasoning"].as_u64()), (Some(10_000), Some(30_000), Some(600), Some(100)));
        // Pre-fix resumed conversation with no x:<sid>: basis yet -> records baseline with 0 tokens (never adds 920M!), then Turn N+1 gets exact delta
        let mut r = Cx::new("t-resumed"); r.running = true; r.session = "legacy-conv".into();
        let b0 = u(&r.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":917598479,"cached_input_tokens":855562078,"output_tokens":2004635,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 20));
        assert_eq!((b0["input"].as_u64(), b0["cread"].as_u64(), b0["output"].as_u64(), b0["known"].as_str()), (Some(0), Some(0), Some(0), Some("")));
        let b1 = u(&r.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":919075863,"cached_input_tokens":857019777,"output_tokens":2012495,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 21));
        assert_eq!((b1["input"].as_u64(), b1["cread"].as_u64(), b1["output"].as_u64()), (Some(19_685), Some(1_457_699), Some(7_860)));
        // Separate (non-inclusive) cumulative input < cached_input never zeroes out input via saturating_sub
        let mut sep = Cx::new("t-sep"); sep.running = true;
        sep.codex_line(&ev(r#"{"type":"thread.started","thread_id":"sep-1"}"#), "antigravity", "gemini-4-neon", 30);
        let s1 = u(&sep.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":5000,"cached_input_tokens":80000,"output_tokens":200,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 31));
        assert_eq!((s1["input"].as_u64(), s1["cread"].as_u64()), (Some(5_000), Some(80_000)));
        let s2 = u(&sep.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":7500,"cached_input_tokens":150000,"output_tokens":500,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 32));
        assert_eq!((s2["input"].as_u64(), s2["cread"].as_u64()), (Some(2_500), Some(70_000)));
    }
    #[test] fn a_forks_usage_goes_on_from_its_sources_totals() {
        let run = |c: &mut Cx, start: &str, total: u64| { c.codex_line(&ev(start), "codex", "m", 1); let fx = c.codex_line(&ev(&format!(r#"{{"type":"turn.completed","usage":{{"input_tokens":{total},"cached_input_tokens":0,"output_tokens":0}}}}"#)), "codex", "m", 2);
            fx.events.iter().find(|e| e["$"] == "TurnUsage").unwrap()["input"].as_u64().unwrap() };
        let mut c = Cx::new("t"); c.running = true;
        assert_eq!(run(&mut c, r#"{"type":"thread.started","thread_id":"a"}"#, 100), 100);
        assert_eq!(run(&mut c, r#"{"type":"thread.started","thread_id":"b","forked_from":"a","totals":"90/0/0/0/0"}"#, 300), 200, "counted here: from there, with what a stopped turn used since");
        // another account's conversation was counted in between: the rollout's totals, for a resume and for a fork; neither known: the baseline, never the whole conversation
        for (start, want) in [(r#"{"type":"thread.started","thread_id":"old","totals":"5000/0/0/0/0"}"#, 70), (r#"{"type":"thread.started","thread_id":"new","forked_from":"old","totals":"5000/0/0/0/0"}"#, 70), (r#"{"type":"thread.started","thread_id":"new","forked_from":"old"}"#, 0), (r#"{"type":"thread.started","thread_id":"old"}"#, 0)] {
            let mut c = Cx::new("t"); c.running = true; c.session = "old".into(); c.tok_basis = "x:other:9/0/0/0/0".into(); assert_eq!(run(&mut c, start, 5070), want, "{start}");
        }
    }
    #[test] fn resolve_codex_home_matches_spawn_env_on_every_os() {
        use std::path::Path;
        // Named account: uses the account's own CODEX_HOME (restored by proc::spawn_with after STORE_ENV scrub)
        assert_eq!(resolve_codex_home(Some("C:/bp/accounts/codex-1"), false, false, None, "C:/Users/me"), "C:/bp/accounts/codex-1");
        // Test mode without named account: empty so driver falls back to run_dir
        assert_eq!(resolve_codex_home(None, true, false, None, "C:/Users/me"), "");
        // Side-by-side person mode: person_home/.codex (or empty if unavailable)
        assert_eq!(resolve_codex_home(None, false, true, Some(Path::new("/person")), "/user"), Path::new("/person").join(".codex").to_string_lossy());
        assert_eq!(resolve_codex_home(None, false, true, None, "/user"), "");
        // Default login: always user_home/.codex (never an inherited CODEX_HOME stripped by STORE_ENV)
        assert_eq!(resolve_codex_home(None, false, false, None, "/user"), Path::new("/user").join(".codex").to_string_lossy());
        assert_eq!(resolve_codex_home(Some(""), false, false, None, "/user"), Path::new("/user").join(".codex").to_string_lossy());
        assert_eq!(resolve_codex_home(None, false, false, None, ""), "");
    }
    #[test] fn the_ride_holds_each_message_once_and_empties() {
        let v = ride_add("", "m1", "one"); let v = ride_add(&v, "m2", "two"); assert_eq!(ride_add(&v, "m1", "again"), v);
        assert_eq!(ride_input(&v), "one\n\ntwo"); assert!(ride_block(&v).ends_with("one\n\n---\n\ntwo"));
        let d = ride_done("t", &v, "into the running turn", 5); assert_eq!(d[0]["value"], ""); assert_eq!(d[1]["act"], "ride:m2"); assert_eq!(d[1]["summary"], "Delivered into the running turn: 2 waiting message(s)");
    }
    #[test] fn command_execution_extracts_string_and_argv_commands() {
        let mut cx = Cx::new("t1");
        let fx1 = cx.codex_line(&json!({"type":"item.completed","item":{"id":"c1","type":"command_execution","command":"cargo test --offline"}}), "codex", "gpt", 10);
        assert_eq!(fx1.events[0]["kind"], "shell");
        assert_eq!(fx1.events[0]["summary"], "cargo test --offline");
        let fx2 = cx.codex_line(&json!({"type":"item.completed","item":{"id":"c2","type":"command_execution","command":["/bin/bash","-lc","git status"]}}), "codex", "gpt", 11);
        assert_eq!(fx2.events[0]["summary"], "git status");
    }
    /// The lines of a real Codex 0.179.0 for one command.
    #[test] fn a_command_has_its_row_from_its_start_and_only_one() {
        let mut cx = Cx::new("t1"); let line = |ty: &str, id: &str, st: &str| json!({"type":ty,"item":{"id":id,"type":"command_execution","command":"/usr/bin/zsh -lc 'sleep 4; echo hi'","aggregated_output":"","exit_code":null,"status":st}});
        let mut run = |v: Value, at| cx.codex_line(&v, "codex", "gpt", at); let whole = run(line("item.completed", "item_9", "completed"), 5).events; // one whose start was not said: as before
        let a = run(line("item.started", "item_1", "in_progress"), 10); assert_eq!((a.events.len(), &a.ended), (1, &None)); assert_eq!(a.events[0]["act"], "item_1-10-2");
        for k in ["$", "thread", "tone", "kind", "summary"] { assert_eq!(a.events[0][k], whole[0][k], "{k}") }
        assert!(run(line("item.started", "item_1", "in_progress"), 11).events.is_empty()); let b = run(line("item.started", "item_2", "in_progress"), 11); // two at once
        let z = run(line("item.completed", "item_1", "failed"), 250); assert!(z.events.is_empty()); assert_eq!(z.ended.as_deref(), Some("item_1-10-2"));
        // stopped with item_2 open: the next process has an item_2 of its own
        run(json!({"type":"thread.started","thread_id":"s"}), 260); let c = run(line("item.started", "item_2", "in_progress"), 261); assert_eq!(c.events.len(), 1); assert_ne!(c.events[0]["act"], b.events[0]["act"]);
        assert!(run(json!({"type":"item.started","item":{"id":"item_3","type":"tool_call","tool":"exec"}}), 262).events.is_empty()); assert!(run(json!({"type":"item.started","item":{"id":"item_4","type":"command_execution","command":""}}), 262).events.is_empty());
    }
    #[test] fn mcp_tool_call_logs_tool_activity_and_failed_calls_as_errors() {
        let mut cx = Cx::new("t1");
        // item.started must not emit a duplicate ActivityLogged row.
        let started = cx.codex_line(&json!({"type":"item.started","item":{"id":"item_3","type":"mcp_tool_call","server":"backplane","tool":"kicad_sim","arguments":{"path":"/p/lowpass.kicad_sch"},"status":"in_progress"}}), "codex", "gpt", 9);
        assert!(started.events.is_empty(), "item.started must not log a duplicate activity: {started:?}");

        let fx1 = cx.codex_line(&json!({"type":"item.completed","item":{"id":"item_3","type":"mcp_tool_call","server":"backplane","tool":"kicad_sim","arguments":{"path":"/p/lowpass.kicad_sch"},"status":"completed"}}), "codex", "gpt", 10);
        assert_eq!(fx1.events.len(), 1);
        assert_eq!(fx1.events[0]["$"], "ActivityLogged");
        assert_eq!(fx1.events[0]["act"], "item_3-10-1");
        assert_eq!(fx1.events[0]["tone"], "tool");
        assert_eq!(fx1.events[0]["kind"], "mcp__backplane__kicad_sim");
        assert_eq!(fx1.events[0]["summary"], "/p/lowpass.kicad_sch");
        assert_eq!(crate::present::thread::shown_name(fx1.events[0]["kind"].as_str().unwrap()), "kicad_sim");

        let fx2 = cx.codex_line(&json!({"type":"item.completed","item":{"type":"mcp_tool_call","server":"pcbparts","tool":"jlc_search","arguments":{"query":"150nF 0603"},"status":"completed"}}), "codex", "gpt", 11);
        assert_eq!(fx2.events[0]["act"], "m11-2");
        assert_eq!(fx2.events[0]["tone"], "tool");
        assert_eq!(fx2.events[0]["kind"], "mcp__pcbparts__jlc_search");
        assert_eq!(fx2.events[0]["summary"], "150nF 0603");
        assert_eq!(crate::present::thread::shown_name(fx2.events[0]["kind"].as_str().unwrap()), "parts_search");

        let fx3 = cx.codex_line(&json!({"type":"item.completed","item":{"id":"item_4","type":"mcp_tool_call","server":"backplane","tool":"kicad_edit","arguments":{},"status":"failed","error":{"message":"approval required"}}}), "codex", "gpt", 12);
        assert_eq!(fx3.events[0]["tone"], "error");
        assert_eq!(fx3.events[0]["kind"], "mcp__backplane__kicad_edit");
        assert_eq!(fx3.events[0]["summary"], "approval required");
    }
    #[test] fn mcp_tool_call_handles_edge_cases_redaction_and_truncation() {
        let mut cx = Cx::new("t1");
        // JSON-encoded arguments string and already-prefixed tool name (no double prefix).
        let fx_str = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s1","type":"mcp_tool_call","server":"backplane","tool":"mcp__backplane__kicad_edit","arguments":"{\"path\":\"/p/board.kicad_pcb\"}","status":"completed"}}), "codex", "gpt", 20);
        assert_eq!(fx_str.events[0]["kind"], "mcp__backplane__kicad_edit");
        assert_eq!(fx_str.events[0]["summary"], "/p/board.kicad_pcb");

        // Missing server -> bare tool; missing tool -> "tool"; empty args -> empty summary (never raw mcp__ prefix).
        let fx_nosrv = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s2","type":"mcp_tool_call","server":"","tool":"custom_tool","arguments":{},"status":"completed"}}), "codex", "gpt", 21);
        assert_eq!(fx_nosrv.events[0]["kind"], "custom_tool");
        assert_eq!(fx_nosrv.events[0]["summary"], "");
        let fx_notool = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s3","type":"mcp_tool_call","server":"backplane","tool":"   ","arguments":null,"status":"completed"}}), "codex", "gpt", 22);
        assert_eq!(fx_notool.events[0]["kind"], "tool");
        assert_eq!(fx_notool.events[0]["summary"], "");

        // Oversized server/tool identifiers are bounded and control chars stripped.
        let fx_big_id = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s3b","type":"mcp_tool_call","server":"s\n".repeat(200),"tool":"t".repeat(200),"arguments":{},"status":"completed"}}), "codex", "gpt", 22);
        let big_kind = fx_big_id.events[0]["kind"].as_str().unwrap();
        assert!(!big_kind.contains('\n') && big_kind.chars().count() <= 5 + MCP_IDENT_MAX * 2 + 2, "kind={big_kind}");

        // Falsy/empty error values stay tool calls; result.isError / result.is_error log as generic error without copying result content.
        for falsy in [json!({}), json!(false), json!([]), json!(0), json!("")] {
            let fx = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s4","type":"mcp_tool_call","server":"backplane","tool":"viewer_show","arguments":{"path":"/p/a.kicad_pcb"},"status":"completed","error":falsy}}), "codex", "gpt", 23);
            assert_eq!(fx.events[0]["tone"], "tool", "falsy error {falsy} must stay tool");
        }
        let fx_res_err = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s4b","type":"mcp_tool_call","server":"backplane","tool":"kicad_edit","arguments":{"path":"/p/a.kicad_pcb"},"status":"completed","error":null,"result":{"isError":true,"content":[{"type":"text","text":"internal secret dump"}]}}}), "codex", "gpt", 23);
        assert_eq!(fx_res_err.events[0]["tone"], "error");
        assert_eq!(fx_res_err.events[0]["summary"], "MCP tool call failed");

        // Empty error.message falls back to error.error; non-null error string logs scrubbed error.
        let fx_obj_fb = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s4c","type":"mcp_tool_call","server":"backplane","tool":"kicad_edit","status":"failed","error":{"message":"   ","error":"permission denied"}}}), "codex", "gpt", 24);
        assert_eq!(fx_obj_fb.events[0]["tone"], "error");
        assert_eq!(fx_obj_fb.events[0]["summary"], "permission denied");

        let fx_str_err = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s5","type":"mcp_tool_call","server":"backplane","tool":"kicad_edit","status":"completed","error":"Authorization: Basic dXNlcjpwYXNz\nCookie: theme=\"dark\"; session=PRIVATE_VALUE\n{\"access_token\":\"tok_999\",\"password\":\"hunter2\"} Bearer sk-live-secret999"}}), "codex", "gpt", 24);
        assert_eq!(fx_str_err.events[0]["tone"], "error");
        let err_sum = fx_str_err.events[0]["summary"].as_str().unwrap();
        for leaked in ["dXNlcjpwYXNz", "PRIVATE_VALUE", "tok_999", "hunter2", "sk-live-secret999"] {
            assert!(!err_sum.contains(leaked), "error leaked {leaked}: {err_sum}");
        }
        let fx_null_err = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s6","type":"mcp_tool_call","server":"backplane","tool":"kicad_edit","status":"failed","error":null}}), "codex", "gpt", 25);
        assert_eq!(fx_null_err.events[0]["tone"], "error");
        assert_eq!(fx_null_err.events[0]["summary"], "MCP tool call failed");
        let fx_cancel = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s7","type":"mcp_tool_call","server":"backplane","tool":"kicad_edit","status":"cancelled"}}), "codex", "gpt", 26);
        assert_eq!(fx_cancel.events[0]["tone"], "error");
        assert_eq!(fx_cancel.events[0]["summary"], "MCP tool call cancelled");

        // Secret scrubbing across URL userinfo, signed URL params, uppercase env vars, quoted passwords, CLI flags, and non-summary fields.
        let fx_url = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s8","type":"mcp_tool_call","server":"backplane","tool":"preview_navigate","arguments":{"url":"https://alice:s3cr3t@example.com/cb?X-Amz-Signature=deadbeef&token=MYSECRET123&ok=1","password":"hidden"},"status":"completed"}}), "codex", "gpt", 27);
        let url_sum = fx_url.events[0]["summary"].as_str().unwrap();
        for leaked in ["alice", "s3cr3t", "deadbeef", "MYSECRET123", "hidden"] {
            assert!(!url_sum.contains(leaked), "url summary leaked {leaked}: {url_sum}");
        }
        assert!(url_sum.contains("https://…@example.com/cb") && url_sum.contains("ok=1"), "url structure kept: {url_sum}");

        let fx_cmd = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s8b","type":"mcp_tool_call","server":"ext","tool":"run","arguments":{"command":"OPENAI_API_KEY=sk-proj-abc123456789 DB_PASSWORD=\"my pass\" curl -u bob:pw99 --token tok77 https://api.example.com"},"status":"completed"}}), "codex", "gpt", 27);
        let cmd_sum = fx_cmd.events[0]["summary"].as_str().unwrap();
        for leaked in ["sk-proj-abc123456789", "my pass", "bob:pw99", "tok77"] {
            assert!(!cmd_sum.contains(leaked), "cmd summary leaked {leaked}: {cmd_sum}");
        }
        assert!(cmd_sum.contains("curl") && cmd_sum.contains("https://api.example.com"), "cmd summary kept: {cmd_sum}");

        // Negative redaction checks: legitimate paths and ordinary words must not be destroyed.
        let fx_path = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s8c","type":"mcp_tool_call","server":"backplane","tool":"kicad_edit","arguments":{"path":"/boards/sk-demo/main.kicad_pcb"},"status":"completed"}}), "codex", "gpt", 27);
        assert_eq!(fx_path.events[0]["summary"], "/boards/sk-demo/main.kicad_pcb");
        let fx_ordinary = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s8d","type":"mcp_tool_call","server":"pcbparts","tool":"jlc_search","arguments":{"query":"monkey=1 basic lowpass filter"},"status":"completed"}}), "codex", "gpt", 27);
        assert_eq!(fx_ordinary.events[0]["summary"], "monkey=1 basic lowpass filter");

        // Secret crossing MCP_SUMMARY_MAX boundary (~char 592..610) is scrubbed completely before clipping (<= MCP_SUMMARY_MAX chars).
        let boundary_url = format!("https://example.com/{}?token=BOUNDARYSECRET9999", "a".repeat(MCP_SUMMARY_MAX - 35));
        assert!(boundary_url.find("BOUNDARY").unwrap() < MCP_SUMMARY_MAX - 5, "secret must start before clip boundary");
        let fx_bound = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s8e","type":"mcp_tool_call","server":"backplane","tool":"preview_navigate","arguments":{"url":boundary_url},"status":"completed"}}), "codex", "gpt", 27);
        let bound_sum = fx_bound.events[0]["summary"].as_str().unwrap();
        assert!(!bound_sum.contains("BOUNDARY") && bound_sum.contains("?token=…") && bound_sum.chars().count() <= MCP_SUMMARY_MAX, "bound_sum={bound_sum}");

        // Truncation safety with multi-byte UTF-8 and exact MCP_SUMMARY_MAX bound (including ellipsis).
        let long_utf8 = "µΩ".repeat(500);
        let fx_long_arg = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s9","type":"mcp_tool_call","server":"pcbparts","tool":"jlc_search","arguments":{"query":long_utf8},"status":"completed"}}), "codex", "gpt", 28);
        let long_arg_sum = fx_long_arg.events[0]["summary"].as_str().unwrap();
        assert!(long_arg_sum.ends_with('…') && long_arg_sum.chars().count() <= MCP_SUMMARY_MAX, "len={}", long_arg_sum.chars().count());
        let fx_long_err = cx.codex_line(&json!({"type":"item.completed","item":{"id":"s10","type":"mcp_tool_call","server":"backplane","tool":"kicad_sim","status":"failed","error":{"message":"é".repeat(900)}}}), "codex", "gpt", 29);
        let long_err_sum = fx_long_err.events[0]["summary"].as_str().unwrap();
        assert!(long_err_sum.ends_with('…') && long_err_sum.chars().count() <= MCP_SUMMARY_MAX, "len={}", long_err_sum.chars().count());
    }
}

#[cfg(test)]
mod laws {
    use super::*;
    #[test] fn quiet_ride_notes_never_wake_including_legacy_told_entries() {
        assert!(!ride_wakes(""));
        assert!(ride_wakes("[{}]"), "legacy unflagged entry wakes");
        let legacy_told = r#"[{"id":"told:tell:1","text":"[Backplane] told"}]"#;
        assert!(!ride_wakes(legacy_told), "persisted told: entries without quiet flag still do not wake");
        let q = ride_add_k("", "kicad-notice-1", "board changed", true);
        assert!(!ride_wakes(&q), "explicit quiet ride_note does not wake");
        let q2 = ride_add_k(&q, "told:tell:2", "[Backplane] mailroom\n\nFinished: X", true);
        assert!(!ride_wakes(&q2), "multiple quiet entries do not wake");
        let mixed = ride_add_k(&q2, "room:r1:p1", "peer post", false);
        assert!(ride_wakes(&mixed), "adding a wake-worthy entry flips ride_wakes to true");
        assert_eq!(ride_read(&mixed).len(), 3);
    }
    #[test] fn room_ride_entries_wake_normally_and_become_quiet_on_stop() {
        assert_eq!(ride_stop_rooms(""), None);
        let q = ride_add_k("", "note-1", "fyi", true);
        assert_eq!(ride_stop_rooms(&q), None);
        let r = ride_add_room(&q, "p1", "peer 1");
        let r = ride_add_room(&r, "p2", "peer 2");
        assert!(ride_wakes(&r));
        let held = ride_stop_rooms(&r).expect("room entries downgraded on stop");
        assert!(!ride_wakes(&held), "stopped room entries do not immediately wake");
        assert_eq!(ride_read(&held).len(), 3, "unread room entries stay preserved in order");
        assert_eq!(ride_stop_rooms(&held), None, "already quiet");
        // Normal wakes keep their priority even when room entries are downgraded.
        let both = ride_add_room(&ride_add("", "w1", "urgent wake"), "p3", "peer 3");
        let kept = ride_stop_rooms(&both).expect("room entry downgraded");
        assert!(ride_wakes(&kept), "normal wake still wakes after stop");
        assert_eq!(ride_read(&kept).len(), 2);
    }
}
