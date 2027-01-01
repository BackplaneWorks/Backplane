//! What Backplane-eCAD would save broken into a library is refused before it is sent. Up to 10.99.0-bp.18.6 it answers that it saved, but a
//! definition becomes an empty part, a renamed or derived symbol makes a library KiCad cannot open, and a board footprint keeps its turn
//! and side, and its zones their place on the board. A footprint copied with `overwrite` can also take the file of another one whose name
//! differs only in case, where the disk takes both names for one (Mac, Windows). Backplane-eCAD lists a capability for each of these once
//! it writes the whole part.
//!
//! It also deletes or replaces a footprint by asking the disk for the name, and a Mac or Windows disk answers for any name it takes for the
//! same one: deleting `r` removes `R`, and so does an accent written the other way. So a footprint is deleted or replaced only under a name
//! the library lists exactly. (Between the list and the write another program can still change the folder.)
//!
//! 10.99.0-bp.18.7 saves a board footprint, but leaves its dimensions, barcodes and images where they are on the board: in the library they
//! are far from the part. A footprint that has one is refused, and so is one that cannot be read, until the server lists that it moves them.
//!
//! The other way, UpdateFootprintsFromLibrary puts a footprint on the back of the board onto its front, or writes a board KiCad cannot open
//! when the library is in the newest format, and answers that it went well. It is refused until the server lists that it does this right.
use serde_json::{json, Value};
use std::future::Future;
use unicode_normalization::UnicodeNormalization;

const DEFINITION: &str = "library-save-definition";
const SYMBOLS: &str = "library-copy-symbols";
const FOOTPRINT: &str = "library-save-board-footprint";
const DRAWINGS: &str = "library-save-board-drawings";
const UPDATE: &str = "footprint-update-from-library";

const PLACE: &str = "footprint-place-from-library";

/// Why a command that puts library footprints on a board is not sent to a Backplane-eCAD (`ours`) with `caps`; None when it can be. Up to
/// 10.99.0-bp.18.7 it writes a part's place after its pads, and KiCad then turns the pads once more when it reads the board. At 0 degrees
/// nothing shows, but the order stays in the file: the part's pads are wrong as soon as it is turned, also after a save. Barcodes,
/// dimensions and images of new parts are put in the wrong place too. Its own exports look right. Asked where every command is sent
/// (ipc.rs, embed.rs), so another KiCad is asked nothing more.
pub fn place_refused(ours: bool, caps: &[String], ty: &str, msg: &Value) -> Option<String> {
    if !ours || caps.iter().any(|c| c == PLACE) { return None }
    // (only about the command itself: what an edit did before it may be saved)
    let (dry, not) = match ty.rsplit('.').next().unwrap_or(ty) {
        "PlaceFootprintFromLibrary" => (false, "The part was not placed."),
        "ImportNetlist" => (msg["dry_run"] == true, "The netlist was not imported."),
        "UpdateBoardFromSchematic" => (msg["settings"]["dry_run"] == true, "The board was not updated from the schematic."),
        _ => return None,
    };
    (!dry).then(|| format!("This version of Backplane-eCAD cannot put footprints from a library on a board safely: once such a part is turned, its pads are turned wrong when KiCad opens the board. {not} Use regular KiCad to place parts or to update the board from the schematic; parts already on the board can be edited here."))
}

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
    // (anything else that is not empty, also "false", would be sent as a yes)
    if matches!(short, "SaveFootprintToLibrary" | "ImportLibraryItems") && !msg["overwrite"].is_null() && !msg["overwrite"].is_boolean() {
        return Err("Nothing was written to the library. overwrite is true or false.".into());
    }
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
        "UpdateFootprintsFromLibrary" if msg["dry_run"] != true => (UPDATE, "", ""),
        _ => return Ok(()),
    };
    let r = ask("kiapi.backplane.GetCapabilities", json!({})).await?;
    let ours = r["fork_version"].as_str().is_some_and(|v| v.ends_with("+blood"));
    let can = |cap: &str| r["capabilities"].as_array().is_some_and(|a| a.iter().any(|x| x == cap));
    if !ours {
        return Ok(());
    }
    if delete {
        let names: Option<Vec<&str>> = msg["names"].as_array().and_then(|a| a.iter().map(Value::as_str).collect());
        let Some(names) = names else { return Err("Nothing was deleted. names is a list of footprint names.".into()) };
        return listed(&ask, msg["library"].as_str().unwrap_or(""), &names).await.map_err(|why| format!("Nothing was deleted. {why}"));
    }
    if can(cap) {
        if short != "SaveFootprintToLibrary" {
            return Ok(());
        }
        // (KiCad trims both, and takes the name from the board when none is given)
        if msg["overwrite"] == true {
            let why = match msg["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) {
                // (KiCad takes one written like a path for that folder, whatever library the table has under the same name)
                Some(_) if foldery(msg["library"].as_str().unwrap_or("")) => Err("A library named by its folder cannot be looked through first. Name it as the project's table does (lib_table lists them), without a path or .pretty.".into()),
                Some(name) => match same_folder(&ask).await {
                    Ok(()) => listed(&ask, msg["library"].as_str().unwrap_or("").trim(), &[name]).await,
                    no => no,
                },
                None => Err("Give the name of the footprint to replace.".into()),
            };
            why.map_err(|why| format!("Nothing was written to the library. {why} To save a new footprint, leave overwrite off."))?;
        }
        if !can(DRAWINGS) {
            no_drawings(&ask, msg).await.map_err(|why| format!("Nothing was written to the library. {why} {instead}"))?;
        }
        return Ok(());
    }
    if cap == UPDATE {
        return Err("This Backplane-eCAD can damage a board when it updates its footprints from a library: parts on the back come out on the front, or KiCad cannot open the board any more. No footprint was updated. Use regular KiCad's Update Footprints from Library.".into());
    }
    Err(format!("This Backplane-eCAD does not save {what} yet. Nothing was written to the library. {instead}"))
}

/// Whether SaveFootprintToLibrary takes `library` for a folder and not for a name in the table.
fn foldery(library: &str) -> bool {
    let l = library.trim().to_lowercase();
    l.ends_with(".pretty") || l.contains(['/', '\\', '$', '%'])
}

/// Err(why) unless KiCad looks for libraries in the board's folder. It lists those of the project the first open document is part of, and
/// replaces in the board's: with another board open, or a sheet of a project further up, the same library name can be two libraries. The path
/// of the project's library table says where it looks.
async fn same_folder<F, R>(ask: &F) -> Result<(), String>
where
    F: Fn(&'static str, Value) -> R,
    R: Future<Output = Result<Value, String>>,
{
    let unread = |why: &str| format!("Which project the library belongs to could not be read: {why}.");
    let plain = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_string();
    let r = ask("kiapi.common.commands.GetOpenDocuments", json!({"type": "DOCTYPE_PCB"})).await.map_err(|why| unread(&why))?;
    let boards = r["documents"].as_array().map(Vec::as_slice).unwrap_or_default();
    let folders: Option<Vec<String>> = boards.iter().map(|d| d["project"]["path"].as_str().map(plain).filter(|p| !p.is_empty())).collect();
    let Some(folders) = folders.filter(|f| !f.is_empty()) else { return Err(unread("KiCad names no folder for an open board")) };
    let r = ask("kiapi.common.commands.GetLibraryTable", json!({"type": "LT_FOOTPRINT", "scope": "LTS_PROJECT"})).await.map_err(|why| unread(&why))?;
    let table = r["table"]["path"].as_str().map(plain).unwrap_or_default();
    let Some((at, _)) = table.rsplit_once('/') else { return Err(unread("KiCad names no library table of the project")) };
    if folders.iter().all(|f| f == at) {
        return Ok(());
    }
    Err("Documents of another project are open in KiCad too, so the library could be another one of the same name. Close them first.".into())
}

/// Err(why) when the board's footprint has a dimension, barcode or image, or does not say what it has. Only this footprint is read: another
/// one on the board does not matter. (18.7 gives a dimension as an item, and answers with an error for a barcode or an image.)
async fn no_drawings<F, R>(ask: &F, msg: &Value) -> Result<(), String>
where
    F: Fn(&'static str, Value) -> R,
    R: Future<Output = Result<Value, String>>,
{
    const WHY: &str = "This Backplane-eCAD puts a footprint's dimensions, barcodes and images in the wrong place when it saves it from the board";
    let r = ask("kiapi.common.commands.GetItemsById", json!({"header": {"document": msg["board"]}, "items": [msg["footprint_id"]]})).await
        .map_err(|why| match [("(barcode ", "a barcode"), ("(image ", "an image")].iter().find(|w| why.contains(w.0)) {
            Some((_, word)) => format!("{WHY}, and this one has {word}."),
            None => format!("{WHY}, and whether this one has any could not be read: {why}."),
        })?;
    let [it] = r["items"].as_array().map(Vec::as_slice).unwrap_or_default() else { return Err("The footprint was not found on the board.".into()) };
    let def = &it["definition"];
    let kind = |x: &Value| x["@type"].as_str().and_then(|t| t.rsplit(['.', '/']).next()).map(String::from);
    // (an empty list may be left out)
    let kinds: Option<Vec<String>> = match &def["items"] { Value::Null => Some(vec![]), v => v.as_array().and_then(|a| a.iter().map(kind).collect()) };
    let (Some(kinds), true, true) = (kinds, def.is_object(), kind(it).as_deref() == Some("FootprintInstance")) else {
        return Err(format!("{WHY}, and whether this one has any could not be read."));
    };
    for (k, word) in [("Dimension", "a dimension"), ("Barcode", "a barcode"), ("ReferenceImage", "an image")] {
        if kinds.iter().any(|x| x == k) {
            return Err(format!("{WHY}, and this one has {word}."));
        }
    }
    Ok(())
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
                if ty == "kiapi.common.commands.GetOpenDocuments" {
                    assert_eq!(q["type"], "DOCTYPE_PCB");
                    return match &caps["open"] { Value::String(why) => Err(why.clone()), docs => Ok(json!({"documents": docs})) };
                }
                if ty == "kiapi.common.commands.GetLibraryTable" {
                    assert_eq!(q, json!({"type": "LT_FOOTPRINT", "scope": "LTS_PROJECT"}));
                    return match &caps["table"] { Value::Bool(_) => Err("busy".into()), path => Ok(json!({"table": {"path": path}})) };
                }
                if ty == "kiapi.common.commands.GetItemsById" {
                    assert_eq!(q, json!({"header": {"document": {"board_filename": "t.kicad_pcb"}}, "items": [{"value": "u1"}]}));
                    return match &caps["found"] { Value::String(why) => Err(why.clone()), items => Ok(json!({"items": items})) };
                }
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
            for able in [server(OURS, &[cap, DRAWINGS]), server("10.99.0-bp.17.5", &[])] {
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

    fn at(folders: &[&str]) -> Value { folders.iter().map(|f| json!({"project": {"name": "t", "path": f}})).collect() }
    /// A server that saves footprints whole and whose library L has `names`.
    fn holds(names: &[&str]) -> Value {
        let mut s = server(OURS, &[FOOTPRINT, DRAWINGS]);
        s["list"] = names.iter().map(|n| json!({"library_nickname": "L", "entry_name": n})).collect();
        s["open"] = at(&["/p"]);
        s["table"] = json!("/p/fp-lib-table");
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

    /// 1, "false" and the like would be sent as true.
    #[tokio::test]
    async fn an_overwrite_that_is_no_yes_or_no_is_refused() {
        for s in [holds(&["R"]), server(OURS, &[]), server(OURS, &[FOOTPRINT, SYMBOLS])] {
            for odd in [json!(1), json!(0), json!("false"), json!("true"), json!(""), json!([]), json!({})] {
                for (ty, name) in [("SaveFootprintToLibrary", "name"), ("ImportLibraryItems", "names")] {
                    let (r, asked) = goes(&format!("kiapi.backplane.{ty}"), json!({"type": "LT_FOOTPRINT", "library": "L", name: "r", "overwrite": odd}), &s).await;
                    assert!(r.unwrap_err().contains("true or false") && asked == 0, "{ty} {odd}");
                }
            }
            assert_eq!(goes("kiapi.backplane.ImportLibraryItems", json!({"type": "LT_FOOTPRINT", "overwrite": null}), &s).await.0, Ok(()));
        }
    }

    /// The list is that of the first open document's project, the write goes to the board's.
    #[tokio::test]
    async fn nothing_is_replaced_when_the_list_is_of_another_folder() {
        for (boards, table, ok) in [
            (at(&["/p"]), json!("/p/fp-lib-table"), true), (at(&["/p", "/p/"]), json!("/p/fp-lib-table"), true), (at(&[r"C:\p"]), json!("C:/p/fp-lib-table"), true),
            // (two boards; a sheet of the project in the folder above)
            (at(&["/p", "/p/sub"]), json!("/p/fp-lib-table"), false), (at(&["/p/sub"]), json!("/p/fp-lib-table"), false), (at(&["/p"]), json!("/p/sub/fp-lib-table"), false),
            (at(&[]), json!("/p/fp-lib-table"), false), (at(&["", "/p"]), json!("/p/fp-lib-table"), false), (json!([{}]), json!("/p/fp-lib-table"), false), (json!("no handler available"), json!("/p/fp-lib-table"), false),
            (at(&["/p"]), json!(""), false), (at(&["/p"]), json!(null), false), (at(&["/p"]), json!(false), false),
        ] {
            let mut s = holds(&["R"]);
            s["open"] = boards; s["table"] = table;
            assert_eq!(save("R", true, &s).await.is_ok(), ok, "{} {}", s["open"], s["table"]);
            assert_eq!(save("R", false, &s).await, Ok(()));
        }
    }

    /// The folder Local.pretty may not be what the table calls Local.pretty.
    #[tokio::test]
    async fn a_library_named_by_its_folder_is_not_replaced_in() {
        for l in ["Local.pretty", " Local.PRETTY ", "/p/L.pretty", "sub/L", r"C:\L", "${KIPRJMOD}/L", "$(X)"] {
            let mut s = holds(&["R"]);
            s["list"][0]["library_nickname"] = json!(l.trim());
            let ask = |overwrite: bool| json!({"library": l, "name": "R", "overwrite": overwrite});
            let (r, asked) = goes("kiapi.backplane.SaveFootprintToLibrary", ask(true), &s).await;
            assert!(r.unwrap_err().contains("as the project's table does") && asked == 1, "{l}");
            assert_eq!(goes("kiapi.backplane.SaveFootprintToLibrary", ask(false), &s).await.0, Ok(()), "{l}");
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

    #[tokio::test]
    async fn footprints_are_not_updated_from_a_library_until_the_server_does_it_right() {
        let ty = "kiapi.backplane.UpdateFootprintsFromLibrary";
        for msg in [json!({}), json!({"dry_run": false}), json!({"dry_run": null})] {
            let why = goes(ty, msg.clone(), &server(OURS, &[DEFINITION, SYMBOLS, FOOTPRINT, DRAWINGS])).await.0.unwrap_err();
            assert!(why.contains("No footprint was updated.") && !why.contains("Nothing was"), "{why}");
            for able in [server(OURS, &[UPDATE]), server("10.99.0-bp.17.5", &[])] { assert_eq!(goes(ty, msg.clone(), &able).await, (Ok(()), 1)); }
        }
        assert_eq!(goes(ty, json!({"dry_run": true}), &server(OURS, &[])).await, (Ok(()), 0));
    }

    #[test]
    fn parts_are_not_put_on_a_board_until_the_server_does_it_right() {
        let (place, import, update) = ("kiapi.board.commands.PlaceFootprintFromLibrary", "kiapi.board.commands.ImportNetlist", "kiapi.common.commands.UpdateBoardFromSchematic");
        let old = [String::from("library-authoring")];
        // (at 0 degrees too, and without update_footprints; only a true dry run goes on)
        for (ty, msg) in [(place, json!({})), (place, json!({"orientation": {"value_degrees": 0.0}, "dry_run": true})), ("PlaceFootprintFromLibrary", json!({"orientation": {"value_degrees": 90.0}})),
            (import, json!({"netlist_path": "/p/n.net"})), (import, json!({"update_footprints": true, "dry_run": false})), (import, json!({"dry_run": 1})), (import, json!({"settings": {"dry_run": true}})),
            (update, json!({})), (update, json!({"dry_run": true})), (update, json!({"settings": {"update_footprints": false}}))] {
            let why = place_refused(true, &old, ty, &msg).unwrap();
            // (kicad_edit takes "not found" for a library that is still loading, and asks again)
            let not = if ty == import { "The netlist was not imported." } else if ty == update { "The board was not updated from the schematic." } else { "The part was not placed." };
            assert!(why.contains(not) && !why.contains("Nothing was") && !why.contains("not found"), "{why}");
            assert_eq!(place_refused(true, &[PLACE.into()], ty, &msg), None, "{ty}");
            assert_eq!(place_refused(false, &old, ty, &msg), None, "{ty}");
        }
        for (ty, msg) in [(import, json!({"dry_run": true})), (update, json!({"settings": {"dry_run": true}})), ("kiapi.schematic.commands.PlaceSymbolFromLibrary", json!({})), ("kiapi.common.commands.UpdateItems", json!({}))] {
            assert_eq!(place_refused(true, &old, ty, &msg), None, "{ty}");
        }
    }

    /// A server as 18.7, that finds `items` for the footprint.
    fn finds(items: Value) -> Value {
        let mut s = server(OURS, &[FOOTPRINT]);
        s["found"] = items;
        s
    }
    fn footprint(kinds: &[&str]) -> Value {
        let items: Vec<Value> = kinds.iter().map(|k| json!({"@type": format!("type.googleapis.com/kiapi.board.types.{k}")})).collect();
        json!([{"@type": "type.googleapis.com/kiapi.board.types.FootprintInstance", "definition": {"items": items}}])
    }
    async fn from_board(s: &Value) -> (Result<(), String>, usize) {
        goes("kiapi.backplane.SaveFootprintToLibrary", json!({"board": {"board_filename": "t.kicad_pcb"}, "footprint_id": {"value": "u1"}, "library": "L", "name": "N"}), s).await
    }

    #[tokio::test]
    async fn a_board_footprint_with_misplaced_drawings_is_refused_until_the_server_moves_them() {
        for (kind, word) in [("Dimension", "a dimension"), ("Barcode", "a barcode"), ("ReferenceImage", "an image")] {
            let mut s = finds(footprint(&["Pad", kind, "BoardText"]));
            let why = from_board(&s).await.0.unwrap_err();
            assert!(why.starts_with("Nothing was written") && why.contains("wrong place") && why.contains(word), "{why}");
            s["capabilities"].as_array_mut().unwrap().push(json!(DRAWINGS));
            assert_eq!(from_board(&s).await, (Ok(()), 1), "{kind}");
        }
        for kinds in [&["Pad", "BoardGraphicShape", "BoardText", "BoardTextBox", "Table", "Zone", "Field", "ReferencePoint", "Footprint3DModel"][..], &[]] {
            assert_eq!(from_board(&finds(footprint(kinds))).await, (Ok(()), 2));
        }
        assert_eq!(from_board(&finds(json!([{"@type": "x/kiapi.board.types.FootprintInstance", "definition": {}}]))).await.0, Ok(()));
    }

    #[tokio::test]
    async fn a_board_footprint_that_cannot_be_read_is_refused() {
        let why = from_board(&finds(json!("footprint u1 has (image ...), which this server cannot represent yet"))).await.0.unwrap_err();
        assert!(why.contains("this one has an image") && why.contains("wrong place"), "{why}");
        let why = from_board(&finds(json!("none of the requested IDs were found"))).await.0.unwrap_err();
        assert!(why.contains("none of the requested IDs"), "{why}");
        for odd in [json!([]), json!(null), json!([{}]), json!([{"@type": "x/kiapi.board.types.Track", "definition": {}}]), json!([{"@type": "x/kiapi.board.types.FootprintInstance"}]),
            json!([{"@type": "x/kiapi.board.types.FootprintInstance", "definition": {"items": [{}]}}]), json!([{"@type": "x/kiapi.board.types.FootprintInstance", "definition": {"items": "?"}}])] {
            assert!(from_board(&finds(odd.clone())).await.0.is_err(), "{odd}");
        }
    }
}
