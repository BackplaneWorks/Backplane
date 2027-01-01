//! What Backplane-eCAD would save broken into a library is refused before it is sent. Up to 10.99.0-bp.18.6 it answers that it saved, but a
//! definition becomes an empty part, a renamed or derived symbol makes a library KiCad cannot open, and a board footprint keeps its turn
//! and side, and its zones their place on the board. A footprint copied with `overwrite` can also take the file of another one whose name
//! differs only in case, where the disk takes both names for one (Mac, Windows). Backplane-eCAD lists a capability for each of these once
//! it writes the whole part.
//!
//! It also deletes or replaces a footprint by asking the disk for the name, and a Mac or Windows disk answers for any name it takes for the
//! same one: deleting `r` removes `R`, and so does an accent written the other way. So a footprint is deleted or replaced only under a name
//! the library lists exactly. (Between the list and the write another program can still change the folder.)
use serde_json::{json, Value};
use std::future::Future;
use unicode_normalization::UnicodeNormalization;

const DEFINITION: &str = "library-save-definition";
const SYMBOLS: &str = "library-copy-symbols";
const FOOTPRINT: &str = "library-save-board-footprint";

/// Err(why) for a command that is not to be sent. `ask` sends a command to the KiCad this one would go to and gives its message. Only
/// library writes ask anything. Backplane-eCAD gives the version of the KiCad it follows, not its own, so it is asked what it can
/// do. Any other KiCad goes on.
pub async fn refused<F, R>(ask: F, ty: &str, msg: &Value) -> Result<(), String>
where
    F: Fn(&'static str, Value) -> R,
    R: Future<Output = Result<Value, String>>,
{
    let short = ty.rsplit('.').next().unwrap_or(ty);
    // (one without a type is refused by KiCad itself)
    let delete = short == "DeleteLibraryItems" && !msg["type"].is_null() && msg["type"] != "LT_SYMBOL" && msg["type"] != 1;
    let (cap, what, instead) = match short {
        "DeleteLibraryItems" if delete => ("", "", ""),
        "SaveLibraryItems" => (DEFINITION, "a part from its definition", "For a footprint, use lib_import with source_text (KiCad's own library text). For a symbol, register a library that has it with lib_table."),
        // (the type by name or number; one that is not given is not taken for a footprint)
        "ImportLibraryItems" if msg["dry_run"] != true && msg["type"] != "LT_FOOTPRINT" && msg["type"] != 2 =>
            (SYMBOLS, "every copied symbol whole", "Register the library that has the symbol in the project with lib_table (action upsert) and use it from there."),
        // (without `overwrite` the file that is there is found, and nothing is replaced)
        "ImportLibraryItems" if msg["dry_run"] != true && msg["overwrite"] == true =>
            (SYMBOLS, "a footprint over another one safely", "Copy it without overwrite, under a name the library does not have."),
        "SaveFootprintToLibrary" => (FOOTPRINT, "a footprint on the board as its library part", "Copy it from its library with lib_save and from."),
        _ => return Ok(()),
    };
    let r = ask("kiapi.backplane.GetCapabilities", json!({})).await?;
    let ours = r["fork_version"].as_str().is_some_and(|v| v.ends_with("+blood"));
    let able = r["capabilities"].as_array().is_some_and(|a| a.iter().any(|x| x == cap));
    if !ours {
        return Ok(());
    }
    if delete {
        let names: Option<Vec<&str>> = msg["names"].as_array().and_then(|a| a.iter().map(Value::as_str).collect());
        let Some(names) = names else { return Err("Nothing was deleted. names is a list of footprint names.".into()) };
        return listed(&ask, msg["library"].as_str().unwrap_or(""), &names).await.map_err(|why| format!("Nothing was deleted. {why}"));
    }
    if able {
        // (KiCad trims both, and takes the name from the board when none is given)
        if short == "SaveFootprintToLibrary" && msg["overwrite"] == true {
            let why = match msg["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) {
                Some(name) => listed(&ask, msg["library"].as_str().unwrap_or("").trim(), &[name]).await,
                None => Err("Give the name of the footprint to replace.".into()),
            };
            return why.map_err(|why| format!("Nothing was written to the library. {why} To save a new footprint, leave overwrite off."));
        }
        return Ok(());
    }
    Err(format!("This Backplane-eCAD does not save {what} yet. Nothing was written to the library. {instead}"))
}

/// Err(why) unless the footprint library lists every one of `names` exactly as written.
async fn listed<F, R>(ask: &F, library: &str, names: &[&str]) -> Result<(), String>
where
    F: Fn(&'static str, Value) -> R,
    R: Future<Output = Result<Value, String>>,
{
    let r = ask("kiapi.common.commands.GetLibraryItems", json!({"type": "LT_FOOTPRINT", "nickname": [library]})).await
        .map_err(|why| format!("The footprints of library '{library}' could not be listed: {why}"))?;
    let rows = r["items"].as_array().map(Vec::as_slice).unwrap_or_default();
    let have: Option<Vec<&str>> = rows.iter().filter(|i| i["library_nickname"] == library).map(|i| i["entry_name"].as_str()).collect();
    let Some(have) = have else { return Err(format!("The list of footprints in library '{library}' is incomplete.")) };
    if have.is_empty() {
        return Err(format!("No footprints are listed for library '{library}'. Name the library as the project's table does (lib_table lists them); one that is only a folder is added there first."));
    }
    let mut why = vec![];
    for name in names {
        // (KiCad writes these as _ in the file name, so the file it would take is another one than the name says)
        let odd = |c: char| c < ' ' || "<>:\"/\\|?*".contains(c);
        if have.contains(name) && !name.contains(odd) {
            continue;
        }
        let alike = |n: &str| n.replace(odd, "_").nfc().collect::<String>().to_lowercase();
        let near: Vec<String> = have.iter().filter(|h| *h != name && alike(h) == alike(name)).map(|h| format!("'{h}'")).collect();
        why.push(match near.len() {
            0 => format!("Library '{library}' has no footprint '{name}'."),
            _ => format!("Library '{library}' has no footprint written exactly '{name}', but it has {}, which can be the same file.", near.join(" and ")),
        });
    }
    if why.is_empty() { Ok(()) } else { Err(why.join(" ")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Whether the command goes on, and how often the server was asked.
    async fn goes(ty: &str, msg: Value, caps: &Value) -> (Result<(), String>, usize) {
        let asked = Mutex::new(0);
        let r = refused(|ty, q| {
            *asked.lock().unwrap() += 1;
            async move {
                if ty == "kiapi.backplane.GetCapabilities" { return Ok(caps.clone()) }
                assert_eq!((ty, &q["type"]), ("kiapi.common.commands.GetLibraryItems", &json!("LT_FOOTPRINT")));
                match &caps["list"] { Value::String(why) => Err(why.clone()), items => Ok(json!({"items": items})) }
            }
        }, ty, &msg).await;
        (r, asked.into_inner().unwrap())
    }
    fn server(version: &str, more: &[&str]) -> Value {
        let caps = [&["library-authoring"][..], more].concat();
        json!({"fork_version": version, "capabilities": caps})
    }
    const OURS: &str = "10.99.0-bp.17.5+blood";

    #[tokio::test]
    async fn what_would_be_saved_broken_is_refused_until_the_server_lists_it() {
        for (ty, msg, cap) in [
            ("SaveLibraryItems", json!({"type": "LT_SYMBOL"}), DEFINITION),
            ("SaveLibraryItems", json!({"type": "LT_FOOTPRINT"}), DEFINITION),
            ("ImportLibraryItems", json!({"type": "LT_SYMBOL"}), SYMBOLS),
            ("ImportLibraryItems", json!({"type": 1, "dry_run": false}), SYMBOLS),
            ("ImportLibraryItems", json!({}), SYMBOLS),
            ("ImportLibraryItems", json!({"type": "LT_FOOTPRINT", "overwrite": true}), SYMBOLS),
            ("SaveFootprintToLibrary", json!({}), FOOTPRINT),
        ] {
            let ty = format!("kiapi.backplane.{ty}");
            let others: Vec<&str> = [DEFINITION, SYMBOLS, FOOTPRINT].into_iter().filter(|c| *c != cap).collect();
            for old in [server(OURS, &others), json!({"fork_version": OURS})] {
                let why = goes(&ty, msg.clone(), &old).await.0.unwrap_err();
                assert!(why.contains("Nothing was written"), "{why}");
            }
            for able in [server(OURS, &[cap]), server("10.99.0-bp.17.5", &[])] {
                assert_eq!(goes(&ty, msg.clone(), &able).await, (Ok(()), 1), "{ty} {msg}");
            }
        }
    }

    #[tokio::test]
    async fn what_is_saved_whole_goes_on() {
        let old = server(OURS, &[]);
        for (ty, msg) in [
            ("kiapi.backplane.ImportLibraryItems", json!({"type": "LT_FOOTPRINT"})),
            ("kiapi.backplane.ImportLibraryItems", json!({"type": "LT_FOOTPRINT", "overwrite": false})),
            ("kiapi.backplane.ImportLibraryItems", json!({"type": "LT_FOOTPRINT", "overwrite": true, "dry_run": true})),
            ("kiapi.backplane.ImportLibraryItems", json!({"type": "LT_SYMBOL", "dry_run": true})),
            ("kiapi.common.commands.GetItems", json!({})),
        ] {
            assert_eq!(goes(ty, msg, &old).await, (Ok(()), 0), "{ty}");
        }
    }

    /// A KiCad that does not answer is not sent the write, and its own words stay (the raw tool opens the document on some of them).
    #[tokio::test]
    async fn no_answer_is_the_answer() {
        let r = refused(|_, _| async { Err("no handler available for request".to_string()) }, "kiapi.backplane.SaveLibraryItems", &json!({})).await;
        assert_eq!(r, Err("no handler available for request".to_string()));
    }

    /// A server that saves footprints whole and whose library L has `names`.
    fn holds(names: &[&str]) -> Value {
        let mut s = server(OURS, &[FOOTPRINT]);
        s["list"] = names.iter().map(|n| json!({"library_nickname": "L", "entry_name": n})).collect();
        s
    }
    async fn delete(names: &[&str], s: &Value) -> Result<(), String> {
        goes("kiapi.backplane.DeleteLibraryItems", json!({"type": "LT_FOOTPRINT", "library": "L", "names": names}), s).await.0
    }
    async fn save(name: &str, overwrite: bool, s: &Value) -> Result<(), String> {
        goes("kiapi.backplane.SaveFootprintToLibrary", json!({"library": "L", "name": name, "overwrite": overwrite}), s).await.0
    }

    #[tokio::test]
    async fn a_footprint_is_deleted_or_replaced_only_under_its_exact_name() {
        let s = holds(&["R", "K", "Caf\u{e9}", "a_b", "x:y"]);
        for ok in ["R", "K", "Caf\u{e9}", "a_b"] {
            assert_eq!(delete(&[ok], &s).await, Ok(()), "{ok}");
            assert_eq!(save(ok, true, &s).await, Ok(()), "{ok}");
        }
        // (the last is listed, but KiCad would take the file x_y)
        for (bad, near) in [("r", "'R'"), ("CAF\u{c9}", "'Caf\u{e9}'"), ("Cafe\u{301}", "'Caf\u{e9}'"), ("a:b", "'a_b'"), ("absent", "no footprint 'absent'"), ("x:y", "no footprint 'x:y'")] {
            for why in [delete(&[bad], &s).await.unwrap_err(), save(bad, true, &s).await.unwrap_err()] {
                assert!(why.starts_with("Nothing was ") && why.contains(near), "{why}");
            }
            assert_eq!(save(bad, false, &s).await, Ok(()), "{bad}");
        }
        // one wrong name stops the whole request, and every wrong one is named
        let why = delete(&["R", "k", "absent"], &s).await.unwrap_err();
        assert!(why.contains("'k'") && why.contains("'absent'") && !why.contains("'R'"), "{why}");
        assert!(save("", true, &s).await.is_err());
    }

    #[tokio::test]
    async fn without_a_whole_list_nothing_is_deleted_or_replaced() {
        let mut fails = holds(&[]); fails["list"] = json!("busy");
        let mut cut = holds(&["R"]); cut["list"].as_array_mut().unwrap().push(json!({"library_nickname": "L"}));
        let mut other = holds(&["R"]); other["list"][0]["library_nickname"] = json!("M");
        for s in [holds(&[]), fails, cut, other] {
            assert!(delete(&["R"], &s).await.is_err() && save("R", true, &s).await.is_err(), "{s}");
            assert_eq!(save("R", false, &s).await, Ok(()));
        }
    }

    /// Symbols are found by name inside the library's file, and another KiCad is not asked for its list.
    #[tokio::test]
    async fn symbols_and_another_kicad_are_left_alone() {
        let ty = "kiapi.backplane.DeleteLibraryItems";
        for t in [json!("LT_SYMBOL"), json!(1)] {
            assert_eq!(goes(ty, json!({"type": t, "library": "L", "names": ["r"]}), &holds(&["R"])).await, (Ok(()), 0));
        }
        assert_eq!(goes(ty, json!({"type": 2, "library": "L", "names": ["r"]}), &server("10.99.0-bp.17.5", &[])).await, (Ok(()), 1));
        assert!(goes(ty, json!({"type": 2, "library": "L", "names": "R"}), &holds(&["R"])).await.0.is_err());
    }
}
