//! Model names as people say them: "sol6.2medium", "Sol 6.2 medium" and "gpt 6.2 sol" are Codex's `gpt-6.2-sol` at effort `medium`.
//! An agent asked to "spin up a codex subagent with sol6.2medium" used to pass the words as the model and the child failed with
//! "model not found". `resolve` maps a loose name to one exact id of the provider's catalog (the `models` info in force: what the hub
//! detected, settings/models.rs) and a trailing effort word to the effort, when exactly one model matches; else its error names the
//! closest exact ids so the agent can ask again. `listing` is the `model_list` tool's answer (agents/mcp.rs).
//!
//! How a name is compared: case, spaces, dots and dashes do not matter, nor the order of the words. A name is cut into letter runs and
//! digit runs ("sol6.2medium" → sol, 6, 2, medium); its words must all be words of the model's id (or of its label, "Opus 5.5 · ..."), and its
//! numbers, when it has any, must be the id's numbers in order ("6.2" never matches 6.1 or 2.6). Of several models that match, the one
//! with the fewest words the name left out wins (gpt-6.2-sol over gpt-6.2-sol-mini for "sol 6.2"); a tie is ambiguous.
use super::model_compat::{model_compatible, model_owner, PROVIDERS};
use serde_json::{json, Value};

/// Effort words and what they mean ("extra high" and "x-high" are xhigh).
const EFFORTS: &[(&str, &str)] = &[("off", "off"), ("none", "off"), ("auto", "auto"), ("minimal", "minimal"), ("min", "minimal"), ("low", "low"), ("medium", "medium"), ("med", "medium"),
    ("mid", "medium"), ("high", "high"), ("xhigh", "xhigh"), ("max", "max"), ("maximum", "max"), ("ultra", "ultra"), ("persistent", "persistent"), ("persist", "persistent")];
/// Words the name may carry that are not in any id: the provider's own name ("codex sol 6.2") and filler.
const FILLER: &[&str] = &["model", "effort", "reasoning", "thinking", "agy", "google"];

/// A model and the effort it runs at ("" for the provider's default).
#[derive(Debug, Clone, PartialEq)]
pub struct Found { pub model: String, pub effort: String }

#[derive(Debug, Clone, PartialEq)]
struct Words { letters: Vec<String>, nums: Vec<String> }
/// Letter runs and digit runs, lowercased; everything else separates. Digit runs lose leading zeros ("05" is 5).
fn words(s: &str) -> (Words, Vec<String>) {
    let (mut letters, mut nums, mut order) = (vec![], vec![], vec![]);
    let mut cur = String::new(); let mut kind = 0u8; // 1 letters, 2 digits
    let flush = |cur: &mut String, kind: u8, letters: &mut Vec<String>, nums: &mut Vec<String>, order: &mut Vec<String>| {
        if cur.is_empty() { return }
        let w = if kind == 2 { let t = cur.trim_start_matches('0'); if t.is_empty() { "0".to_string() } else { t.to_string() } } else { cur.clone() };
        if kind == 2 { nums.push(w.clone()) } else { letters.push(w.clone()) }
        order.push(w); cur.clear();
    };
    for c in s.chars().flat_map(char::to_lowercase) {
        let k = if c.is_ascii_alphabetic() { 1 } else if c.is_ascii_digit() { 2 } else { 0 };
        if k != kind { flush(&mut cur, kind, &mut letters, &mut nums, &mut order) }
        kind = k; if k != 0 { cur.push(c) }
    }
    flush(&mut cur, kind, &mut letters, &mut nums, &mut order);
    (Words { letters, nums }, order)
}

/// A catalog row: its id, its label and the forms a name may match (the id, each part of the label).
#[derive(Debug, Clone)]
struct Row { id: String, label: String, forms: Vec<Words> }
fn rows(info: &Value, provider: &str) -> Vec<Row> {
    let about = &info["about"][provider];
    let mut ids: Vec<String> = info[provider].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    for a in info["accepts"][provider].as_array().into_iter().flatten().filter_map(Value::as_str) { if !ids.iter().any(|i| i == a) { ids.push(a.to_string()) } }
    ids.into_iter().filter(|i| !i.eq_ignore_ascii_case("default")).map(|id| {
        let label = about["labels"][&id].as_str().unwrap_or("").to_string();
        let mut forms = vec![words(&id).0];
        for part in label.split(" \u{b7} ").filter(|p| !p.trim().is_empty()) { let w = words(part).0; if !forms.contains(&w) { forms.push(w) } }
        Row { id, label, forms }
    }).collect()
}

/// The efforts `model` of `provider` takes: every valid level its CLI lists (`about.efforts`), else the provider's default list, else `keys::levels`.
/// Antigravity takes every level (its driver picks the model's nearest variant).
pub fn efforts(info: &Value, provider: &str, model: &str) -> Vec<String> {
    if provider == "antigravity" { return crate::present::keys::levels(provider).iter().map(|s| s.to_string()).collect() }
    crate::present::keys::model_efforts(Some(info), provider, model).into_iter().filter(|e| !e.is_empty()).collect()
}

fn effort_word(w: &str) -> Option<&'static str> { EFFORTS.iter().find(|(k, _)| *k == w).map(|(_, v)| *v) }

/// How many of the row's words the name left out, at its best form; None when the name does not match it.
fn extra(r: &Row, q: &Words) -> Option<usize> {
    r.forms.iter().filter_map(|f| {
        let mut left = f.letters.clone();
        for l in &q.letters { let i = left.iter().position(|x| x == l)?; left.remove(i); }
        (q.nums.is_empty() || q.nums == f.nums).then_some(left.len())
    }).min()
}
/// Apply the same loose matching to a row of the live composer catalog.
pub(crate) fn alias_cost(id: &str, label: &str, name: &str) -> Option<usize> {
    let q = words(name).0;
    if q.letters.is_empty() { return None }
    let forms = std::iter::once(id).chain(label.split(" · ")).map(|s| words(s).0).collect();
    extra(&Row { id: id.into(), label: label.into(), forms }, &q)
}
/// The rows the name matches, best first, and whether the best is alone.
fn matches<'a>(rs: &'a [Row], q: &Words) -> Vec<(usize, &'a Row)> {
    if q.letters.is_empty() && q.nums.is_empty() { return vec![] }
    let mut m: Vec<(usize, &Row)> = rs.iter().filter_map(|r| extra(r, q).map(|e| (e, r))).collect();
    m.sort_by_key(|(e, _)| *e); m
}
fn unique<'a>(m: &[(usize, &'a Row)]) -> Option<&'a Row> { match m { [(_, r)] => Some(r), [(a, r), (b, _), ..] if a < b => Some(r), _ => None } }

/// The closest ids to a name that matched none: most shared words first (numbers count when they are the same).
fn closest<'a>(rs: &'a [Row], q: &Words, n: usize) -> Vec<&'a Row> {
    let score = |r: &Row| r.forms.iter().map(|f| { let l = q.letters.iter().filter(|l| f.letters.contains(l)).count() * 2; let d = if !q.nums.is_empty() && q.nums == f.nums { 3 } else { q.nums.iter().zip(&f.nums).take_while(|(a, b)| a == b).count() }; l + d }).max().unwrap_or(0);
    let mut s: Vec<(usize, &Row)> = rs.iter().map(|r| (score(r), r)).collect();
    s.sort_by(|a, b| b.0.cmp(&a.0));
    let any = s.iter().any(|(k, _)| *k > 0);
    s.into_iter().filter(|(k, _)| !any || *k > 0).take(n).map(|(_, r)| r).collect()
}
fn ids_with_efforts(info: &Value, provider: &str, rs: &[&Row]) -> String {
    rs.iter().map(|r| { let e = efforts(info, provider, &r.id); if e.is_empty() { r.id.clone() } else { format!("{} (efforts: {})", r.id, e.join(", ")) } }).collect::<Vec<_>>().join("; ")
}

/// Words a name may carry that no id needs: a provider's name ("codex sol 6.2") and filler; dropped when the name matched nothing with them.
fn noise(w: &str) -> bool { PROVIDERS.contains(&w) || FILLER.contains(&w) }
fn trimmed(q: &Words) -> Words { Words { letters: q.letters.iter().filter(|l| !noise(l)).cloned().collect(), nums: q.nums.clone() } }

/// The match of a name among one provider's models: Ok(Some) one model and the effort its trailing word names, Ok(None) no model,
/// Err the ambiguous best ones.
fn find(rs: &[Row], name: &str) -> Result<Option<(Row, String)>, Vec<Row>> {
    let (q, order) = words(name);
    let r = find_q(rs, &q, &order);
    if !matches!(r, Ok(None)) { return r }
    let q2 = trimmed(&q); if q2 == q { return r }
    let order2: Vec<String> = order.into_iter().filter(|w| !noise(w)).collect();
    find_q(rs, &q2, &order2)
}
fn find_q(rs: &[Row], q: &Words, order: &[String]) -> Result<Option<(Row, String)>, Vec<Row>> {
    // the whole name first: an id that carries an effort word (an Antigravity variant) is meant as it is
    let whole = matches(rs, q);
    if let Some((0, r)) = whole.first() { if unique(&whole).is_some() { return Ok(Some(((*r).clone(), String::new()))) } }
    // a trailing effort word ("medium", "x high", "extra high") is the effort
    let mut eff = String::new(); let mut q2 = q.clone();
    let n = order.len(); let last = order.last().map(String::as_str).unwrap_or("");
    if let Some(e) = effort_word(last) {
        if let Some(i) = q2.letters.iter().rposition(|l| l == last) { q2.letters.remove(i); eff = e.to_string() }
        if e == "high" && n >= 2 && (order[n - 2] == "x" || order[n - 2] == "extra") { if let Some(i) = q2.letters.iter().rposition(|l| *l == order[n - 2]) { q2.letters.remove(i); eff = "xhigh".into() } }
    }
    let m = if eff.is_empty() { whole } else { matches(rs, &q2) };
    if m.is_empty() { return Ok(None) }
    match unique(&m) { Some(r) => Ok(Some((r.clone(), eff))), None => { let best = m[0].0; Err(m.iter().filter(|(e, _)| *e == best).map(|(_, r)| (*r).clone()).collect()) } }
}

/// `raw` (a model as the agent gave it) and `effort` (as given, "" for none) for `provider`, against the `models` info `info`:
/// an exact id as it is; a loose name as the one id it matches, with the effort its trailing word names; a name of no listed model that is
/// shaped as one of the provider's ids (`gpt-7` on Codex, `vendor/model` on OpenCode) as it is, since the catalog may not list a new model yet.
/// The effort must be one the model takes. Err says why, with the closest exact ids.
pub fn resolve(info: &Value, provider: &str, raw: &str, effort: &str) -> Result<Found, String> {
    let m = raw.trim(); let effort = effort.trim().to_ascii_lowercase();
    let check = |model: &str, eff: &str| -> Result<String, String> {
        if eff.is_empty() { return Ok(String::new()) }
        let e = effort_word(eff).unwrap_or(eff);
        let ok = efforts(info, provider, model);
        if ok.iter().any(|x| x == e) { return Ok(e.to_string()) }
        let what = if model.is_empty() { format!("{provider}'s default model") } else { model.to_string() };
        Err(if ok.is_empty() { format!("{what} takes no effort level; leave effort out") } else { format!("{what} takes the efforts {}; \"{eff}\" is not one", ok.join(", ")) })
    };
    if m.is_empty() || m.eq_ignore_ascii_case("default") { return Ok(Found { model: String::new(), effort: check("", &effort)? }) }
    let rs = rows(info, provider);
    if let Some(r) = rs.iter().find(|r| r.id.eq_ignore_ascii_case(m)) { return Ok(Found { model: r.id.clone(), effort: check(&r.id, &effort)? }) }
    if rs.is_empty() { return Ok(Found { model: m.to_string(), effort: check(m, &effort)? }) } // nothing is known of this provider's models here: as before
    let low = m.to_ascii_lowercase();
    let shaped = !m.contains(char::is_whitespace) && model_compatible(provider, m, Some(info)) && (model_owner(&low) == Some(provider) || (low.contains('/') && matches!(provider, "opencode" | "pi" | "omp")));
    // Claude's catalog is its aliases: a full id (claude-opus-5-5, opus[1m]) is Claude Code's to take as it is, unless it ends in an effort word
    if provider == "claude" && shaped && effort_word(words(m).1.last().map(String::as_str).unwrap_or("")).is_none() { return Ok(Found { model: m.to_string(), effort: check(m, &effort)? }) }
    let hint = "Call model_list for the exact ids, then give model as one of them and effort separately.";
    match find(&rs, m) {
        Ok(Some((r, eff))) => {
            if !eff.is_empty() && !effort.is_empty() && effort_word(&effort).unwrap_or(&effort) != eff { return Err(format!("model \"{m}\" names the effort {eff} but effort is \"{effort}\"; give one")) }
            let e = if effort.is_empty() { eff } else { effort.clone() };
            Ok(Found { model: r.id.clone(), effort: check(&r.id, &e)? })
        }
        Err(tied) => Err(format!("model \"{m}\" matches several {provider} models: {}. Give one exact id. {hint}", ids_with_efforts(info, provider, &tied.iter().collect::<Vec<_>>()))),
        Ok(None) => {
            if shaped { return Ok(Found { model: m.to_string(), effort: check(m, &effort)? }) }
            // a model of another provider: say which
            for p in PROVIDERS.iter().filter(|p| **p != provider) {
                let other = rows(info, p);
                if let Ok(Some((r, eff))) = find(&other, m) { return Err(format!("model \"{m}\" is not a {provider} model; {} is {p}'s{}: give provider \"{p}\" and model \"{}\"{}.", r.id, if eff.is_empty() { String::new() } else { format!(" (effort {eff})") }, r.id, if eff.is_empty() { String::new() } else { format!(", effort \"{eff}\"") })) }
            }
            let (q, _) = words(m);
            Err(format!("model \"{m}\" is not one {provider} lists here. Closest: {}. {hint}", ids_with_efforts(info, provider, &closest(&rs, &trimmed(&q), 5))))
        }
    }
}

/// The `model_list` tool's answer: each provider's exact model ids with labels and efforts (`provider`: one only; `query`: the models
/// that name matches, and `resolved` when it is one model).
/// The speeds `model` of `provider` runs at ("" its default): normal, then fast / ultrafast where it takes them (agents/speed.rs).
fn speeds(info: &Value, provider: &str, model: &str) -> Vec<&'static str> { std::iter::once("normal").chain(crate::agents::speed::takes(info, provider, model)).collect() }
pub fn listing(info: &Value, provider: &str, query: &str) -> Value {
    let provider = provider.trim().to_ascii_lowercase(); let query = query.trim();
    let mut out = vec![]; let mut resolved = vec![];
    for p in PROVIDERS.iter().filter(|p| provider.is_empty() || **p == provider) {
        if info.get(*p).and_then(Value::as_array).is_none() { continue }
        let rs = rows(info, p);
        let shown: Vec<&Row> = if query.is_empty() { rs.iter().collect() } else {
            match find(&rs, query) {
                Ok(Some((r, eff))) => { resolved.push(json!({"provider":p,"model":r.id,"effort":eff})); rs.iter().filter(|x| x.id == r.id).collect() }
                Err(tied) => rs.iter().filter(|x| tied.iter().any(|t| t.id == x.id)).collect(),
                Ok(None) => vec![],
            }
        };
        if !query.is_empty() && shown.is_empty() { continue }
        let models: Vec<Value> = shown.iter().map(|r| json!({"id":r.id,"label":if r.label.is_empty() { r.id.clone() } else { r.label.clone() },"efforts":efforts(info, p, &r.id),"speeds":speeds(info, p, &r.id)})).collect();
        let installed = crate::settings::models::is_installed(info, p);
        out.push(json!({"provider":p,"installed":installed,"defaultEfforts":efforts(info, p, ""),"defaultSpeeds":speeds(info, p, ""),"models":models}));
    }
    let mut v = json!({"providers":out,"note":"Pass model as an exact id from this list and effort as a separate field (delegate_task, thread_launch, thread_update), and speed (delegate_task, thread_launch) as one of the model's speeds. An empty model is the provider's default. Never guess an id."});
    if !query.is_empty() {
        if resolved.len() == 1 { v["resolved"] = resolved.remove(0) } else if resolved.len() > 1 { v["resolved"] = Value::Array(resolved) }
        if v["providers"].as_array().map_or(true, Vec::is_empty) {
            let mut near = vec![];
            for p in PROVIDERS.iter().filter(|p| provider.is_empty() || **p == provider) { let rs = rows(info, p); let (q, _) = words(query); for r in closest(&rs, &trimmed(&q), 3) { near.push(json!({"provider":p,"model":r.id,"efforts":efforts(info, p, &r.id)})) } }
            v["closest"] = Value::Array(near);
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> Value {
        json!({
            "claude": ["fable", "opus", "sonnet", "haiku"],
            "codex": ["gpt-6.2-sol", "gpt-6.2-astra", "gpt-6.1-sol", "gpt-6.1-terra", "gpt-6-luna", "gpt-5.6-codex"],
            "antigravity": ["gemini-4-neon", "gemini-4-carbon", "claude-sonnet-5-5"],
            "opencode": ["openai/gpt-6", "anthropic/claude-sonnet-5"],
            "grok": [], "muse": [], "pi": [], "omp": [],
            "about": {
                "claude": {"labels": {"opus": "Opus 5.5 \u{b7} claude-opus-5-5", "fable": "Fable 5.1 \u{b7} claude-fable-5-1", "haiku": "Haiku 4.5 \u{b7} claude-haiku-4-5", "sonnet": "Sonnet 5 \u{b7} claude-sonnet-5"},
                    "efforts": {"default": ["low", "medium", "high", "xhigh", "max"], "haiku": []}},
                "codex": {"labels": {"gpt-6.2-sol": "GPT-6.2-Sol \u{b7} Frontier"}, "efforts": {"gpt-6.2-sol": ["low", "medium", "high", "xhigh", "max"], "gpt-6-luna": ["low", "medium"]}}
            }
        })
    }
    fn ok(p: &str, raw: &str) -> (String, String) { let f = resolve(&info(), p, raw, "").unwrap_or_else(|e| panic!("{raw}: {e}")); (f.model, f.effort) }
    fn sm(a: &str, b: &str) -> (String, String) { (a.to_string(), b.to_string()) }

    #[test] fn loose_names_find_the_one_codex_model_and_its_effort() {
        for raw in ["sol6.2medium", "Sol 6.2 medium", "gpt 6.2 sol medium", "GPT-6.2-SOL-MEDIUM", "6.2 sol, medium", "codex sol 6.2 medium"] { assert_eq!(ok("codex", raw), sm("gpt-6.2-sol", "medium"), "{raw}") }
        assert_eq!(ok("codex", "gpt 6.2 sol"), sm("gpt-6.2-sol", ""));
        assert_eq!(ok("codex", "gpt-6.2-sol"), sm("gpt-6.2-sol", ""), "an exact id is kept as it is");
        assert_eq!(ok("codex", "astra 6.2 x-high"), sm("gpt-6.2-astra", "xhigh"));
        assert_eq!(ok("codex", "terra6.1 extra high"), sm("gpt-6.1-terra", "xhigh"));
        assert_eq!(ok("codex", "luna 6 low"), sm("gpt-6-luna", "low"));
        assert_eq!(ok("antigravity", "Gemini 4 Neon high"), sm("gemini-4-neon", "high"));
        assert_eq!(ok("claude", "Opus 5.5 high"), sm("opus", "high"), "a Claude alias by its label");
        assert_eq!(ok("claude", "claude-opus-5-5"), sm("claude-opus-5-5", ""), "a full Claude id the aliases do not list is kept");
        assert_eq!(ok("codex", "gpt-7"), sm("gpt-7", ""), "a Codex-shaped id no catalog lists yet is kept");
        assert_eq!(ok("opencode", "openai/gpt-7"), sm("openai/gpt-7", ""));
        assert_eq!(ok("codex", ""), sm("", ""));
        assert_eq!(resolve(&info(), "codex", "sol 6.2", "High").unwrap(), Found { model: "gpt-6.2-sol".into(), effort: "high".into() }, "an effort given apart");
        assert_eq!(resolve(&info(), "codex", "astra 6.2 persistent", "").unwrap(), Found { model: "gpt-6.2-astra".into(), effort: "persistent".into() });
        assert_eq!(resolve(&info(), "codex", "astra 6.2 ultra", "").unwrap(), Found { model: "gpt-6.2-astra".into(), effort: "ultra".into() });
    }
    #[test] fn several_or_no_matches_name_the_closest_exact_ids() {
        let e = resolve(&info(), "codex", "sol medium", "").unwrap_err();
        assert!(e.contains("matches several codex models") && e.contains("gpt-6.2-sol (efforts: low, medium, high, xhigh, max)") && e.contains("gpt-6.1-sol") && !e.contains("astra"), "{e}");
        let e = resolve(&info(), "codex", "sol 6.3 medium", "").unwrap_err();
        assert!(e.contains("is not one codex lists here") && e.contains("Closest: gpt-6.2-sol") && e.contains("model_list"), "{e}");
        let e = resolve(&info(), "codex", "neon 4", "").unwrap_err();
        assert!(e.contains("gemini-4-neon is antigravity's") && e.contains("provider \"antigravity\""), "{e}");
        assert!(resolve(&info(), "codex", "zzz", "").unwrap_err().contains("Closest: "), "no word in common still lists ids");
    }
    #[test] fn an_effort_the_model_does_not_take_is_refused() {
        assert!(resolve(&info(), "codex", "luna 6 high", "").unwrap_err().contains("gpt-6-luna takes the efforts low, medium"));
        assert!(resolve(&info(), "claude", "haiku", "high").unwrap_err().contains("haiku takes no effort level"));
        assert!(resolve(&info(), "codex", "sol 6.2 medium", "high").unwrap_err().contains("give one"));
        assert_eq!(efforts(&info(), "codex", "gpt-6.2-sol"), ["low", "medium", "high", "xhigh", "max"], "all CLI-reported levels are preserved");
    }
    #[test] fn words_ignore_case_spacing_and_separators() {
        assert_eq!(words("sol6.2medium").1, ["sol", "6", "2", "medium"]);
        assert_eq!(words("GPT-6.2-Sol").0, words("gpt 6 2 sol").0);
        assert_eq!(words("claude-fable-5-2[1m]").1, ["claude", "fable", "5", "2", "1", "m"]);
    }
    #[test] fn the_listing_has_each_providers_ids_labels_and_efforts() {
        let v = listing(&info(), "", "");
        let codex = v["providers"].as_array().unwrap().iter().find(|p| p["provider"] == "codex").unwrap();
        assert_eq!(codex["models"][0], json!({"id":"gpt-6.2-sol","label":"GPT-6.2-Sol \u{b7} Frontier","efforts":["low","medium","high","xhigh","max"],"speeds":["normal"]}));
        let claude = v["providers"].as_array().unwrap().iter().find(|p| p["provider"] == "claude").unwrap();
        let speeds = |id: &str| claude["models"].as_array().unwrap().iter().find(|m| m["id"] == id).unwrap()["speeds"].clone();
        assert_eq!((speeds("opus"), speeds("sonnet")), (json!(["normal", "fast"]), json!(["normal"])), "each model's speeds (agents/speed.rs)");
        assert_eq!(codex["models"].as_array().unwrap().len(), 6);
        let v = listing(&info(), "codex", "sol6.2medium");
        assert_eq!(v["resolved"], json!({"provider":"codex","model":"gpt-6.2-sol","effort":"medium"}));
        assert_eq!(v["providers"].as_array().unwrap().len(), 1);
        let v = listing(&info(), "", "sol");
        assert!(v.get("resolved").is_none() && v["providers"][0]["models"].as_array().unwrap().len() == 2, "{v}");
        let v = listing(&info(), "codex", "quux");
        assert!(v["providers"].as_array().unwrap().is_empty() && !v["closest"].as_array().unwrap().is_empty(), "{v}");
    }
}
