//! The session against a stand-in MCP server (a shell script that answers by tool name and keeps its "design" in a folder), so the
//! harness's paths are exercised without SolidCraft: checkpoint and save around an edit, a stalled call, a server that dies, an
//! interrupted caller, the same failure repeated, the pane opening mid-session.
#![cfg(unix)]
use super::{session::{Seam, Session}, *};
use std::sync::atomic::{AtomicBool, Ordering};

/// The stand-in: one JSON line in, one out. State in `$S`: `path` (the design's file), `dirty`, `log` (one line per start and call).
const SERVER: &str = r#"#!/bin/sh
S="__STATE__"
echo "start $*" >> "$S/log"
ok() { printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s"}]}}\n' "$1" "$2"; }
bad() { printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s"}],"isError":true}}\n' "$1" "$2"; }
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  [ -z "$id" ] && continue
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"instructions":"stand-in","capabilities":{"tools":{}}}}\n' "$id"; continue;;
    *'"method":"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"measure","description":"Measure","inputSchema":{"type":"object"}},{"name":"quit_app","description":"Quit","inputSchema":{"type":"object"}}]}}\n' "$id"; continue;;
  esac
  name=$(printf '%s' "$line" | sed -n 's/.*"name":"\([a-z_]*\)".*/\1/p')
  path=$(printf '%s' "$line" | sed -n 's/.*"path":"\([^"]*\)".*/\1/p')
  cmd=$(printf '%s' "$line" | sed -n 's/.*"command":"\([^"]*\)".*/\1/p')
  echo "call $name $cmd $path" >> "$S/log"
  case "$name" in
    inspect_design)
      if [ -f "$S/inspect_fail" ]; then bad "$id" "editor busy"; continue; fi
      if [ -f "$S/inspect_no_dirty" ]; then ok "$id" "{\\\"path\\\":null,\\\"timeline\\\":[]}"; continue; fi
      if [ -f "$S/untouched_import" ]; then
        ok "$id" "{\\\"path\\\":null,\\\"dirty\\\":true,\\\"undo\\\":0,\\\"redo\\\":0,\\\"marker\\\":1,\\\"active_sketch\\\":null,\\\"params\\\":[],\\\"sketches\\\":[],\\\"revision\\\":3,\\\"timeline\\\":[{\\\"id\\\":1,\\\"name\\\":\\\"part\\\",\\\"type\\\":\\\"BaseFeature\\\"}]}"
        continue
      fi
      if [ -f "$S/edited_import" ]; then
        ok "$id" "{\\\"path\\\":null,\\\"dirty\\\":true,\\\"undo\\\":1,\\\"redo\\\":0,\\\"marker\\\":2,\\\"active_sketch\\\":null,\\\"params\\\":[],\\\"sketches\\\":[],\\\"revision\\\":4,\\\"timeline\\\":[{\\\"id\\\":1,\\\"name\\\":\\\"part\\\",\\\"type\\\":\\\"BaseFeature\\\"}]}"
        continue
      fi
      p=null; [ -s "$S/path" ] && p="\\\"$(cat "$S/path")\\\""
      d=false; [ -f "$S/dirty" ] && d=true
      u=0; [ -f "$S/undo" ] && u=2
      ok "$id" "{\\\"undo\\\":$u,\\\"path\\\":$p,\\\"dirty\\\":$d,\\\"timeline\\\":[{\\\"id\\\":1,\\\"name\\\":\\\"Base\\\"}],\\\"params\\\":[]}";;
    measure) if [ -f "$S/die_once" ]; then rm "$S/die_once"; echo "kernel panic" >&2; exit 3; fi
      ok "$id" "{\\\"bodies\\\":[{\\\"name\\\":\\\"Body1\\\",\\\"closed\\\":true,\\\"bbox\\\":{\\\"min\\\":[0,0,0],\\\"max\\\":[4,2,1]},\\\"volume_mm3\\\":8}],\\\"body_count\\\":1,\\\"total\\\":{\\\"volume_mm3\\\":8}}";;
    open) printf '%s' "$path" > "$S/path"; case "$path" in *.step) : > "$S/path";; esac; rm -f "$S/dirty" "$S/untouched_import" "$S/edited_import"; ok "$id" "{}";;
    save) [ -n "$path" ] && printf '%s' "$path" > "$S/path"; rm -f "$S/dirty" "$S/untouched_import" "$S/edited_import"; n=$(grep -c "call save" "$S/log"); printf 'saved %s' "$n" > "$(cat "$S/path")"; ok "$id" "{}";;
    export) [ -n "$path" ] && printf 'exported-%s' "$(grep -c "call export" "$S/log")" > "$path"; ok "$id" "{}";;
    run_script) case "$line" in *'"dry_run":true'*) ;; *) : > "$S/dirty";; esac; ok "$id" "{}";;
    execute) case "$cmd" in
        hang) exec sleep 600;;
        slow) sleep 1; : > "$S/dirty"; ok "$id" "{}";;
        bad) bad "$id" "no such edge";;
        *) : > "$S/dirty"; ok "$id" "{}";; esac;;
    screenshot) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"image","data":"AAAA","mimeType":"image/png"},{"type":"text","text":"{}"}]}}\n' "$id";;
    cancel) ok "$id" "cancelled";;
    running) if [ -f "$S/works" ]; then ok "$id" "{\\\"running\\\":[{\\\"id\\\":1}]}"; else ok "$id" "{\\\"running\\\":[]}"; fi;;
    undo) bad "$id" "nothing to undo";;
    *) printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32602,"message":"unknown tool"}}\n' "$id";;
  esac
done
echo ended >> "$S/log"
[ -f "$S/stay" ] && exec sleep 600
"#;

struct Rig { _tmp: crate::plat::tmp::TempDir, root: PathBuf, state: PathBuf, seam: Seam, pane: Arc<AtomicBool>, s: Session }
fn rig() -> Rig {
    let tmp = crate::plat::tmp::dir("solidcad");
    let (root, state, dir) = (tmp.path().join("proj"), tmp.path().join("state"), tmp.path().join("home"));
    for d in [&root, &state] { std::fs::create_dir_all(d).unwrap() }
    let prog = tmp.path().join("solidcraft-cli");
    crate::plat::tmp::exe(&prog, SERVER.replace("__STATE__", &state.to_string_lossy()));
    let pane = Arc::new(AtomicBool::new(false)); let p2 = pane.clone();
    let seam = Seam { cli: Box::new(move || Some(prog.clone())), control: Box::new(move |_| p2.load(Ordering::SeqCst).then(|| (27878, "tok".to_string()))) };
    let s = Session::new(root.clone(), dir);
    Rig { _tmp: tmp, root, state, seam, pane, s }
}
impl Rig {
    fn log(&self) -> String { std::fs::read_to_string(self.state.join("log")).unwrap_or_default() }
    async fn call(&self, tool: &str, a: Value) -> (bool, Value) { self.s.call(&self.seam, tool, &a, &|_| Box::pin(async { Ok(()) })).await }
    /// A design saved in the project and open in the session.
    async fn opened(&self) -> String {
        let f = self.root.join("a.sc").to_string_lossy().into_owned(); std::fs::write(&f, "v0").unwrap();
        let (ok, _) = self.call("open", json!({"path":"a.sc"})).await; assert!(ok); f
    }
}
/// The harness's own block of an answer.
fn bp(v: &Value) -> Value { v["$content"].as_array().unwrap().iter().rev().find_map(|b| b["text"].as_str().and_then(|t| serde_json::from_str::<Value>(t).ok()).and_then(|j| j.get("backplane").cloned())).unwrap_or(Value::Null) }

#[tokio::test]
async fn an_edit_is_checkpointed_saved_and_digested() {
    let r = rig(); let f = r.opened().await;
    let (ok, v) = r.call("execute", json!({"command":"solid.box","params":{"length":4}})).await;
    assert!(ok, "{v}"); let b = bp(&v);
    assert_eq!(b["saved"], f, "{b}"); assert_eq!(b["design"]["bodies"], 1); assert_eq!(b["design"]["unsaved"], false); assert_eq!(b["design"]["volume_mm3"], 8.0);
    assert_eq!(b["checkpoint"]["of"], f); assert!(b["next"].as_str().unwrap().contains("solidcraft_look"), "{b}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "saved 1", "the edit was kept in the design's file");
    let cks = r.s.checkpoints(); assert_eq!(cks.len(), 1); assert_eq!(cks[0].note, "before execute");
    // looking at it settles the reminder
    let (ok, v) = r.s.look(&r.seam, &json!({"views":["iso","top"]})).await; assert!(ok);
    assert_eq!(v["$content"].as_array().unwrap().iter().filter(|b| b["type"] == "image").count(), 2);
    let (_, v) = r.call("execute", json!({"command":"view.fit"})).await; assert!(bp(&v).get("next").is_none(), "a read is no edit: {v}");
    // the restore puts the file back and reopens it, keeping what was there
    let (ok, v) = r.s.checkpoint(&r.seam, &json!({"action":"restore"}), &|_| Box::pin(async { Ok(()) })).await; assert!(ok, "{v}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "v0"); assert_eq!(v["kept"]["note"], "before restoring checkpoint 1");
    assert!(r.log().lines().last().unwrap().starts_with("call measure") && r.log().matches(&format!("call open  {f}")).count() == 2, "{}", r.log());
}

#[tokio::test]
async fn a_refused_snapshot_refuses_the_write() {
    let r = rig(); let f = r.opened().await; r.call("execute", json!({"command":"solid.box"})).await;
    let no: &session::Guard = &|p| Box::pin(async move { Err(format!("in review: {}", p.join(","))) });
    let (ok, v) = r.s.call(&r.seam, "batch", &json!({"commands":[{"command":"file.save_as","params":{"path":"b.sc"}}]}), no).await;
    assert!(!ok && v["error"].as_str().unwrap().contains("b.sc"), "{v}"); assert!(!r.log().contains("call batch"), "nothing was sent");
    let (ok, v) = r.s.checkpoint(&r.seam, &json!({"action":"restore"}), no).await;
    assert!(!ok && v["error"].as_str().unwrap().contains(&f), "{v}"); assert_eq!(std::fs::read_to_string(&f).unwrap(), "saved 1", "the file was not put back");
}

#[tokio::test]
async fn a_stalled_call_is_answered_and_the_design_comes_back() {
    let mut r = rig(); let f = r.opened().await;
    r.s.fixed_budget = Some(Duration::from_millis(400));
    let t0 = Instant::now();
    let (ok, v) = r.call("execute", json!({"command":"hang"})).await;
    assert!(!ok && t0.elapsed() < Duration::from_secs(20), "the call is answered, never left hanging");
    assert!(v["error"].as_str().unwrap().contains("stalled"), "{v}"); assert_eq!(v["recovery"]["session"], "restarted");
    assert!(v["recovery"]["design"].as_str().unwrap().contains(&f) && v["next"].as_str().unwrap().contains("solidcraft_summary"), "{v}");
    assert_eq!(r.log().matches("start mcp --headless").count(), 2, "a new server: {}", r.log());
    assert!(r.log().trim_end().ends_with(&format!("call open  {f}")), "reopened from the last save: {}", r.log());
    let (ok, _) = r.call("measure", json!({})).await; assert!(ok, "the session works again");
    assert_eq!(r.s.status(&r.seam).await["restarts"], 1);
}

#[tokio::test]
async fn a_server_that_dies_is_replaced_and_a_read_is_asked_again() {
    let r = rig(); r.opened().await;
    std::fs::write(r.state.join("die_once"), "").unwrap();
    let (ok, v) = r.call("measure", json!({})).await;
    assert!(ok, "{v}"); assert!(bp(&v)["notes"][0].as_str().unwrap().contains("restarted"), "{v}");
    // a change is never sent twice on its own
    std::fs::write(r.state.join("die_once"), "").unwrap();
    let (ok, v) = r.s.summary(&r.seam).await; assert!(!ok && v["error"].as_str().unwrap().contains("ended"), "{v}");
}

#[tokio::test]
async fn unsaved_agent_edit_blocks_external_write_and_preserves_session_for_save() {
    let r = rig();
    let f = r.opened().await;
    let fp = PathBuf::from(&f);

    // Clean session allows external write
    {
        let g = r.s.lock_external().await;
        assert_eq!(g.unsaved_for(&[fp.clone()]).await, None);
    }

    // Simulate an unsaved in-memory edit in the session (dirty without save)
    std::fs::write(r.state.join("dirty"), "").unwrap();
    {
        let g = r.s.lock_external().await;
        assert_eq!(g.unsaved_for(&[fp.clone()]).await, Some(session::ExternalBlock::Unsaved(f.clone())));
        assert_eq!(g.unsaved_for(&[r.root.join("other.sc")]).await, None);
        // reload_written never overwrites or kills a dirty session
        g.reload_written(&[fp.clone()]).await;
    }
    assert_eq!(r.log().matches(&format!("call open  {f}")).count(), 1, "dirty session not reopened");
    assert_eq!(r.s.status(&r.seam).await["running"], true, "dirty session kept alive");

    // Agent's subsequent save still lands cleanly on the preserved session
    let (ok, _) = r.call("save", json!({})).await;
    assert!(ok);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "saved 1");
}

#[tokio::test]
async fn lock_external_serializes_behind_in_flight_edit() {
    let r = Arc::new(rig());
    let f = r.opened().await;
    let r2 = r.clone();
    let edit_task = tokio::spawn(async move { r2.call("execute", json!({"command":"slow"})).await });
    tokio::time::sleep(Duration::from_millis(80)).await;
    let g = r.s.lock_external().await;
    // Once lock_external resolves, the in-flight slow edit+save has already finished.
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "saved 1");
    drop(g);
    let (ok, _) = edit_task.await.unwrap();
    assert!(ok);
}

#[tokio::test]
async fn bridged_dirty_buffer_blocks_agent_edits_and_fails_closed_on_probe_error() {
    let mut r = rig();
    r.pane.store(true, Ordering::SeqCst);
    r.s.interactive_gate = Some(false);
    let f = r.opened().await;
    // Clean bridged edit succeeds and auto-saves.
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await;
    assert!(ok, "{v}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "saved 1");

    // Simulate user making unsaved in-memory edits in SolidCraft.
    std::fs::write(r.state.join("dirty"), "1").unwrap();
    // 1. Agent edit is blocked (never clobbers or auto-saves user edits).
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await;
    assert!(!ok, "{v}");
    assert_eq!(v["coedit"]["blocked"], "unsaved_user_edits", "{v}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "saved 1", "file on disk untouched");
    // 2. Agent replace (`open`) is blocked.
    let (ok, v) = r.call("open", json!({"path":"a.sc"})).await;
    assert!(!ok && v["coedit"]["blocked"] == "unsaved_user_edits", "{v}");
    // 3. Agent `save` is blocked (does not silently bake user's unsaved work).
    let (ok, v) = r.call("save", json!({})).await;
    assert!(!ok && v["coedit"]["blocked"] == "unsaved_user_edits", "{v}");
    // 4. Checkpoint restore is blocked.
    let (ok, v) = r.s.checkpoint(&r.seam, &json!({"action":"restore"}), &|_| Box::pin(async { Ok(()) })).await;
    assert!(!ok && v["coedit"]["blocked"] == "unsaved_user_edits", "{v}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "saved 1");
    // 5. Read-only calls still work while user has unsaved edits!
    let (ok, v) = r.call("measure", json!({})).await;
    assert!(ok, "reads stay allowed while user edits: {v}");

    // 6. Fail-closed on inspect_design error or missing dirty boolean.
    std::fs::remove_file(r.state.join("dirty")).unwrap();
    std::fs::write(r.state.join("inspect_fail"), "1").unwrap();
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await;
    assert!(!ok && v["coedit"]["blocked"] == "busy", "must fail closed on inspect error: {v}");
    std::fs::remove_file(r.state.join("inspect_fail")).unwrap();
    std::fs::write(r.state.join("inspect_no_dirty"), "1").unwrap();
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await;
    assert!(!ok && v["coedit"]["blocked"] == "busy", "must fail closed when dirty flag omitted: {v}");
    std::fs::remove_file(r.state.join("inspect_no_dirty")).unwrap();
}

#[tokio::test]
async fn bridged_dirty_buffer_unblocks_on_save_and_refuses_on_keep() {
    let mut r = rig();
    r.pane.store(true, Ordering::SeqCst);
    r.s.interactive_gate = Some(true);
    let f = r.opened().await;
    std::fs::write(r.state.join("dirty"), "1").unwrap();

    // A slow bridge can take longer to probe the document than a fixed
    // delay. Only answer a prompt after the session has published it.
    use crate::solidcraft::embed::{coedit_gate, coedit_state_for_test, CoeditDecision};
    let base = crate::plat::tmp::short_dir("sc-choice");
    let home = base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    r.s.hub = Some(crate::hub::Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap());
    let root = r.root.to_string_lossy();
    let choose = async |decision: CoeditDecision| {
        tokio::time::timeout(Duration::from_secs(10), async {
            while coedit_state_for_test(&root)["state"] != "waiting_save" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("the dirty document should prompt for a decision");
        if matches!(decision, CoeditDecision::Save) {
            std::fs::remove_file(r.state.join("dirty")).unwrap();
        }
        coedit_gate(&root).resolve(decision);
    };

    let ((ok, v), ()) = tokio::join!(
        r.call("execute", json!({"command":"solid.box"})), choose(CoeditDecision::Keep)
    );
    assert!(!ok && v["coedit"]["blocked"] == "user_kept_edits", "{v}");
    assert!(coedit_state_for_test(&root).is_null(), "Keep must clear the prompt");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "v0");

    let ((ok, v), ()) = tokio::join!(
        r.call("execute", json!({"command":"solid.box"})), choose(CoeditDecision::Save)
    );
    assert!(ok, "edit should proceed after user Save & Continue: {v}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "saved 1");
}

#[tokio::test]
async fn inactive_dirty_tab_blocks_replace_save_and_checkpoint_restore() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let mut r = rig();
    r.pane.store(true, Ordering::SeqCst);
    r.s.interactive_gate = Some(false);
    let fa = r.opened().await;
    let fb = r.root.join("b.sc").to_string_lossy().into_owned();
    std::fs::write(&fb, "b-v0").unwrap();
    // Create a checkpoint of b.sc so we can test checkpoint restore targeting inactive dirty tab b.sc
    r.s.checkpoint_file(&fb, "initial b", true).unwrap();

    // Mock SolidCraft control server reporting A.sc active+clean and B.sc inactive+dirty!
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let (fa_c, fb_c) = (fa.clone(), fb.clone());
    let fail_list = Arc::new(AtomicBool::new(false));
    let fl_c = fail_list.clone();
    let srv = tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let (fa_c, fb_c, fl_c) = (fa_c.clone(), fb_c.clone(), fl_c.clone());
            tokio::spawn(async move {
                let mut rd = BufReader::new(&mut s);
                let mut line = String::new();
                if rd.read_line(&mut line).await.unwrap_or(0) == 0 { return }
                let v: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                let res = if fl_c.load(Ordering::SeqCst) {
                    json!({"ok": false, "id": v["id"], "error": "control busy"})
                } else {
                    json!({"ok": true, "id": v["id"], "result": {"documents": [
                        {"document_id": "doc-a", "path": fa_c, "active": true, "dirty": false},
                        {"document_id": "doc-b", "path": fb_c, "active": false, "dirty": true}
                    ]}})
                };
                let _ = s.write_all(format!("{res}\n").as_bytes()).await;
            });
        }
    });
    let root_str = r.root.to_string_lossy().into_owned();
    crate::solidcraft::embed::set_control_for_test(&root_str, port, "tok", &fa);

    // 1. Replacing/opening inactive dirty tab b.sc is blocked!
    let (ok, v) = r.call("open", json!({"path":"b.sc"})).await;
    assert!(!ok && v["coedit"]["blocked"] == "unsaved_user_edits", "{v}");
    // 2. Saving over inactive dirty tab b.sc is blocked!
    let (ok, v) = r.call("save", json!({"path":"b.sc"})).await;
    assert!(!ok && v["coedit"]["blocked"] == "unsaved_user_edits", "{v}");
    // 3. Checkpoint restore targeting inactive dirty tab b.sc is blocked BEFORE restore_file touches disk!
    std::fs::write(&fb, "b-disk-preserved").unwrap();
    let (ok, v) = r.s.checkpoint(&r.seam, &json!({"action":"restore"}), &|_| Box::pin(async { Ok(()) })).await;
    assert!(!ok && v["coedit"]["blocked"] == "unsaved_user_edits", "{v}");
    assert_eq!(std::fs::read_to_string(&fb).unwrap(), "b-disk-preserved");
    // 4. Editing active clean tab a.sc still succeeds!
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await;
    assert!(ok, "clean active tab edit should succeed: {v}");
    // 5. Control document.list failure fails closed on write/replace!
    fail_list.store(true, Ordering::SeqCst);
    let (ok, v) = r.call("open", json!({"path":"b.sc"})).await;
    assert!(!ok && v["coedit"]["blocked"] == "busy", "must fail closed on tab list error: {v}");

    crate::solidcraft::embed::set_live_for_test(&root_str, false);
    srv.abort();
}

#[test]
fn a_design_argument_names_a_project_cad_file_or_is_refused() {
    let d = crate::plat::tmp::dir("sc-design-arg"); std::fs::create_dir_all(d.join("mech")).unwrap();
    std::fs::write(d.join("mech/arm.sc"), "x").unwrap(); std::fs::write(d.join("notes.md"), "x").unwrap();
    let root = d.to_string_lossy().into_owned();
    assert_eq!(super::design_target(&root, "mech/arm.sc"), Ok(format!("{root}/mech/arm.sc")));
    assert_eq!(super::design_target(&root, &format!("{root}/mech/arm.sc")), Ok(format!("{root}/mech/arm.sc")));
    for (bad, why) in [("mech/gone.sc", "does not exist"), ("notes.md", "not a CAD file"), ("/elsewhere/x.sc", "not in this project")] {
        let e = super::design_target(&root, bad).unwrap_err(); assert!(e.contains(why) && e.contains("nothing was done"), "{bad}: {e}");
    }
}

#[tokio::test]
async fn untouched_step_import_allows_bridged_open_and_edited_import_blocks_it() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let mut r = rig();
    r.pane.store(true, Ordering::SeqCst);
    r.s.interactive_gate = Some(false);
    let step = r.root.join("key_switch.step");
    let sc = r.root.join("key_switch.sc");
    std::fs::write(&step, "STEP-V1").unwrap();
    std::fs::write(&sc, "SC-V1").unwrap();
    let step_s = step.to_string_lossy().into_owned();
    let root_str = r.root.to_string_lossy().into_owned();

    // Mock SolidCraft control server reporting active imported STEP with path: null, dirty: true
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let undo_count = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let uc = undo_count.clone();
    let srv = tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let uc = uc.clone();
            tokio::spawn(async move {
                let mut rd = BufReader::new(&mut s);
                let mut line = String::new();
                if rd.read_line(&mut line).await.unwrap_or(0) == 0 { return }
                let v: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                let cmd = v["params"]["command"].as_str().unwrap_or("");
                let res = match cmd {
                    "document.list" => json!({"ok": true, "id": v["id"], "result": {"documents": [
                        {"document_id": "imp-1", "name": "key_switch", "path": null, "active": true, "dirty": true}
                    ]}}),
                    "document.inspect" => json!({"ok": true, "id": v["id"], "result": {
                        "name": "key_switch", "path": null, "dirty": true, "undo": uc.load(Ordering::SeqCst), "redo": 0,
                        "active_sketch": null, "params": [], "sketches": [], "revision": 3
                    }}),
                    _ => json!({"ok": true, "id": v["id"], "result": {"ok": true}}),
                };
                let _ = s.write_all(format!("{res}\n").as_bytes()).await;
            });
        }
    });
    crate::solidcraft::embed::set_control_for_test(&root_str, port, "tok", &step_s);

    // 1. Untouched STEP import (`path: null, dirty: true, undo: 0`): MUST NOT trip the unsaved-edits guard!
    std::fs::write(r.state.join("untouched_import"), "1").unwrap();
    let (ok, v) = r.call("open", json!({"path": "key_switch.step"})).await;
    assert!(ok, "untouched STEP import must not trigger Save & Continue guard: {v}");
    std::fs::write(r.state.join("untouched_import"), "1").unwrap();
    let (ok, v) = r.call("open", json!({"path": "key_switch.sc"})).await;
    assert!(ok, "switching from untouched STEP import to canonical .sc must succeed: {v}");

    // 2. Real user edit on the imported STEP (`undo: 1`): MUST trip the unsaved-edits guard!
    undo_count.store(1, Ordering::SeqCst);
    std::fs::write(r.state.join("edited_import"), "1").unwrap();
    let (ok, v) = r.call("open", json!({"path": "key_switch.sc"})).await;
    assert!(!ok && v["coedit"]["blocked"] == "unsaved_user_edits", "edited STEP import must trip guard: {v}");

    crate::solidcraft::embed::set_live_for_test(&root_str, false);
    srv.abort();
}


/// `close_idle` as the watcher calls it, with nothing left of the wait; `turn`: a turn that used the program still runs.
async fn idle(s: &Session, turn: bool) -> session::Idle { s.close_idle(Duration::ZERO, |_| async move { turn }).await }

#[test]
fn an_unused_program_is_closed_only_when_a_time_is_set() {
    for never in [None, Some("0"), Some(""), Some("x"), Some("-5")] { assert_eq!(session::idle_from(never), None, "{never:?}") }
    assert_eq!(session::idle_from(Some("8")), Some(Duration::from_secs(8)));
}

#[tokio::test]
async fn an_unused_program_ends_and_the_next_call_goes_on_with_the_same_design() {
    let r = rig(); let f = r.opened().await; let (ok, _) = r.call("execute", json!({"command":"solid.box"})).await; assert!(ok);
    std::fs::write(r.state.join("undo"), "").unwrap();
    assert_eq!(idle(&r.s, false).await, session::Idle::Closed);
    assert!(r.log().ends_with("ended\n"), "it ended by itself: {}", r.log()); assert_eq!(r.s.status(&r.seam).await["running"], false); assert_eq!(r.s.status(&r.seam).await["design"], f);
    std::fs::remove_file(r.state.join("undo")).unwrap();
    // the next call opens the same file and says nothing of it
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await; assert!(ok, "{v}");
    let b = bp(&v); assert_eq!(b["saved"], f); assert!(b.get("notes").is_none(), "{b}");
    assert_eq!(r.log().matches("start ").count(), 2); assert_eq!(r.log().matches(&format!("call open  {f}")).count(), 2);
    // what it cannot give back, it explains
    let (ok, v) = r.call("undo", json!({})).await; let why = bp(&v)["why"].as_str().unwrap_or("").to_string();
    assert!(!ok && why.contains("without use") && why.contains("solidcraft_checkpoint"), "{v}");
    // a design opened afresh has a history of its own
    let _ = r.opened().await; let (_, v) = r.call("undo", json!({})).await; assert!(!v.to_string().contains("without use"), "{v}");
}

#[tokio::test]
async fn a_program_in_use_or_with_something_to_lose_is_not_ended() {
    let r = rig(); let wait = |i| assert!(matches!(i, session::Idle::Wait(_)), "{i:?}");
    // never saved
    r.call("new_design", json!({})).await; r.call("execute", json!({"command":"solid.box"})).await; wait(idle(&r.s, false).await);
    let f = r.opened().await; let s = Arc::new(r.s); let state = &r.state;
    wait(idle(&s, true).await);
    { let _using = s.using("t1"); wait(idle(&s, false).await); }
    wait(s.close_idle(Duration::from_secs(600), |_| async { if true { panic!("asked too early") } true }).await);
    s.close_idle(Duration::ZERO, |t| async move { assert_eq!(t, ["t1"]); true }).await;
    for flag in ["dirty", "works", "inspect_fail"] { std::fs::write(state.join(flag), "").unwrap(); wait(idle(&s, false).await); std::fs::remove_file(state.join(flag)).unwrap(); }
    // the file is not the one the program knows: its state may be the only copy
    std::fs::write(&f, "someone else's").unwrap(); wait(idle(&s, false).await);
    std::fs::remove_file(&f).unwrap(); wait(idle(&s, false).await);
    std::fs::write(&f, "v0").unwrap(); assert_eq!(idle(&s, false).await, session::Idle::Closed);
    assert_eq!(idle(&s, false).await, session::Idle::Nothing);
}

#[tokio::test]
async fn a_file_that_changed_or_went_while_the_program_was_closed_is_named() {
    let r = rig(); let f = r.opened().await; r.call("execute", json!({"command":"solid.box"})).await;
    assert_eq!(idle(&r.s, false).await, session::Idle::Closed); std::fs::write(&f, "someone else's").unwrap();
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await;
    assert!(ok && bp(&v)["notes"].to_string().contains("changed by someone else"), "{v}");
    assert_eq!(idle(&r.s, false).await, session::Idle::Closed); std::fs::remove_file(&f).unwrap(); let before = r.log();
    for (ok, v) in [r.call("execute", json!({"command":"solid.box"})).await, r.s.summary(&r.seam).await, r.s.look(&r.seam, &json!({})).await] {
        assert!(!ok && v["error"].as_str().unwrap().contains("no longer there"), "{v}");
    }
    assert_eq!(r.log(), before, "nothing acted on an empty design");
    let (ok, v) = r.s.checkpoint(&r.seam, &json!({"action":"restore"}), &|_| Box::pin(async { Ok(()) })).await; assert!(ok && Path::new(&f).is_file(), "{v}");
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await; assert!(ok && bp(&v)["saved"] == f, "{v}");
}

#[tokio::test]
async fn a_program_that_does_not_end_by_itself_is_killed() {
    let r = rig(); std::fs::write(r.state.join("stay"), "").unwrap();
    let c = client::Client::start(&client::Spawn { program: (r.seam.cli)().unwrap(), mode: client::Mode::Headless, allow: vec![], env: vec![] }, Duration::from_secs(10)).await.unwrap();
    let t = Instant::now(); c.close(Duration::from_millis(300)).await; assert!(t.elapsed() < Duration::from_secs(5)); assert!(!c.alive() && r.log().ends_with("ended\n"));
}

#[test]
fn code_mode_distinguishes_no_edits_from_refused_rollback() {
    let reply = |result: Value| json!({"$content":[{"text":result.to_string()}]});
    let mut result = json!({"commands":0,"reads":1,"dry_run":true,"rolled_back":false,"value":42,"output":"before"});
    let read = super::script_result(true, &reply(result.clone()));
    assert_eq!(read["success"], true);
    assert_eq!(read["output"], "before\n42");
    result["commands"] = json!(1);
    result["rollback_refused"] = json!("another edit");
    let failed = super::script_result(false, &reply(result));
    assert_eq!(failed["success"], false);
    let text = failed["output"].as_str().unwrap();
    assert!(text.contains("before") && text.contains("another edit"));
}
