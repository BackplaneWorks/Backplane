//! Hub-wide proxy and custom API endpoint settings for Claude Code and Codex (#1727).
//!
//! Lets a hub point every Claude Code or Codex child (including one-shot titles/summaries and
//! hubs launched by a desktop app without login-shell env vars) at a local or self-hosted proxy
//! such as CLIProxyAPI (`http://localhost:8317`) without copying `.claude/settings.local.json`
//! into every project.
//!
//! Secrets are never stored in plain `events.jsonl` settings: `proxy.<provider>.secret` names a
//! secret sealed in Backplane's AES-256-GCM vault (`settings/vault.rs`) and is resolved in memory
//! right before child spawn.
use crate::hub::Hub;

pub const CLAUDE_URL: &str = "proxy.claude.url";
pub const CLAUDE_SECRET: &str = "proxy.claude.secret";
pub const CLAUDE_AUTH: &str = "proxy.claude.auth";
pub const CODEX_URL: &str = "proxy.codex.url";
pub const CODEX_SECRET: &str = "proxy.codex.secret";

/// Validate a `proxy.*` setting write (`""` clears the setting). Returns `Err(reason)` if invalid.
pub fn validate_setting(key: &str, value: &str) -> Result<(), &'static str> {
    if value.is_empty() {
        return Ok(());
    }
    match key {
        CLAUDE_URL | CODEX_URL => {
            if url_ok(value) {
                Ok(())
            } else {
                Err("proxy URL must start with http:// or https:// and contain no whitespace or control characters")
            }
        }
        CLAUDE_SECRET | CODEX_SECRET => {
            if super::vault::valid_name(value) && !super::vault::reserved(value) {
                Ok(())
            } else {
                Err("proxy secret must name a valid vault secret ([a-z0-9._-], not starting with hub.)")
            }
        }
        CLAUDE_AUTH => {
            if matches!(value, "auth_token" | "api_key") {
                Ok(())
            } else {
                Err("proxy.claude.auth must be auth_token or api_key")
            }
        }
        _ => Ok(()),
    }
}

/// Basic sanity check for an HTTP(S) proxy endpoint URL.
pub fn url_ok(raw: &str) -> bool {
    let s = raw.trim();
    if s.len() > 1024 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let Some(rest) = s.strip_prefix("http://").or_else(|| s.strip_prefix("https://")) else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !host.starts_with(':')
}

/// Resolve the proxy environment variables for a provider (`"claude"` or `"codex"`) from hub settings
/// and the secrets vault. Empty when no proxy URL or secret is configured for that provider.
pub async fn env_for(hub: &Hub, provider: &str) -> Vec<(String, String)> {
    match provider {
        "claude" => {
            let url = hub.setting(CLAUDE_URL).await.unwrap_or_default();
            let secret_name = hub.setting(CLAUDE_SECRET).await.unwrap_or_default();
            let auth = hub.setting(CLAUDE_AUTH).await.unwrap_or_default();
            let token = lookup_secret(&secret_name);
            build_env("claude", &url, token.as_deref(), &auth)
        }
        "codex" => {
            let url = hub.setting(CODEX_URL).await.unwrap_or_default();
            let secret_name = hub.setting(CODEX_SECRET).await.unwrap_or_default();
            let token = lookup_secret(&secret_name);
            build_env("codex", &url, token.as_deref(), "")
        }
        _ => vec![],
    }
}

fn lookup_secret(name: &str) -> Option<String> {
    let n = name.trim();
    if n.is_empty() {
        return None;
    }
    super::vault::person_get(n).filter(|v| !v.is_empty())
}

/// Pure env builder (shared by production and unit tests).
pub fn build_env(provider: &str, url: &str, token: Option<&str>, auth_mode: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let u = url.trim();
    match provider {
        "claude" => {
            if !u.is_empty() && url_ok(u) {
                out.push(("ANTHROPIC_BASE_URL".into(), u.to_string()));
            }
            if let Some(tok) = token.map(str::trim).filter(|t| !t.is_empty()) {
                let var = if auth_mode == "api_key" { "ANTHROPIC_API_KEY" } else { "ANTHROPIC_AUTH_TOKEN" };
                out.push((var.into(), tok.to_string()));
            }
        }
        "codex" => {
            if !u.is_empty() && url_ok(u) {
                out.push(("OPENAI_BASE_URL".into(), u.to_string()));
            }
            if let Some(tok) = token.map(str::trim).filter(|t| !t.is_empty()) {
                out.push(("OPENAI_API_KEY".into(), tok.to_string()));
            }
        }
        _ => {}
    }
    out
}

/// Strip `--settings {"forceLoginMethod":"claudeai"}` from Claude CLI pre-arguments when a
/// hub-wide Claude proxy/endpoint is active, so Claude Code accepts proxy auth tokens instead of
/// forcing claude.ai OAuth.
pub fn strip_claude_force_login(args: &mut Vec<String>) {
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == "--settings" && args[i + 1].contains("forceLoginMethod") && args[i + 1].contains("claudeai") {
            args.drain(i..=i + 1);
            continue;
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_proxy_urls_and_secret_names() {
        assert!(validate_setting(CLAUDE_URL, "").is_ok());
        assert!(validate_setting(CLAUDE_URL, "http://localhost:8317").is_ok());
        assert!(validate_setting(CODEX_URL, "https://proxy.example.internal/v1").is_ok());
        assert!(validate_setting(CLAUDE_URL, "ftp://bad.host").is_err());
        assert!(validate_setting(CLAUDE_URL, "http://bad host/v1").is_err());
        assert!(validate_setting(CLAUDE_URL, "http://").is_err());

        assert!(validate_setting(CLAUDE_SECRET, "cliproxy_anthropic").is_ok());
        assert!(validate_setting(CODEX_SECRET, "hub.reserved").is_err());
        assert!(validate_setting(CODEX_SECRET, "BAD NAME").is_err());

        assert!(validate_setting(CLAUDE_AUTH, "auth_token").is_ok());
        assert!(validate_setting(CLAUDE_AUTH, "api_key").is_ok());
        assert!(validate_setting(CLAUDE_AUTH, "bearer").is_err());
    }

    #[test]
    fn builds_claude_and_codex_proxy_envs() {
        assert_eq!(
            build_env("claude", "http://localhost:8317", Some("sk-proxy"), ""),
            vec![
                ("ANTHROPIC_BASE_URL".into(), "http://localhost:8317".into()),
                ("ANTHROPIC_AUTH_TOKEN".into(), "sk-proxy".into()),
            ]
        );
        assert_eq!(
            build_env("claude", "http://localhost:8317", Some("sk-proxy"), "api_key"),
            vec![
                ("ANTHROPIC_BASE_URL".into(), "http://localhost:8317".into()),
                ("ANTHROPIC_API_KEY".into(), "sk-proxy".into()),
            ]
        );
        assert_eq!(
            build_env("codex", "http://localhost:8317/v1", Some("sk-codex"), ""),
            vec![
                ("OPENAI_BASE_URL".into(), "http://localhost:8317/v1".into()),
                ("OPENAI_API_KEY".into(), "sk-codex".into()),
            ]
        );
        assert!(build_env("grok", "http://localhost:8317", Some("sk"), "").is_empty());
    }

    #[test]
    fn strips_force_login_method_when_proxy_is_active() {
        let mut args: Vec<String> = vec![
            "--setting-sources".into(),
            "user".into(),
            "--settings".into(),
            r#"{"forceLoginMethod":"claudeai"}"#.into(),
            "--model".into(),
            "sonnet".into(),
        ];
        strip_claude_force_login(&mut args);
        assert_eq!(args, vec!["--setting-sources", "user", "--model", "sonnet"]);
    }
}
