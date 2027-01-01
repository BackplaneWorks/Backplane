//! What Backplane-eCAD would save broken into a library is refused before it is sent. Up to 10.99.0-bp.18.6 it answers that it saved, but a
//! definition becomes an empty part, a renamed or derived symbol makes a library KiCad cannot open, and a board footprint keeps its turn
//! and side, and its zones their place on the board. A footprint copied with `overwrite` can also take the file of another one whose name
//! differs only in case, where the disk takes both names for one (Mac, Windows). Backplane-eCAD lists a capability for each of these once
//! it writes the whole part.
use serde_json::{json, Value};
use std::future::Future;

const DEFINITION: &str = "library-save-definition";
const SYMBOLS: &str = "library-copy-symbols";
const FOOTPRINT: &str = "library-save-board-footprint";

/// Err(why) for a command that is not to be sent. `ask` sends a command to the KiCad this one would go to and gives its message. Only the
/// three library writes ask anything. Backplane-eCAD gives the version of the KiCad it follows, not its own, so it is asked what it can
/// do. Any other KiCad goes on.
pub async fn refused<F, R>(ask: F, ty: &str, msg: &Value) -> Result<(), String>
where
    F: Fn(&'static str, Value) -> R,
    R: Future<Output = Result<Value, String>>,
{
    let (cap, what, instead) = match ty.rsplit('.').next().unwrap_or(ty) {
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
    if !ours || able {
        return Ok(());
    }
    Err(format!("This Backplane-eCAD does not save {what} yet. Nothing was written to the library. {instead}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Whether the command goes on, and how often the server was asked.
    async fn goes(ty: &str, msg: Value, caps: &Value) -> (Result<(), String>, usize) {
        let asked = Mutex::new(0);
        let r = refused(|ty, _| {
            assert_eq!(ty, "kiapi.backplane.GetCapabilities");
            *asked.lock().unwrap() += 1;
            async move { Ok(caps.clone()) }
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
}
