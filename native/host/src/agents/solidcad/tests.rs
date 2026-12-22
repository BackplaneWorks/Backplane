//! The session against a stand-in MCP server (a shell script that answers by tool name and keeps its "design" in a folder), so the
//! harness's paths are exercised without SolidCraft: checkpoint and save around an edit, a stalled call, a server that dies, an
//! interrupted caller, the same failure repeated, the pane opening mid-session.
#![cfg(unix)]
use super::{client::{args, Mode, Spawn}, session::{Seam, Session}, *};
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
      ok "$id" "{\\\"path\\\":$p,\\\"dirty\\\":$d,\\\"timeline\\\":[{\\\"id\\\":1,\\\"name\\\":\\\"Base\\\"}],\\\"params\\\":[]}";;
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
    *) printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32602,"message":"unknown tool"}}\n' "$id";;
  esac
done
"#;

struct Rig { _tmp: crate::plat::tmp::TempDir, root: PathBuf, state: PathBuf, seam: Seam, pane: Arc<AtomicBool>, s: Session }
fn rig() -> Rig {
    use std::os::unix::fs::PermissionsExt;
    let tmp = crate::plat::tmp::dir("solidcad");
    let (root, state, dir) = (tmp.path().join("proj"), tmp.path().join("state"), tmp.path().join("home"));
    for d in [&root, &state] { std::fs::create_dir_all(d).unwrap() }
    let prog = tmp.path().join("solidcraft-cli");
    std::fs::write(&prog, SERVER.replace("__STATE__", &state.to_string_lossy())).unwrap();
    std::fs::set_permissions(&prog, std::fs::Permissions::from_mode(0o755)).unwrap();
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
async fn scripts_target_one_design_and_only_apply_saves() {
    let r = rig(); let f = r.opened().await;
    let script = json!({"source":"solid.box({length: 4, width: 2, height: 1})"});
    let allow: &session::Guard = &|_| Box::pin(async { Ok(()) });
    let (ok, _) = r.s.call_on(&r.seam, "run_script", &script, allow, Some(&f)).await;
    assert!(!ok, "a closed pane must not run headless");
    assert!(!r.call("run_script", json!({"document":"other","source":"1"})).await.0);
    let deny: &session::Guard = &|_| Box::pin(async { Err("in review".into()) });
    assert!(!r.s.call(&r.seam, "run_script", &script, deny).await.0);
    assert!(!r.log().contains("call run_script"));
    let (ok, v) = r.call("run_script", json!({"dry_run":true, "source":"1"})).await;
    assert!(ok && bp(&v).is_null() && r.s.checkpoints().is_empty(), "{v}");
    let (ok, v) = r.call("run_script", script).await;
    assert!(ok && bp(&v)["saved"] == f && bp(&v)["checkpoint"]["of"] == f, "{v}");
}

#[test]
fn script_panel_reports_output_values_and_line_errors() {
    let reply = |v: Value| json!({"$content":[{"text":v.to_string()}]});
    assert_eq!(script_result(true, &reply(json!({"output":"width","value":42})))["output"], "width\n42");
    assert_eq!(script_result(false, &reply(json!({"error":{"line":2,"message":"wrong size"}})))["output"], "Line 2: wrong size");
    assert_eq!(script_result(false, &json!({"error":"busy"}))["output"], "busy");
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
async fn the_same_failure_three_times_is_called_out() {
    let r = rig(); r.opened().await; let a = json!({"command":"bad"});
    for _ in 0..2 { let (ok, v) = r.call("execute", a.clone()).await; assert!(!ok); assert!(bp(&v).get("stuck").is_none()) }
    let (_, v) = r.call("execute", a.clone()).await; assert!(bp(&v)["stuck"].as_str().unwrap().contains("3 times"), "{v}");
    let (_, v) = r.call("nonesuch", json!({})).await; assert_eq!(v["error"], "unknown tool");
}

#[tokio::test]
async fn an_interrupted_call_is_told_to_the_next_caller() {
    let r = rig(); r.opened().await;
    let gone = tokio::time::timeout(Duration::from_millis(150), r.call("execute", json!({"command":"slow"}))).await;
    assert!(gone.is_err(), "the caller went away mid-call");
    let (ok, v) = r.call("measure", json!({})).await; assert!(ok, "{v}");
    assert!(bp(&v)["notes"][0].as_str().unwrap().contains("solidcraft_execute call was interrupted"), "{v}");
    let (_, v) = r.call("measure", json!({})).await; assert!(bp(&v).is_null(), "said once: {v}");
}

#[tokio::test]
async fn the_session_follows_the_pane() {
    let r = rig(); r.opened().await;
    r.pane.store(true, Ordering::SeqCst);
    let (ok, v) = r.call("measure", json!({})).await; assert!(ok);
    assert!(bp(&v)["notes"][0].as_str().unwrap().contains("now open"), "{v}");
    assert!(r.log().contains("start mcp --connect 127.0.0.1:27878 --compact"), "{}", r.log());
    assert!(!r.log().contains("tok"), "the token is never an argument");
    assert_eq!(r.s.status(&r.seam).await["session"], "pane");
    // the person opened another design in the window: the checkpoint before the next change is of that file
    let g = r.root.join("other.sc").to_string_lossy().into_owned(); std::fs::write(&g, "theirs").unwrap(); std::fs::write(r.state.join("path"), &g).unwrap();
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await; assert!(ok, "{v}");
    assert_eq!(bp(&v)["checkpoint"]["of"], g, "{v}"); assert_eq!(bp(&v)["saved"], g);
}

#[tokio::test]
async fn a_step_file_has_no_design_file_until_it_is_saved() {
    let r = rig(); std::fs::write(r.root.join("case.step"), "ISO-10303-21;").unwrap();
    let (ok, _) = r.call("open", json!({"path":"case.step"})).await; assert!(ok);
    let (ok, v) = r.call("execute", json!({"command":"solid.hole"})).await; assert!(ok);
    let b = bp(&v); assert!(b.get("saved").is_none() && b["next"].as_str().unwrap().contains("no file yet"), "{b}");
    assert!(r.s.checkpoints().is_empty());
    let (ok, _) = r.call("save", json!({"path":"case.sc"})).await; assert!(ok);
    let (_, v) = r.call("execute", json!({"command":"solid.hole"})).await;
    assert_eq!(bp(&v)["saved"], r.root.join("case.sc").to_string_lossy().as_ref());
    assert_eq!(r.s.checkpoints().len(), 1);
}

#[tokio::test]
async fn reload_external_reopens_modified_design_in_headless_session() {
    let r = rig();
    let f = r.opened().await;
    let open_before = r.log().matches(&format!("call open  {f}")).count();
    assert_eq!(open_before, 1);

    // Unrelated file change does not reopen
    r.s.reload_external(&[r.root.join("other.sc")]).await;
    assert_eq!(r.log().matches(&format!("call open  {f}")).count(), 1);

    // Matching file change reopens the file in the headless server
    std::fs::write(&f, "v1-remote").unwrap();
    r.s.reload_external(&[PathBuf::from(&f)]).await;
    assert_eq!(r.log().matches(&format!("call open  {f}")).count(), 2);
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
    r.s.gate_wait = Some(Duration::ZERO);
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
    r.s.gate_wait = Some(Duration::from_secs(5));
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
    r.s.gate_wait = Some(Duration::ZERO);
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

#[tokio::test]
async fn waiting_save_clears_on_timeout_and_drop() {
    let base = crate::plat::tmp::short_dir("sc-clr");
    let home = base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = crate::hub::Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();

    let mut r = rig();
    r.pane.store(true, Ordering::SeqCst);
    r.s.hub = Some(hub);
    r.s.gate_wait = Some(Duration::from_millis(60));
    let _f = r.opened().await;
    let root_str = r.root.to_string_lossy().into_owned();
    crate::solidcraft::embed::set_live_for_test(&root_str, true);
    std::fs::write(r.state.join("dirty"), "1").unwrap();

    // Gate timeout clears coedit back to Null (no stale waiting_save banner)
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await;
    assert!(!ok && v["coedit"]["blocked"] == "unsaved_user_edits", "{v}");
    assert!(crate::solidcraft::embed::coedit_state_for_test(&root_str).is_null(), "waiting_save must clear on timeout");

    // Task cancellation (drop mid-wait) also clears coedit back to Null via CoeditClear drop guard
    r.s.gate_wait = Some(Duration::from_secs(10));
    let r = Arc::new(r);
    let r2 = r.clone();
    let h = tokio::spawn(async move { r2.call("execute", json!({"command":"solid.box"})).await });
    for _ in 0..100 {
        if crate::solidcraft::embed::coedit_state_for_test(&root_str)["state"] == "waiting_save" { break }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(crate::solidcraft::embed::coedit_state_for_test(&root_str)["state"], "waiting_save");
    h.abort();
    let _ = h.await;
    for _ in 0..40 {
        if crate::solidcraft::embed::coedit_state_for_test(&root_str).is_null() { break }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(crate::solidcraft::embed::coedit_state_for_test(&root_str).is_null(), "waiting_save must clear on drop/cancel");
    crate::solidcraft::embed::set_live_for_test(&root_str, false);
}

#[test]
fn a_bridged_server_gets_the_port_and_the_folders() {
    let a = args(&Spawn { program: "x".into(), mode: Mode::Bridged { port: 7, token: "secret".into() }, allow: vec!["/p".into(), "/h/ck".into()], env: vec![] });
    assert_eq!(a, ["mcp", "--connect", "127.0.0.1:7", "--compact", "--allow-path", "/p", "--allow-path", "/h/ck"]);
    assert_eq!(args(&Spawn { program: "x".into(), mode: Mode::Headless, allow: vec![], env: vec![] }), ["mcp", "--headless", "--compact"]);
}

#[test]
fn a_folder_is_scanned_for_what_it_holds() {
    let t = crate::plat::tmp::dir("solidcad-scan"); let p = t.path();
    assert_eq!(scan(p), (false, false, false));
    std::fs::create_dir_all(p.join("boards/main")).unwrap(); std::fs::write(p.join("boards/main/main.kicad_pcb"), "").unwrap();
    assert_eq!(scan(p), (false, false, true));
    std::fs::create_dir_all(p.join(".git")).unwrap(); std::fs::write(p.join(".git/x.step"), "").unwrap();
    assert_eq!(scan(p).0, false, "hidden folders are not looked into");
    std::fs::create_dir_all(p.join("mech")).unwrap(); std::fs::write(p.join("mech/Case.STEP"), "").unwrap();
    assert_eq!(scan(p), (true, true, true));
}

#[test]
fn the_own_tools_are_named_as_the_harness_knows_them() {
    let names: Vec<String> = own_defs().iter().map(|d| d["name"].as_str().unwrap().to_string()).collect();
    for n in h::OWN { assert!(names.iter().any(|x| x == n), "{n}") }
    assert_eq!(names.len(), h::OWN.len());
}

/// The real program, when `BACKPLANE_SOLIDCRAFT_CLI` names one (`cargo test -- --ignored real_solidcraft`): model a plate with a hole,
/// see it, summarise it, change a parameter, restore the checkpoint, export STEP and STL.
#[tokio::test]
#[ignore]
async fn real_solidcraft_models_a_part() {
    let Some(cli) = cli_on_path() else { eprintln!("no solidcraft-cli: skipped"); return };
    let tmp = crate::plat::tmp::dir("solidcad-real"); let root = tmp.path().join("proj"); std::fs::create_dir_all(root.join("mech")).unwrap();
    let seam = Seam { cli: Box::new(move || Some(cli.clone())), control: Box::new(|_| None) };
    let s = Session::new(root.clone(), tmp.path().join("home"));
    let call = |tool: &'static str, a: Value| { let (s, seam) = (&s, &seam); async move { s.call(seam, tool, &a, &|_| Box::pin(async { Ok(()) })).await } };
    let tools = s.tools(&seam).await.unwrap(); assert!(tools.iter().any(|t| t["name"] == "batch") && tools.len() > 20);
    let (ok, v) = call("set_parameter", json!({"name":"w","value":40})).await; assert!(ok, "{v}");
    let (ok, v) = call("batch", json!({"verbose":false,"commands":[
        {"command":"solid.box","params":{"length":"w","width":20,"height":10,"name":"Base"}},
        {"command":"solid.cylinder","params":{"radius":3,"height":10,"operation":"cut","name":"Hole"}}]})).await;
    assert!(ok, "{v}"); let b = bp(&v); assert_eq!(b["design"]["bodies"], 1, "{b}"); assert!(b["next"].as_str().unwrap().contains("no file yet"));
    let (ok, v) = call("save", json!({"path":"mech/plate.sc"})).await; assert!(ok, "{v}");
    let (ok, v) = s.look(&seam, &json!({"views":["iso"],"width":320,"height":240})).await; assert!(ok, "{v}");
    assert!(v["$content"].as_array().unwrap().iter().any(|b| b["type"] == "image"));
    let (ok, v) = s.summary(&seam).await; assert!(ok, "{v}");
    assert_eq!(v["parameters"][0]["name"], "w"); assert!((v["total"]["volume_mm3"].as_f64().unwrap() - 7929.314).abs() < 0.01, "{v}"); assert!(v["bodies"][0]["mass_g"].as_f64().unwrap() > 0.0);
    assert!(tools.iter().any(|t| t["name"] == "run_script"));
    let file = root.join("mech/plate.sc");
    let before = std::fs::read(&file).unwrap();
    let script = r#"const width: number = 80; parameters.change({name:"w", expression:String(width)}); width"#;
    let (ok, v) = call("run_script", json!({"source":script, "dry_run":true})).await;
    let preview = serde_json::from_str::<Value>(v["$content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(ok && preview["rolled_back"] == true && preview["value"] == 80, "{v}");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    let (ok, v) = call("run_script", json!({"source":format!("{script}; check(false, 'stop')")})).await;
    assert!(!ok && v.to_string().contains("stop"), "{v}");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    let (ok, v) = call("run_script", json!({"source":script})).await; assert!(ok, "{v}");
    let b = bp(&v); assert_eq!(b["design"]["bbox"]["size"][0], 80.0, "{b}"); assert!(b["saved"].as_str().unwrap().ends_with("plate.sc")); assert!(!s.checkpoints().is_empty());
    let (ok, v) = s.checkpoint(&seam, &json!({"action":"restore"}), &|_| Box::pin(async { Ok(()) })).await; assert!(ok, "{v}"); assert_eq!(v["design"]["bbox"]["size"][0], 40.0, "{v}");
    for out in ["mech/plate.step", "mech/plate.stl"] { let (ok, v) = call("export", json!({"path":out})).await; assert!(ok, "{v}"); assert!(root.join(out).metadata().unwrap().len() > 100) }
    let (ok, v) = call("execute", json!({"command":"solid.fillet","params":{"radius":500}})).await; assert!(!ok, "{v}");
    s.stop().await;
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
    r.s.gate_wait = Some(Duration::ZERO);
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

#[tokio::test]
async fn export_refreshes_displayed_step_in_live_pane() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let base = crate::plat::tmp::short_dir("sc-exp-ref");
    let home = base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = crate::hub::Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();

    let mut r = rig();
    r.s.hub = Some(hub);
    let step = r.root.join("key_switch.step");
    std::fs::write(&step, "STEP-OLD").unwrap();
    let step_s = step.to_string_lossy().into_owned();
    let root_str = r.root.to_string_lossy().into_owned();

    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let reopened = Arc::new(AtomicBool::new(false));
    let re_c = reopened.clone();
    let srv = tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let re_c = re_c.clone();
            tokio::spawn(async move {
                let mut rd = BufReader::new(&mut s);
                let mut line = String::new();
                if rd.read_line(&mut line).await.unwrap_or(0) == 0 { return }
                let v: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                let cmd = v["params"]["command"].as_str().unwrap_or("");
                let res = match cmd {
                    "doc.open" => {
                        re_c.store(true, Ordering::SeqCst);
                        json!({"ok": true, "id": v["id"], "result": {"bodies": ["key_switch"]}})
                    }
                    "document.list" => json!({"ok": true, "id": v["id"], "result": {"documents": [
                        {"document_id": "imp-1", "name": "key_switch", "path": null, "active": true, "dirty": true}
                    ]}}),
                    "document.inspect" => json!({"ok": true, "id": v["id"], "result": {
                        "name": "key_switch", "path": null, "dirty": true, "undo": 0, "redo": 0,
                        "active_sketch": null, "params": [], "sketches": [], "revision": 3
                    }}),
                    _ => json!({"ok": true, "id": v["id"], "result": {"ok": true}}),
                };
                let _ = s.write_all(format!("{res}\n").as_bytes()).await;
            });
        }
    });
    crate::solidcraft::embed::set_control_for_test(&root_str, port, "tok", &step_s);

    // Headless or bridged export overwrites `key_switch.step` while live pane displays `key_switch.step` -> auto-refreshes!
    let (ok, v) = r.call("export", json!({"path": "key_switch.step"})).await;
    assert!(ok, "{v}");
    assert!(reopened.load(Ordering::SeqCst), "solidcraft_export must refresh displayed STEP in live SolidCraft pane");

    crate::solidcraft::embed::set_live_for_test(&root_str, false);
    srv.abort();
}
