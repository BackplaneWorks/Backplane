//! The session against a stand-in MCP server (a shell script that answers by tool name and keeps its "design" in a folder), so the
//! harness's paths are exercised without SolidCraft: checkpoint and save around an edit, a stalled call, a server that dies, an
//! interrupted caller, the same failure repeated, the pane opening mid-session.
#![cfg(unix)]
use super::{session::{Seam, Session}, *};
use std::sync::atomic::{AtomicBool, Ordering};

/// The stand-in: one JSON line in, one out. State in `$S`: `path` (the design's file), `dirty`, `log` (one line per start and call),
/// `doc` (the tab it is on) and `rev`. Its own changes leave `dirty` empty; a test that writes "1" there is the person, and moves the
/// revision `document.revision` tells, as the real program does. `closed`: the tab it was on is gone.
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
  case "$name $line" in screenshot*'"grid":false'*) echo "no grid" >> "$S/log";; esac
  if [ -f "$S/closed" ]; then case "$name $line" in
    open*|new_design*) rm "$S/closed";;
    *) bad "$id" "no open design matches"; continue;; esac; fi
  doc=main; [ -s "$S/doc" ] && doc=$(cat "$S/doc")
  bump() { echo x >> "$S/rev"; }
  case "$name" in
    new_design) case "$line" in *'"new_tab":true'*) ;; *) [ -f "$S/dirty" ] && echo "DISCARDED" >> "$S/log";; esac
      bump; printf 'new%s' "$(wc -l < "$S/rev" | tr -d ' ')" > "$S/doc"; : > "$S/path"; rm -f "$S/dirty"; ok "$id" "{}";;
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
    open) if [ -f "$S/open_fail" ]; then bad "$id" "cannot read it"; continue; fi
      printf '%s' "$path" > "$S/path"; case "$path" in *.step) : > "$S/path";; esac; rm -f "$S/dirty" "$S/untouched_import" "$S/edited_import"; printf '%s' "$path" > "$S/doc"; ok "$id" "{}";;
    save) [ -n "$path" ] && printf '%s' "$path" > "$S/path"; rm -f "$S/dirty" "$S/untouched_import" "$S/edited_import"; n=$(grep -c "call save" "$S/log"); printf 'saved %s' "$n" > "$(cat "$S/path")"; ok "$id" "{}";;
    export) [ -n "$path" ] && printf 'exported-%s' "$(grep -c "call export" "$S/log")" > "$path"; ok "$id" "{}";;
    run_script) case "$line" in
      *'"rollback_on_read_error":false'*) bump; : > "$S/dirty"
        bad "$id" "{\\\"rolled_back\\\":false,\\\"note\\\":\\\"rollback_on_read_error: false, so valid edits stay after the read-only step failed\\\"}"; continue;;
      *'read_failed'*) bad "$id" "{\\\"rolled_back\\\":true}"; continue;;
    esac
    case "$line" in *'"dry_run":true'*) ;; *) bump; : > "$S/dirty";; esac; ok "$id" "{}";;
    batch) bump; : > "$S/dirty"; bad "$id" "step 2 failed";;
    execute) case "$cmd" in
        document.revision) n=0; [ -f "$S/rev" ] && n=$(wc -l < "$S/rev" | tr -d ' '); d=0; [ -f "$S/dirty" ] && d=$(wc -c < "$S/dirty" | tr -d ' ')
          ok "$id" "{\\\"document_id\\\":\\\"$doc\\\",\\\"revision\\\":$((n * 100 + d))}";;
        file.export_parts)
          folder=$(printf '%s' "$line" | sed -n 's/.*"folder":"\([^"]*\)".*/\1/p')
          case "$line" in
            *'"dry_run":true'*) ok "$id" "{\\\"dry_run\\\":true,\\\"files\\\":[{\\\"path\\\":\\\"$folder/a.step\\\"},{\\\"path\\\":\\\"$folder/b.step\\\"}]}";;
            *) echo exported >> "$S/log"; ok "$id" "{}";;
          esac;;
        file.revert_saved) rm -f "$S/dirty"; ok "$id" "{}";;
        hang) exec sleep 600;;
        slow) sleep 1; bump; : > "$S/dirty"; ok "$id" "{}";;
        bad) bad "$id" "no such edge";;
        *) bump; : > "$S/dirty"; ok "$id" "{}";; esac;;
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
    /// A hub, so the person is asked in the pane's banner.
    async fn with_hub(&mut self) {
        let home = crate::plat::tmp::short_dir("sc-choice").join("home");
        std::fs::create_dir_all(&home).unwrap();
        let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        self.s.hub = Some(crate::hub::Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap());
    }
    /// The pane is open and the person can be asked; what they do not answer runs out after `limit`.
    async fn paned(limit: Duration) -> Rig {
        let mut r = rig(); r.pane.store(true, Ordering::SeqCst); r.with_hub().await;
        r.s.interactive_gate = Some(true); r.s.ask = (limit, Duration::from_millis(50)); r
    }
    fn banner(&self) -> Value { crate::solidcraft::embed::coedit_state_for_test(&self.root.to_string_lossy()) }
    async fn asked(&self) {
        tokio::time::timeout(Duration::from_secs(10), async { while self.banner()["state"] != "waiting_save" { tokio::time::sleep(Duration::from_millis(10)).await } }).await.expect("the banner asks");
    }
    fn person_edits(&self) { std::fs::write(self.state.join("dirty"), "1").unwrap() }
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
async fn assembly_export_guards_every_planned_output_before_writing() {
    let r = rig();
    r.opened().await;
    let step = json!({"command":"file.export_parts","params":{"folder":"parts","overwrite":true}});
    let dir = r.root.join("parts");
    let (ok, err) = r.s.call(&r.seam, "execute", &step, &move |files| {
        assert_eq!(files, ["a.step", "b.step"].map(|name| dir.join(name).to_string_lossy().into_owned()));
        Box::pin(async { Err("review blocked".into()) })
    }).await;
    assert!(!ok && err["error"] == "review blocked", "{err}");
    assert!(!r.log().contains("exported"));
    let (ok, err) = r.call("batch", json!({"commands":[step]})).await;
    assert!(!ok && err["error"].as_str().unwrap().contains("separately"), "{err}");
    let (ok, reply) = r.call("execute", step).await;
    assert!(ok && r.log().contains("exported"), "{reply}");
    assert!(!r.log().contains("call save "));
}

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
    assert_eq!(r.log().matches("no grid").count(), 2, "every view leaves out the ground grid, which barely compresses: {}", r.log());
    let (_, v) = r.call("execute", json!({"command":"view.fit"})).await; assert!(bp(&v).get("next").is_none(), "a read is no edit: {v}");
    // the restore puts the file back and reopens it, keeping what was there
    let (ok, v) = r.s.checkpoint(&r.seam, &json!({"action":"restore"}), &|_| Box::pin(async { Ok(()) })).await; assert!(ok, "{v}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "v0"); assert_eq!(v["kept"]["note"], "before restoring checkpoint 1");
    assert!(r.log().lines().last().unwrap().starts_with("call measure") && r.log().matches(&format!("call open  {f}")).count() == 2, "{}", r.log());
}

#[tokio::test]
async fn read_failure_keeps_the_error_and_only_saves_explicitly_retained_edits() {
    let r = rig();
    let file = r.opened().await;
    let (ok, v) = r.call("run_script", json!({"source":"read_failed"})).await;
    assert!(!ok && bp(&v).get("saved").is_none(), "{v}");
    assert_eq!(bp(&v)["checkpoint"]["of"], file);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "v0");
    let (ok, v) = r.call("run_script", json!({"source":"read_failed","rollback_on_read_error":false})).await;
    assert!(!ok, "{v}");
    assert_eq!(bp(&v)["saved"], file, "{v}");
    assert_eq!(r.s.checkpoints().len(), 1, "the pre-edit bytes were unchanged");
    assert_eq!(bp(&v)["design"]["unsaved"], false);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "saved 1");
}

#[tokio::test]
async fn file_batches_get_the_same_write_guards_as_inline_steps() {
    let r = rig();
    r.opened().await;
    let no: &session::Guard = &|p| Box::pin(async move { Err(format!("in review: {}", p.join(","))) });
    let file = r.root.join("batch.json");
    let steps = json!([{"command":"execute","params":{"command":"file.trash","params":{"path":"other.sc"}}}]);
    for script in [steps.clone(),json!({"commands":steps})] {
        std::fs::write(&file, script.to_string()).unwrap();
        let (ok,v) = r.s.call(&r.seam, "batch", &json!({"path":"batch.json"}), no).await;
        assert!(!ok && v["error"].as_str().unwrap().contains("other.sc"), "{v}");
    }
    std::fs::write(&file, r#"[{"command":"file.export_parts","params":{"folder":"out"}}]"#).unwrap();
    let (ok,v) = r.call("batch", json!({"path":file})).await;
    assert!(!ok && v["error"].as_str().unwrap().contains("separately"), "{v}");
    for a in [json!({"path":"../batch.json"}), json!({"path":file,"commands":[]})] {
        assert!(!r.call("batch", a).await.0);
    }
    assert!(!r.log().contains("call batch"));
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
    r.s.fixed_budget = None; // it was for the stall: a machine under load takes longer than that over a call that works
    let (ok, v) = r.call("measure", json!({})).await; assert!(ok, "the session works again: {v}");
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
    // 2. A batch is blocked the same.
    let (ok, v) = r.call("batch", json!({"commands":[]})).await;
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
    r.with_hub().await;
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

const LONG: Duration = Duration::from_secs(60);

#[tokio::test]
async fn the_agents_own_unsaved_design_never_waits_for_the_person() {
    let r = Rig::paned(LONG).await;
    let go = async {
        // a design without a file: nothing can be saved after an edit, so it stays unsaved from one call to the next
        for (tool, a) in [("new_design", json!({})), ("execute", json!({"command":"solid.box"})), ("execute", json!({"command":"solid.fillet"})), ("save", json!({"path":"mech/new.sc"}))] {
            if tool == "save" { std::fs::create_dir_all(r.root.join("mech")).unwrap() }
            let (ok, v) = r.call(tool, a).await; assert!(ok, "{tool}: {v}");
        }
        // a batch that fails half way leaves its first steps unsaved
        let (ok, v) = r.call("batch", json!({"commands":[]})).await; assert!(!ok && v.to_string().contains("step 2 failed"), "{v}");
        let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await; assert!(ok, "{v}");
        assert_eq!(bp(&v)["saved"], r.root.join("mech/new.sc").to_string_lossy().as_ref());
        // and so does one that is put back
        r.call("batch", json!({"commands":[]})).await;
        let (ok, v) = r.s.checkpoint(&r.seam, &json!({"action":"restore"}), &|_| Box::pin(async { Ok(()) })).await; assert!(ok, "{v}");
        assert_eq!(v["design"]["unsaved"], false, "{v}");
    };
    tokio::time::timeout(Duration::from_secs(20), go).await.expect("nothing waits");
    // the person's edit on top of it is theirs
    r.call("new_design", json!({})).await; r.call("execute", json!({"command":"solid.box"})).await; r.person_edits();
    let ((ok, v), ()) = tokio::join!(r.call("execute", json!({"command":"solid.box"})), async { r.asked().await; assert_eq!(r.banner()["document_id"].as_str().unwrap().get(..3), Some("new"), "{}", r.banner()); assert_eq!(r.banner()["file"], "");
        crate::solidcraft::embed::coedit_gate(&r.root.to_string_lossy()).resolve(crate::solidcraft::embed::CoeditDecision::Keep) });
    assert!(!ok && v["coedit"]["blocked"] == "user_kept_edits", "{v}");
}

#[tokio::test]
async fn an_interrupted_edit_is_still_the_agents() {
    let r = Rig::paned(LONG).await; r.call("new_design", json!({})).await;
    let cut = tokio::time::timeout(Duration::from_millis(500), r.call("execute", json!({"command":"slow"}))).await; assert!(cut.is_err());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (ok, v) = tokio::time::timeout(Duration::from_secs(10), r.call("execute", json!({"command":"solid.box"}))).await.expect("nothing waits"); assert!(ok, "{v}");
}

#[tokio::test]
async fn work_elsewhere_goes_on_over_the_persons_unsaved_edits() {
    let r = Rig::paned(LONG).await; r.opened().await; std::fs::write(r.root.join("b.sc"), "b0").unwrap();
    let go = async {
        r.person_edits(); let (ok, v) = r.call("open", json!({"path":"b.sc"})).await; assert!(ok, "{v}");
        r.person_edits(); let (ok, v) = r.call("execute", json!({"command":"document.activate","params":{"document_id":"x"}})).await; assert!(ok, "{v}");
        r.person_edits(); let (ok, v) = r.call("new_design", json!({"new_tab":true})).await; assert!(ok, "{v}");
        // one that would take the open design's place gets its own tab
        r.person_edits(); let (ok, v) = r.call("new_design", json!({})).await; assert!(ok, "{v}");
    };
    tokio::time::timeout(Duration::from_secs(10), go).await.expect("nothing waits");
    assert!(!r.log().contains("DISCARDED"), "{}", r.log()); assert!(r.banner().is_null());
}

#[tokio::test]
async fn others_go_on_while_a_call_waits_for_the_person() {
    let r = Arc::new(Rig::paned(LONG).await); r.opened().await; r.person_edits();
    let spawn = |r: &Arc<Rig>| { let r = r.clone(); tokio::spawn(async move { r.call("execute", json!({"command":"solid.box"})).await }) };
    let one = spawn(&r); r.asked().await; let first = r.banner()["request"].clone();
    let quick = async {
        let st = r.s.status(&r.seam).await; assert_eq!(st["waiting_for_person"]["tool"], "execute", "{st}"); assert!(st.get("busy").is_none(), "{st}");
        for t in ["running", "cancel", "measure"] { let (ok, v) = r.call(t, json!({})).await; assert!(ok, "{t}: {v}"); }
    };
    tokio::time::timeout(Duration::from_secs(5), quick).await.expect("nothing queues behind the question");
    // a second call asks too; stopped, it leaves the first one's question up
    let two = spawn(&r); tokio::time::timeout(Duration::from_secs(5), async { while r.banner()["request"] == first { tokio::time::sleep(Duration::from_millis(10)).await } }).await.unwrap();
    two.abort(); tokio::time::timeout(Duration::from_secs(5), async { while r.banner()["request"] != first { tokio::time::sleep(Duration::from_millis(10)).await } }).await.expect("the first question is back");
    // one answer reaches everybody who waits, and the banner goes
    let three = spawn(&r); tokio::time::timeout(Duration::from_secs(5), async { while r.banner()["request"] == first { tokio::time::sleep(Duration::from_millis(10)).await } }).await.unwrap();
    std::fs::remove_file(r.state.join("dirty")).unwrap();
    crate::solidcraft::embed::coedit_gate(&r.root.to_string_lossy()).resolve(crate::solidcraft::embed::CoeditDecision::Save);
    for t in [one, three] { let (ok, v) = tokio::time::timeout(Duration::from_secs(10), t).await.unwrap().unwrap(); assert!(ok, "{v}"); }
    assert!(r.banner().is_null());
    // stopped: no banner stays, and an old answer is nobody's
    r.person_edits(); let four = spawn(&r); r.asked().await; four.abort();
    tokio::time::timeout(Duration::from_secs(5), async { while !r.banner().is_null() { tokio::time::sleep(Duration::from_millis(10)).await } }).await.expect("the banner goes with the call");
}

#[tokio::test]
async fn the_wait_ends_without_the_button() {
    // saved with the program's own Save
    let r = Rig::paned(LONG).await; r.opened().await; r.person_edits();
    let ((ok, v), ()) = tokio::join!(r.call("execute", json!({"command":"solid.box"})), async { r.asked().await; std::fs::remove_file(r.state.join("dirty")).unwrap() });
    assert!(ok, "{v}"); assert!(r.banner().is_null());
    // or nobody answers: the agent is told what it can do meanwhile
    let r = Rig::paned(Duration::from_millis(300)).await; let f = r.opened().await; r.person_edits();
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await;
    assert!(!ok && v["coedit"]["blocked"] == "no_answer" && v["error"].as_str().unwrap().contains("solidcraft_new_design"), "{v}");
    assert!(r.banner().is_null()); assert_eq!(std::fs::read_to_string(&f).unwrap(), "v0");
}

#[tokio::test]
async fn status_and_running_answer_while_a_call_runs() {
    let r = Arc::new(rig()); r.opened().await; let r2 = r.clone();
    let slow = tokio::spawn(async move { r2.call("execute", json!({"command":"hang"})).await }); tokio::time::sleep(Duration::from_millis(300)).await;
    let st = tokio::time::timeout(Duration::from_secs(5), r.s.status(&r.seam)).await.expect("status does not queue");
    assert_eq!(st["busy"]["tool"], "execute", "{st}"); assert_eq!(st["running"], true); assert!(st["design"].as_str().unwrap().ends_with("a.sc"));
    slow.abort();
}

#[tokio::test]
async fn a_closed_tab_is_named_and_a_new_one_goes_on() {
    let r = Rig::paned(LONG).await; r.opened().await; std::fs::write(r.state.join("closed"), "").unwrap();
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await;
    assert!(!ok && v["coedit"]["blocked"] == "closed" && v["error"].as_str().unwrap().contains("solidcraft_open"), "{v}");
    let (ok, v) = r.call("new_design", json!({})).await; assert!(ok, "{v}"); assert!(r.log().contains("call new_design"));
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await; assert!(ok, "{v}");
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

    // 1. Exporting over inactive dirty tab b.sc is blocked! (Opening it only shows the tab: SolidCraft keeps its edits.)
    let (ok, v) = r.call("export", json!({"path":"b.sc"})).await;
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
    // 5. Control document.list failure fails closed on write!
    fail_list.store(true, Ordering::SeqCst);
    let (ok, v) = r.call("save", json!({"path":"b.sc"})).await;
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

    crate::solidcraft::embed::set_control_for_test(&root_str, port, "tok", &step_s);
    let (ok, v) = r.call("open", json!({"path": "key_switch.step"})).await; assert!(ok, "{v}");
    // 2. Real user edit on the imported STEP (`undo: 1`): MUST trip the unsaved-edits guard!
    undo_count.store(1, Ordering::SeqCst);
    std::fs::write(r.state.join("edited_import"), "1").unwrap();
    let (ok, v) = r.call("execute", json!({"command": "solid.box"})).await;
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

#[test]
fn both_mcp_modes_require_explicit_folders() {
    for mode in [client::Mode::Headless, client::Mode::Bridged { port: 5000, token: "test".into() }] {
        let mut spawn = client::Spawn { program: "solidcraft-cli".into(), mode, allow: vec![], env: vec![] };
        assert!(client::args(&spawn).contains(&"--require-allow-path".to_string()));
        spawn.allow = vec!["project".into(), "session".into()];
        let args = client::args(&spawn);
        assert!(args.ends_with(&["--require-allow-path".into(), "--allow-path".into(), "project".into(), "--allow-path".into(), "session".into()]));
        assert!(!args.iter().any(|arg| arg == "--allow-any-path"));
    }
}

#[tokio::test]
async fn a_program_that_does_not_end_by_itself_is_killed() {
    let r = rig(); std::fs::write(r.state.join("stay"), "").unwrap();
    let c = client::Client::start(&client::Spawn { program: (r.seam.cli)().unwrap(), mode: client::Mode::Headless, allow: vec![r.root.clone()], env: vec![] }, Duration::from_secs(10)).await.unwrap();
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

#[tokio::test]
async fn opening_another_design_leaves_the_window_on_what_the_person_looks_at() {
    let r = rig(); r.pane.store(true, Ordering::SeqCst);
    let (root, shown) = (r.root.to_string_lossy().into_owned(), r.root.join("shown.sc").to_string_lossy().into_owned());
    std::fs::write(&shown, "theirs").unwrap(); std::fs::write(r.root.join("other.sc"), "o").unwrap();
    crate::solidcraft::embed::set_live_for_test(&root, false);
    crate::solidcraft::embed::set_file_for_test(&root, &shown);
    let word = || async { r.s.status(&r.seam).await["session"].as_str().unwrap().to_string() };
    // on the file the window shows, the person sees the work
    let (ok, v) = r.call("open", json!({"path":"shown.sc"})).await; assert!(ok, "{v}"); assert_eq!(word().await, "pane");
    // a call that can only move the window is refused
    let before = r.log();
    for (t, a) in [("execute", json!({"command":"document.activate","params":{"document_id":"x"}})), ("run_script", json!({"source":"run(\"doc.open\", {})"}))] {
        let (ok, v) = r.call(t, a).await; assert!(!ok && v["error"].as_str().unwrap().contains("on show"), "{v}");
    }
    assert_eq!(r.log(), before);
    // one that fails to open leaves the tools where they were
    std::fs::write(r.state.join("open_fail"), "").unwrap();
    let (ok, _) = r.call("open", json!({"path":"other.sc"})).await; assert!(!ok); std::fs::remove_file(r.state.join("open_fail")).unwrap();
    assert!(r.s.in_window(&r.seam));
    // another design, or a new one, is worked on headless; the window is not told
    let (ok, v) = r.call("open", json!({"path":"other.sc"})).await; assert!(ok, "{v}");
    assert_eq!(bp(&v)["window"]["shows"], shown, "{v}"); assert!(!r.s.in_window(&r.seam)); assert_eq!(crate::solidcraft::embed::open_file_of(&root), shown);
    let (ok, v) = r.call("execute", json!({"command":"solid.box"})).await; assert!(ok, "{v}"); assert!(!r.s.in_window(&r.seam));
    // the person opens it: the tools join them there
    crate::solidcraft::embed::set_file_for_test(&root, &r.root.join("other.sc").to_string_lossy()); assert!(r.s.in_window(&r.seam));
    crate::solidcraft::embed::set_file_for_test(&root, &shown); assert!(!r.s.in_window(&r.seam));
    // and going back to the file on show does too
    let (ok, v) = r.call("open", json!({"path":"shown.sc"})).await; assert!(ok, "{v}"); assert!(r.s.in_window(&r.seam));
    let (ok, v) = r.call("new_design", json!({})).await; assert!(ok, "{v}"); assert!(!r.s.in_window(&r.seam));
    crate::solidcraft::embed::set_file_for_test(&root, "");
}

/// A list of checkpoints that cannot be read is left alone: nothing is added to it as if it were empty, no older copy is replaced, and the agent is told.
#[tokio::test]
async fn an_unreadable_list_of_checkpoints_is_never_written_over() {
    let r = rig(); let f = r.opened().await; let edit = || r.call("execute", json!({"command":"solid.box","params":{"length":4}}));
    assert!(edit().await.0); let cks = r.s.checkpoints(); assert_eq!(cks.len(), 1);
    let list = r._tmp.path().join("home/checkpoints.json"); let copy = list.with_file_name(format!("{}.sc", cks[0].id)); let first = std::fs::read(&copy).unwrap(); let whole = std::fs::read(&list).unwrap();
    std::fs::write(&list, &whole[..whole.len() / 2]).unwrap();
    let (ok, v) = edit().await; assert!(ok, "the edit itself goes on: {v}"); assert!(v.to_string().contains("list of checkpoints"), "{v}");
    assert_eq!(std::fs::read(&list).unwrap(), &whole[..whole.len() / 2]); assert_eq!(std::fs::read(&copy).unwrap(), first);
    assert!(r.s.checkpoint_file(&f, "n", true).is_err());
    std::fs::write(&list, &whole).unwrap(); assert!(r.s.checkpoint_file(&f, "n", true).unwrap().is_some()); assert_eq!(r.s.checkpoints().len(), 2);
}
