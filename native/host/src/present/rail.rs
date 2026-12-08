//! The ordered entries for a thread's right rail.
use serde_json::{json, Value};

#[derive(Default)]
pub struct RailInput<'a> {
    pub board: bool,
    pub schematic: bool,
    pub mech: bool,
    pub gerbers: bool,
    pub simulation: bool,
    pub altium: bool,
    pub no_project: bool,
    pub page: &'a str,
    pub diff: bool,
    /// Page kinds currently present anywhere in the thread's viewer layout (each entry gets
    /// `"present": true`, while `"state": "on"` remains only the focused tile's kind).
    pub present: &'a [&'a str],
    /// Open ERC/DRC findings of the project's design and whether one is an error: Review's badge (none at 0).
    pub findings: (usize, bool),
}

/// The entry just added is offered from `owner`'s header: not drawn on the rail.
fn under(entries: &mut [Value], owner: &str) { if let Some(row) = entries.last_mut() { row["under"] = json!(owner); row["fold"] = json!(true); } }

/// A badge's count as drawn: at most two digits.
fn count(n: usize) -> String { if n > 99 { "99+".into() } else { n.to_string() } }

/// The signals that come from the hub's live info (present/thread.rs has it, the viewer's page does not): Diff's count of the files the
/// thread changed (`rail.diff`, files/mod.rs), Browser's dot while a page is loaded, and Terminal's dot (`terminal`, from `rail.term`,
/// term/mod.rs: "run" while a chat terminal runs a command, "idle" while only the panel's shell is alive). Nothing at zero, nothing on an
/// entry that cannot open.
pub fn live(rail: &mut Value, diff_files: usize, browser: bool, terminal: &str) {
    for row in rail.as_array_mut().into_iter().flatten() {
        if row["state"] == "disabled" { continue }
        if row["id"] == "diff" && diff_files > 0 { row["badge"] = json!({"text": count(diff_files), "tone": "accent"}); }
        if row["id"] == "browser" && browser { row["badge"] = json!({"tone": "ok"}); }
        if row["id"] == "terminal" { match terminal { "run" => row["badge"] = json!({"tone": "ok"}), "idle" => row["badge"] = json!({"tone": "dim"}), _ => {} } }
    }
}
/// The one rule for a room's page, for the desktop's presenter (present/screen.rs) and the `viewer.rail` RPC (data/ext.rs) alike. A plain
/// room (or a linked machine's bot) has no thread: `rail` is folded to the terminal, which says the room's own shell (`terminal`: "run",
/// "idle" or ""), and true comes back. A swarm's page is drawn over the thread its viewer shows: that thread's rail stays as it is, false.
pub fn room(rail: &mut Value, swarm: bool, terminal: &str) -> bool {
    if swarm { return false }
    off(rail); live(rail, 0, false, terminal);
    true
}
/// The thread that carries a project's page panes (`viewer.rail {project}`, data/ext.rs), from the project's live threads as (id, last
/// activity): `prefer` (the one the client showed last for that project) while it is one of them, so the panes never move under the
/// person because another thread got busier; else the most recent, the id breaking a tie; "" for a project with no thread.
pub fn host<'a>(threads: impl Iterator<Item = (&'a str, u64)>, prefer: &str) -> String {
    let all: Vec<(&str, u64)> = threads.collect();
    if !prefer.is_empty() && all.iter().any(|(id, _)| *id == prefer) { return prefer.to_string() }
    all.into_iter().max_by_key(|(id, at)| (*at, *id)).map(|(id, _)| id.to_string()).unwrap_or_default()
}
/// A terminal's word for `key` (a thread, or `room:<id>`) in the hub's `rail.term` info: "run", "idle" or "".
pub fn terminal(hub_info: &Value, key: &str) -> String {
    serde_json::from_str::<Value>(hub_info["rail.term"].as_str().unwrap_or("")).ok().and_then(|m| m[key].as_str().map(str::to_string)).unwrap_or_default()
}
/// A page with no thread open (a room's, a linked machine's bot's): every entry but the terminal cannot open, so it folds and says why.
pub fn off(rail: &mut Value) {
    for row in rail.as_array_mut().into_iter().flatten() {
        // no badge of the thread last on show stays, the terminal's included: the page's own terminal is said after (`live`)
        if let Some(o) = row.as_object_mut() { o.remove("badge"); }
        if row["id"] == "terminal" { continue }
        row["state"] = json!("disabled"); row["fold"] = json!(true); row["present"] = json!(false); row["why"] = json!("Open a thread to use this");
    }
}
/// The files the thread changed, from the hub's `rail.diff` info: a JSON object of thread to count.
pub fn diff_files(hub_info: &Value, thread: &str) -> usize {
    serde_json::from_str::<Value>(hub_info["rail.diff"].as_str().unwrap_or("")).ok().and_then(|m| m[thread].as_u64()).unwrap_or(0) as usize
}

pub fn rail(input: RailInput<'_>) -> Value {
    prof!("present.rail");
    let mut entries = Vec::new();
    let page = if input.diff && !input.no_project { "diff" } else { input.page };
    let add = |entries: &mut Vec<Value>, id: &str, label, icon, group, key, why: Option<&str>| {
        let state = if page == id { "on" } else if why.is_some() { "disabled" } else { "off" };
        let present = state == "on" || input.present.contains(&id);
        let mut entry = json!({ "id": id, "label": label, "icon": icon, "group": group, "key": key, "state": state, "present": present });
        if let Some(why) = why.filter(|_| page != id) { entry["why"] = json!(why); }
        // An entry that cannot open is not drawn on the rail (`fold`); it stays in the list for the palette, which says why.
        if state == "disabled" { entry["fold"] = json!(true); }
        // Live signal: a count with a tone (clients draw an error filled and a warning outlined), or a dot. Nothing at zero.
        let badge = match id {
            "review" if input.findings.0 > 0 => Some(json!({"text": count(input.findings.0), "tone": if input.findings.1 { "bad" } else { "warn" }})),
            _ => None,
        };
        if let Some(badge) = badge.filter(|_| state != "disabled") { entry["badge"] = badge; }
        entries.push(entry);
    };
    if !input.no_project {
        let no_board = (!input.board).then_some("No board in this project");
        add(&mut entries, "board", "Board", "circuit-board", "design", "b", no_board);
        add(&mut entries, "schematic", "Schematic", "cpu", "design", "s", (!input.schematic).then_some("No schematic in this project"));
        add(&mut entries, "3d", "3D", "box", "design", "3", no_board);
        // Mech is a design view like the board's own: it sits with them, not in a group of its own.
        add(&mut entries, "mech", "Mech", "wrench", "design", "m", (!input.mech).then_some("No mechanical parts in this project"));
        // The rare design views are offered from their owner's header, not as rail rows of their own (`under`: a Gerbers toggle on the
        // Board page, Simulate on the Schematic page); their keys and the palette stay, and the owner's row is lit while one is on show.
        if input.gerbers || page == "gerbers" { add(&mut entries, "gerbers", "Gerbers", "layers", "design", "g", None); under(&mut entries, "board"); }
        if input.simulation && input.schematic && !input.altium { add(&mut entries, "simulation", "Simulation", "gauge", "design", "i", None); under(&mut entries, "schematic"); }
        // Split is a layout of the design views, not a view: group "layout" is not drawn as a rail button
        // (clients offer it from the pane's layout control and its key); the row stays for its state and why.
        add(&mut entries, "split", "Split", "layout-panel-left", "layout", "v", (!(input.board && input.schematic)).then_some("Split needs a board and a schematic"));
    }
    add(&mut entries, "files", "Files", "folder", "work", "f", None);
    if !input.no_project {
        add(&mut entries, "diff", "Diff", "diff", "work", "d", None);
        // Review is the design's BOM, checks, comments and release: with no board and no schematic it has nothing to show.
        add(&mut entries, "review", "Review", "circle-check", "work", "r", (!(input.board || input.schematic)).then_some("Nothing to review without a board or a schematic"));
    }
    add(&mut entries, "browser", "Browser", "globe", "work", "w", None);
    add(&mut entries, "terminal", "Terminal", "terminal", "tools", "`", None);
    Value::Array(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_availability_and_selection() {
        for board in [false, true] { for schematic in [false, true] { for mech in [false, true] {
            for page in ["", "board", "schematic", "3d", "split", "mech", "files", "diff", "review", "browser", "terminal"] {
                for diff in [false, true] {
                    let rows = rail(RailInput { board, schematic, mech, page, diff, ..Default::default() });
                    let ids = ["board", "schematic", "3d", "mech", "split", "files", "diff", "review", "browser", "terminal"];
                    let enabled = [board, schematic, board, mech, board && schematic, true, true, board || schematic, true, true];
                    assert_eq!(rows.as_array().unwrap().len(), ids.len());
                    for ((row, id), enabled) in rows.as_array().unwrap().iter().zip(ids).zip(enabled) {
                        assert_eq!(row["id"], id);
                        assert_eq!(row["state"], if id == if diff { "diff" } else { page } { "on" } else if !enabled { "disabled" } else { "off" });
                        assert_eq!(row.get("why").is_some(), row["state"] == "disabled");
                    }
                }
            }
        }}}
    }

    #[test]
    fn every_rail_action_has_a_label_for_its_tooltip_and_palette_an_icon_and_a_distinct_key() {
        let rows = rail(RailInput { board: true, schematic: true, mech: true, gerbers: true, simulation: true, ..Default::default() });
        let mut keys = std::collections::HashSet::new();
        for row in rows.as_array().unwrap() {
            for field in ["id", "label", "icon"] {
                assert!(row[field].as_str().is_some_and(|s| !s.is_empty()), "{row} lacks {field}");
            }
            let key = row["key"].as_str().unwrap();
            assert!(!key.is_empty() && keys.insert(key), "{row}");
        }
    }

    #[test]
    fn rail_optional_design_entries() {
        for gerbers in [false, true] { for simulation in [false, true] { for altium in [false, true] { for schematic in [false, true] {
            for page in ["gerbers", "simulation"] {
                let rows = rail(RailInput { gerbers, simulation, altium, schematic, page, ..Default::default() });
                let optional: Vec<_> = rows.as_array().unwrap().iter().skip(4).take_while(|r| r["group"] == "design").collect();
                let expected: Vec<_> = [("gerbers", gerbers || page == "gerbers"), ("simulation", simulation && schematic && !altium)].into_iter().filter_map(|(id, show)| show.then_some(id)).collect();
                assert_eq!(optional.len(), expected.len());
                for (row, id) in optional.iter().zip(expected) {
                    assert_eq!(row["id"], id);
                    assert_eq!(row["state"], if id == page { "on" } else { "off" });
                }
            }
        }}}}
    }

    #[test]
    fn mech_is_a_design_view_and_split_is_the_only_layout_row() {
        let rows = rail(RailInput { board: true, schematic: true, mech: true, gerbers: true, simulation: true, ..Default::default() });
        let group = |g: &str| -> Vec<_> { rows.as_array().unwrap().iter().filter(|r| r["group"] == g).map(|r| r["id"].as_str().unwrap().to_owned()).collect() };
        assert_eq!(group("design"), ["board", "schematic", "3d", "mech", "gerbers", "simulation"]);
        let drawn: Vec<_> = rows.as_array().unwrap().iter().filter(|r| r["fold"] != true && r["group"] != "layout").map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(drawn, ["board", "schematic", "3d", "mech", "files", "diff", "review", "browser", "terminal"], "the rare views add no row");
        let under: Vec<_> = rows.as_array().unwrap().iter().filter_map(|r| Some((r["id"].as_str()?, r["under"].as_str()?))).collect();
        assert_eq!(under, [("gerbers", "board"), ("simulation", "schematic")]);
        assert_eq!(group("layout"), ["split"]);
    }

    #[test]
    fn entries_that_cannot_open_fold_and_only_live_signals_badge() {
        let info = json!({"rail.diff": "{\"t1\":3}", "rail.term": "{\"t1\":\"run\",\"t2\":\"idle\"}"});
        let mut rows = rail(RailInput { board: true, findings: (120, true), ..Default::default() });
        live(&mut rows, diff_files(&info, "t1"), true, &terminal(&info, "t1"));
        let row = |id: &str| rows.as_array().unwrap().iter().find(|r| r["id"] == id).unwrap().clone();
        let drawn: Vec<_> = rows.as_array().unwrap().iter().filter(|r| r["fold"] != true && r["group"] != "layout").map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(drawn, ["board", "3d", "files", "diff", "review", "browser", "terminal"]);
        assert_eq!(row("schematic")["why"], "No schematic in this project");
        assert_eq!(row("diff")["badge"], json!({"text": "3", "tone": "accent"}));
        assert_eq!(row("review")["badge"], json!({"text": "99+", "tone": "bad"}));
        assert_eq!([row("browser")["badge"].clone(), row("terminal")["badge"].clone()], [json!({"tone": "ok"}), json!({"tone": "ok"})]);
        let mut code = rail(RailInput { findings: (2, false), ..Default::default() });
        live(&mut code, diff_files(&info, "t2"), false, &terminal(&info, "t2"));
        assert_eq!(terminal(&info, "t3"), "");
        let drawn: Vec<_> = code.as_array().unwrap().iter().filter(|r| r["fold"] != true).map(|r| r["id"].as_str().unwrap().to_owned()).collect();
        assert_eq!(drawn, ["files", "diff", "browser", "terminal"], "a code repository draws no design entry and no Review");
        for row in code.as_array().unwrap() {
            assert_eq!(row.get("badge"), (row["id"] == "terminal").then(|| json!({"tone": "dim"})).as_ref(), "{row}");
        }
        let warn = rail(RailInput { schematic: true, findings: (2, false), ..Default::default() });
        assert_eq!(warn.as_array().unwrap().iter().find(|r| r["id"] == "review").unwrap()["badge"], json!({"text": "2", "tone": "warn"}));
    }

    #[test]
    fn a_page_with_no_thread_folds_all_but_the_terminal() {
        let mut rows = rail(RailInput { board: true, schematic: true, findings: (3, true), page: "board", ..Default::default() });
        off(&mut rows); live(&mut rows, 4, true, "idle");
        for row in rows.as_array().unwrap() {
            let terminal = row["id"] == "terminal";
            assert_eq!((row["fold"] == true, row["state"] == "disabled"), (!terminal, !terminal), "{row}");
            assert_eq!(row.get("badge").is_some(), terminal);
        }
        let mut none = Value::Null; off(&mut none); assert!(none.is_null());
        // a plain room and a swarm's room, by the one rule both the presenter and the RPC use
        let thread = rail(RailInput { board: true, schematic: true, findings: (3, true), page: "board", ..Default::default() });
        let (mut plain, mut swarm) = (thread.clone(), thread.clone());
        assert!(room(&mut plain, false, "run") && !room(&mut swarm, true, "run"));
        assert_eq!(swarm, thread, "a swarm's page keeps the rail of the thread its viewer shows");
        let drawn: Vec<_> = plain.as_array().unwrap().iter().filter(|r| r["fold"] != true).map(|r| (r["id"].as_str().unwrap(), r["badge"]["tone"].as_str())).collect();
        assert_eq!(drawn, [("terminal", Some("ok"))]);
    }

    #[test]
    fn a_projects_page_is_carried_by_the_preferred_thread_else_its_most_recent() {
        let threads = [("t1", 10), ("t2", 30), ("t3", 30)];
        assert_eq!(host(threads.into_iter(), ""), "t3", "the most recent, the id breaking a tie");
        assert_eq!(host(threads.into_iter(), "t1"), "t1", "the one on show stays while it is the project's");
        assert_eq!(host(threads.into_iter(), "gone"), "t3", "a thread that left the project is not kept");
        assert_eq!(host(std::iter::empty(), "t1"), "");
    }

    #[test]
    fn no_project_rail_drops_design_diff_and_review() {
        let rows = rail(RailInput {
            board: true, schematic: true, mech: true, gerbers: true, simulation: true,
            altium: false, page: "files", diff: true, no_project: true, ..Default::default()
        });
        let ids: Vec<_> = rows.as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["files", "browser", "terminal"]);
        assert_eq!(rows[0]["state"], "on");
    }
}
