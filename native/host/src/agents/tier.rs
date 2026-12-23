//! Model-tier classification for the unhobbled agent harness.
//!
//! Frontier models (e.g. Claude Opus/Fable 5.x, GPT-6.x Astra/Sol, Gemini 4 Neon)
//! perform better with lean, conflict-free prompts and progressive disclosure,
//! while standard/lightweight models keep the full structured scaffolding.
use serde::Serialize;

/// Settings key to force a tier globally: `"auto"` (default), `"frontier"`, or `"standard"`.
pub const SETTING_TIER: &str = "harness.tier";
/// Settings key for comma-separated extra frontier model patterns (e.g. `"claude/sonnet,custom-pro*"`).
pub const SETTING_FRONTIER_MODELS: &str = "harness.frontier_models";
/// Environment override for local testing or CI (`frontier` | `standard` | `auto`).
pub const ENV_TIER: &str = "BACKPLANE_HARNESS_TIER";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelTier {
    #[default]
    Standard,
    Frontier,
}

impl ModelTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Frontier => "frontier",
        }
    }

    pub fn is_frontier(self) -> bool {
        self == Self::Frontier
    }

    /// Classify `(provider, model)` with optional settings override and custom allowlist.
    pub fn classify(provider: &str, model: &str, setting_override: &str, extra_frontier: &str) -> Self {
        let ov = setting_override.trim();
        let env_ov = if ov.is_empty() {
            std::env::var(ENV_TIER).unwrap_or_default()
        } else {
            String::new()
        };
        let effective_ov = if ov.is_empty() { env_ov.trim() } else { ov };
        if let Some(forced) = parse_override(effective_ov) {
            return forced;
        }

        let prov = norm_provider(provider);
        let raw_model = strip_model_suffix(model);
        if raw_model.is_empty() {
            return Self::Standard;
        }

        if matches_custom_list(&prov, &raw_model, extra_frontier) {
            return Self::Frontier;
        }

        if is_lightweight(&raw_model) {
            return Self::Standard;
        }

        if is_frontier_model(&prov, &raw_model) {
            Self::Frontier
        } else {
            Self::Standard
        }
    }

    /// Convenience helper using default settings (no override, no custom allowlist).
    pub fn of(provider: &str, model: &str) -> Self {
        Self::classify(provider, model, "", "")
    }
}

fn parse_override(s: &str) -> Option<ModelTier> {
    match s.to_ascii_lowercase().as_str() {
        "frontier" | "unhobbled" | "high" | "on" => Some(ModelTier::Frontier),
        "standard" | "legacy" | "off" => Some(ModelTier::Standard),
        _ => None,
    }
}

fn norm_provider(provider: &str) -> String {
    let p = provider.trim().trim_start_matches('@').to_ascii_lowercase();
    match p.as_str() {
        "agy" => "antigravity".into(),
        _ => p,
    }
}

/// Normalize model id: lowercase, strip context-window brackets like `[1m]` and whitespace.
fn strip_model_suffix(model: &str) -> String {
    let m = model.trim().to_ascii_lowercase();
    let m = m.split('[').next().unwrap_or(&m).trim();
    // Strip provider prefix if passed as "provider/model"
    let m = m.rsplit('/').next().unwrap_or(m);
    m.to_string()
}

/// Lightweight/fast models stay on Standard tier unless explicitly overridden.
fn is_lightweight(m: &str) -> bool {
    const TOKENS: &[&str] = &["haiku", "mini", "nano", "lite", "flash", "small", "tiny", "fast"];
    m.split(['-', '_', '.', ':']).any(|part| TOKENS.contains(&part))
}

fn is_frontier_model(provider: &str, m: &str) -> bool {
    // Claude frontier family: Opus (4.5+, 5.x+), Fable (5.x+), future Claude 5+ flagship
    if provider == "claude" || provider.is_empty() || m.starts_with("claude-") {
        if m == "opus" || m == "fable" {
            return true;
        }
        if m.starts_with("claude-fable") || m.starts_with("claude-opus-5") || m.starts_with("claude-opus-4-5") || m.starts_with("claude-opus-4-6") || m.starts_with("claude-opus-4.5") || m.starts_with("claude-opus-4.6") {
            return true;
        }
        if let Some(rest) = m.strip_prefix("claude-opus-") {
            if leading_major(rest).is_some_and(|v| v >= 5) {
                return true;
            }
        }
    }

    // OpenAI / Codex frontier family: GPT-6.x (Astra, Sol, Terra), GPT-5.4+, o3/o4
    if matches!(provider, "codex" | "openai" | "pi" | "omp" | "opencode" | "") {
        if m.starts_with("gpt-6") || m.starts_with("gpt-7") {
            return true;
        }
        if m.starts_with("gpt-5.4") || m.starts_with("gpt-5.5") || m.starts_with("gpt-5.6") || m.starts_with("gpt-5.7") {
            return true;
        }
        if m == "o3" || m.starts_with("o3-") || m == "o4" || m.starts_with("o4-") {
            return true;
        }
        if let Some(rest) = m.strip_prefix("gpt-") {
            if leading_major(rest).is_some_and(|v| v >= 6) {
                return true;
            }
        }
    }

    // Gemini / Antigravity frontier family: Gemini 4 (Neon, Pro), Gemini 3 Pro, Gemini 2.5 Pro
    if matches!(provider, "antigravity" | "gemini" | "pi" | "omp" | "opencode" | "") {
        if m == "neon" || m.starts_with("gemini-4") || m.starts_with("gemini-5") {
            return true;
        }
        if m.starts_with("gemini-3-pro") || m.starts_with("gemini-3.5-pro") || m.starts_with("gemini-2.5-pro") {
            return true;
        }
        if let Some(rest) = m.strip_prefix("gemini-") {
            if leading_major(rest).is_some_and(|v| v >= 4) {
                return true;
            }
        }
    }

    // Grok frontier family: Grok 4+, Grok 5+
    if matches!(provider, "grok" | "") {
        if let Some(rest) = m.strip_prefix("grok-") {
            if leading_major(rest).is_some_and(|v| v >= 4) {
                return true;
            }
        }
    }

    false
}

fn leading_major(s: &str) -> Option<u32> {
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() { None } else { digits.parse().ok() }
}

fn matches_custom_list(provider: &str, model: &str, list: &str) -> bool {
    for raw in list.split([',', '\n']) {
        let pat = raw.trim().to_ascii_lowercase();
        if pat.is_empty() { continue }
        let (pat_prov, pat_model) = match pat.split_once('/') {
            Some((p, m)) => (p.trim(), m.trim()),
            None => ("", pat.as_str()),
        };
        if !pat_prov.is_empty() && pat_prov != "*" && pat_prov != provider {
            continue;
        }
        if glob_match(pat_model, model) {
            return true;
        }
    }
    false
}

fn glob_match(pat: &str, text: &str) -> bool {
    if pat == "*" { return true }
    if let Some(prefix) = pat.strip_suffix('*') {
        return text.starts_with(prefix);
    }
    pat == text
}

