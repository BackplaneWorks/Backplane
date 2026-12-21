//! The desktop's Add project dialog in Clone from git (present/picker.rs draws the rest): the tabs, the repository step (the field takes an
//! address or `owner/repo`; the person's GitHub repositories are suggested under it), and the clone's own step (its progress, Cancel,
//! Try again, Sign in to GitHub, and Open when it is done). The session holds `@proj.mode`, `@proj.text`, `@proj.clone`, `@proj.job`,
//! `@proj.nothread`, `@proj.signin`; every row names its action, as the folder rows do.
use serde_json::{json, Value};

fn d<'a>(drafts: &'a Value, k: &str) -> &'a str { drafts[k].as_str().unwrap_or("") }

/// The two ways to add a project, the one on show marked.
pub fn tabs(clone: bool) -> Value {
    json!([{"label": "Open folder", "action": "proj-mode", "value": "folder", "on": !clone}, {"label": "Clone from git", "action": "proj-mode", "value": "clone", "on": clone}])
}
/// GitHub's sign-in box, while one was asked for here (`@proj.signin`) and is under way or just ended.
pub fn signin(drafts: &Value) -> Value {
    if d(drafts, "@proj.signin").is_empty() { return Value::Null }
    let s = super::gh::signin_now();
    if s["state"].as_str().unwrap_or("").is_empty() || s["state"] == "cancelled" { return Value::Null }
    s
}

/// Whether the field's text gets the "isn't a repository address" line: something typed that is no address and matches none of the person's
/// repositories (signed out, nothing matches: the field was silent on `notaurl`); never while their list is still loading.
fn bad_address(t: &str, rows: bool, loading: bool) -> bool { !t.is_empty() && !rows && !loading && super::parse(t).is_none() }
/// The repository step: what the field holds as an address (its Clone row), then the person's repositories that match.
pub fn repo_step(drafts: &Value, home: &str) -> Value {
    let text = d(drafts, "@proj.text").to_string();
    let mut items: Vec<Value> = vec![];
    if let Some(r) = super::parse(&text) {
        items.push(json!({"label": format!("Clone {}", super::shown(&r)), "action": "proj-clone", "value": text.trim(), "kind": "add"}));
    }
    let (rows, more, state, loading) = super::gh::repos_now(&text, 12);
    // A separate action preserves the normal repository picker. Let clone.start
    // choose a free folder at click time. Never run a pending prompt implicitly.
    let quick = d(drafts, "@proj.first").is_empty() && !rows.is_empty();
    let parent = quick.then(|| super::tilde(&super::default_parent(home), home));
    for r in &rows {
        let mut it = json!({"label": r.name, "action": "proj-clone", "value": r.value(), "kind": "repo", "sub": r.description});
        if r.private { it["tag"] = json!("private"); }
        items.push(it);
        if let Some(parent) = &parent {
            if let Some(row) = quick_clone(&r.value(), parent) { items.push(row); }
        }
    }
    if rows.is_empty() {
        if loading { items.push(json!({"label": "Loading your GitHub repositories…", "action": "", "value": "", "kind": "note"})); }
        else if state == "signedout" { items.push(json!({"label": "Sign in to GitHub to see your repositories here", "action": "proj-gh-signin", "value": "", "kind": "repo", "icon": "github"})); }
        else if !super::gh::state_hint(state).is_empty() && text.trim().is_empty() { items.push(json!({"label": super::gh::state_hint(state), "action": "", "value": "", "kind": "note"})); }
    }
    let t = text.trim();
    let error = if bad_address(t, !rows.is_empty(), loading) { "That isn't a repository address: paste an https or ssh URL, or owner/repo." } else { "" };
    json!({"mode": "clone", "tabs": tabs(true), "icon": "git", "text": text, "hint": "Repository: https or ssh URL, or owner/repo", "error": error, "items": items, "more": more.saturating_sub(rows.len()), "cut": false, "signin": signin(drafts)})
}

fn quick_clone(value: &str, parent: &str) -> Option<Value> {
    let repo = super::parse(value)?;
    if repo.github.is_empty() { return None }
    Some(json!({"label": format!("Clone {} into {}", repo.github, parent),
        "action": "proj-clone-go", "value": format!("{value}\u{1f}"), "kind": "add"}))
}

/// The clone's step: its progress and what can be done with it now.
pub fn job_step(drafts: &Value, home: &str) -> Value {
    let id = d(drafts, "@proj.job");
    let Some(j) = super::job(id) else {
        return json!({"mode": "clone", "tabs": tabs(true), "icon": "git", "text": "", "hint": "", "error": "That clone is gone (the hub restarted). Start it again.", "items": [{"label": "Back", "action": "proj-clone-back", "value": "", "kind": "add"}], "more": 0, "cut": false});
    };
    let mut job = j.json(home);
    let act = |label: &str, action: &str, value: &str, kind: &str| json!({"label": label, "action": action, "value": value, "kind": kind});
    let open = format!("{}\u{1f}{}", j.thread, j.project);
    let actions: Vec<Value> = match j.state {
        super::State::Running => vec![act("Cancel", "proj-clone-cancel", id, "secondary")],
        super::State::Failed => { let mut v = vec![act("Try again", "proj-clone-retry", id, "primary")]; if j.auth && j.github { v.push(act("Sign in to GitHub", "proj-gh-signin", "", "secondary")); } v.push(act("Back", "proj-clone-back", id, "secondary")); v }
        super::State::Cancelled => vec![act("Try again", "proj-clone-retry", id, "primary"), act("Back", "proj-clone-back", id, "secondary")],
        super::State::Done => vec![act(if j.thread.is_empty() { "Open the project" } else { "Open the thread" }, "proj-clone-open", &open, "primary")],
    };
    job["actions"] = json!(actions);
    job["title"] = json!(match j.state { super::State::Done => format!("Cloned {} into {}", j.repo, super::tilde(&j.dest, home)), super::State::Cancelled => format!("Stopped cloning {}", j.repo), _ => format!("Cloning {} into {}", j.repo, super::tilde(&j.dest, home)) });
    // done with nothing the person must read: the window goes to it by itself (`open`); with notes, they are read first and Open goes
    if j.state == super::State::Done && !j.hold { job["open"] = json!({"thread": j.thread, "project": j.project}); }
    json!({"mode": "clone", "tabs": tabs(true), "icon": "git", "text": "", "hint": "", "error": "", "items": [], "more": 0, "cut": false, "job": job, "signin": signin(drafts)})
}

/// The destination step's own rows (the folder rows follow, from present/picker.rs): the repository being cloned (Change goes back to the
/// repository step) and whether its first thread is made.
pub fn dest_header(drafts: &Value) -> (Value, Value) {
    let clone = d(drafts, "@proj.clone");
    let shown = super::parse(clone).map(|r| super::shown(&r)).unwrap_or_else(|| clone.to_string());
    let repo = json!({"label": shown, "action": "proj-clone-back", "value": "", "change": "Change"});
    let on = d(drafts, "@proj.nothread").is_empty();
    (repo, json!({"label": "Start a thread in it", "action": "proj-clone-thread", "value": if on { "off" } else { "on" }, "kind": "toggle", "on": on}))
}

#[cfg(test)]
mod address_tests {
    #[test] fn quick_clone_preserves_the_account_and_uses_the_hub_default() {
        let row = super::quick_clone("https://alex@github.com/example/widget.git", "~/Documents").unwrap();
        assert_eq!(row["action"], "proj-clone-go");
        assert_eq!(row["value"], "https://alex@github.com/example/widget.git\u{1f}");
        assert_eq!(row["label"], "Clone example/widget into ~/Documents");
        assert!(super::quick_clone("example/widget\u{1f}/other", "~").is_none());
        assert!(super::quick_clone("file:///local", "~").is_none());
    }
    #[test] fn text_that_is_no_address_and_finds_no_repository_says_so() {
        assert!(super::bad_address("notaurl", false, false), "signed out or nothing matches: say what it needs");
        assert!(!super::bad_address("kicad", true, false), "a search that finds repositories is fine");
        assert!(!super::bad_address("notaurl", false, true), "still loading");
        assert!(!super::bad_address("", false, false) && !super::bad_address("owner/repo", false, false) && !super::bad_address("https://github.com/o/r", false, false));
    }
}
