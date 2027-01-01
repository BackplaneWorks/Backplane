//! What a company's policy takes away (shell, file writes, web search, web fetch) reaches the other agents by their own switches; without a policy they start as they always did.
use super::*;
use crate::enterprise::policy::{set_for_test, Capability::*};
use providers::{Denied, TurnIn};

const NONE: Denied = Denied { shell: false, write: false, search: false, fetch: false };
const ALL: Denied = Denied { shell: true, write: true, search: true, fetch: true };
const MODES: [&str; 4] = ["approval-required", "auto-accept-edits", "auto", "full-access"];
fn turn(runtime: &str, denied: Denied) -> TurnIn { TurnIn { thread: "t1".into(), gen: "9".into(), runtime: runtime.into(), text: "hi".into(), prompt: "P".into(), mcp_url: "http://m".into(), denied, ..Default::default() } }
fn words(v: &[String]) -> String { v.join(" ") }

#[test] fn codex_loses_what_the_policy_takes_in_every_mode() {
    let of = |runtime: &str, session: &str, denied| { let a = codex::ArgsIn { model: "", session, fork: false, runtime, effort: "", think: false, images: &[], mcp_url: "http://m", pcbparts: "", prompt: "", extra: &[], denied };
        (words(&codex::args_with_profile(&a, "p")), codex::profile_toml(&a)) };
    // no policy: the bytes of before
    assert_eq!(of("full-access", "", NONE).0, "exec -p p --json --skip-git-repo-check --dangerously-bypass-approvals-and-sandbox -");
    assert_eq!(of("auto", "S", NONE).0, "exec -p p resume S --json --skip-git-repo-check -c sandbox_mode=workspace-write -");
    assert_eq!(of("full-access", "", NONE).1, "features.apps = false\nmcp_servers.backplane.url = \"http://m\"\nmcp_servers.backplane.bearer_token_env_var = \"BACKPLANE_MCP_BEARER_TOKEN\"\nmcp_servers.backplane.default_tools_approval_mode = \"approve\"\nmcp_servers.backplane.tool_timeout_sec = 86400\n");
    for m in MODES {
        let (args, toml) = of(m, "", Denied { write: true, ..NONE }); assert!(args.contains("-s read-only") && !args.contains("bypass"), "{m}: {args}"); assert!(toml.contains("approval_policy = \"never\"\n") && !toml.contains("shell_tool") && !toml.contains("web_search"), "{toml}");
        assert!(of(m, "S", Denied { write: true, ..NONE }).0.contains("-c sandbox_mode=read-only"), "{m}, resumed");
        let (args, toml) = of(m, "", Denied { shell: true, ..NONE }); assert_eq!(args, of(m, "", NONE).0); assert_eq!(toml, format!("features.shell_tool = false\n{}", of(m, "", NONE).1));
        for d in [Denied { search: true, ..NONE }, Denied { fetch: true, ..NONE }] { assert_eq!(of(m, "", d).1, format!("web_search = \"disabled\"\n{}", of(m, "", NONE).1)) }
    }
    // Backplane's own tools are asked for as the thread's mode has it, not as the sandbox
    assert!(of("full-access", "", ALL).1.contains("mcp_servers.backplane.default_tools_approval_mode = \"approve\""));
    crate::mcpx::toml::parse(&of("auto", "", ALL).1).unwrap();
}

#[test] fn grok_loses_what_the_policy_takes_in_every_mode() {
    let argv = |m, d| words(&providers::driver("grok").unwrap().driver.argv(&turn(m, d)));
    assert_eq!(MODES.map(|m| argv(m, NONE)), ["--permission-mode default agent stdio", "--permission-mode acceptEdits agent stdio", "--permission-mode auto agent stdio", "agent --always-approve stdio"]);
    for m in MODES {
        assert_eq!(argv(m, ALL), format!("--deny Bash --deny Edit --deny WebSearch --deny WebFetch --disable-web-search {}", argv(m, NONE)));
        assert_eq!(argv(m, Denied { fetch: true, ..NONE }), format!("--deny WebFetch {}", argv(m, NONE)));
    }
}

#[test] fn opencode_loses_what_the_policy_takes_in_every_mode() {
    let conf = |m, d| providers::driver("opencode").unwrap().driver.env(&turn(m, d))[0].1.clone();
    assert_eq!(conf("full-access", NONE), r#"{"permission":{"edit":"allow","bash":"allow","webfetch":"allow"}}"#);
    for m in MODES { assert_eq!(conf(m, ALL), r#"{"permission":{"edit":"deny","bash":"deny","webfetch":"deny","websearch":"deny"}}"#) }
    assert_eq!(conf("approval-required", Denied { shell: true, ..NONE }), r#"{"permission":{"edit":"ask","bash":"deny","webfetch":"ask"}}"#);
}

#[test] fn antigravity_gets_the_policys_rules_beside_the_persons_own() {
    use providers::agy_cli::{denied_args, own_deny};
    let d = dir("pa-agy"); let at = d.join(".gemini/antigravity-cli"); std::fs::create_dir_all(&at).unwrap(); let put = |t: &str| std::fs::write(at.join("settings.json"), t).unwrap();
    assert_eq!(own_deny(&d), Ok(vec![]), "no file");
    for t in ["", "{}", r#"{"permissions":{"allow":["command(ls)"]}}"#] { put(t); assert_eq!(own_deny(&d), Ok(vec![]), "{t}") }
    put("\u{feff}{\"permissions\":{\"deny\":[\"read_file(/secret)\",\"command(*)\"]}}"); let own = own_deny(&d).unwrap();
    assert_eq!(denied_args(&ALL, &own), ["--settings", r#"{"permissions":{"deny":["read_file(/secret)","command(*)","write_file(*)","read_url(*)"]}}"#], "a list given takes the place of theirs");
    assert!(denied_args(&NONE, &own).is_empty() && denied_args(&Denied { search: true, ..NONE }, &own).is_empty());
    for t in ["{", r#"{"permissions":{"deny":"x"}}"#, r#"{"permissions":{"deny":[1]}}"#] { put(t); assert!(own_deny(&d).unwrap_err().contains("settings.json"), "{t}: their rules would be lost") }
}

/// Pi has no switch that is Backplane's to give, but every tool goes through Backplane's extension first: run by node itself, with a stand-in for Pi.
#[test] fn pis_tools_the_policy_takes_are_stopped_by_the_extension() {
    let env = |d| providers::driver("pi").unwrap().driver.env(&turn("full-access", d)).into_iter().find(|(k, _)| k == "BACKPLANE_PI_DENIED").map(|(_, v)| v);
    assert_eq!((env(NONE), env(Denied { search: true, fetch: true, ..NONE }), env(Denied { shell: true, ..NONE }), env(ALL)), (None, None, Some("bash".into()), Some("bash,edit,write".into())));
    let Some(node) = crate::agents::proc::find_in(crate::agents::proc::search_dirs(), "node", cfg!(windows)) else { eprintln!("no node on this machine: the extension is not run here"); return };
    let d = dir("pa-pi"); std::fs::write(d.join("pi.mjs"), include_str!("../providers/pi_ext.js")).unwrap();
    std::fs::write(d.join("t.mjs"), r#"
import pi from './pi.mjs';
const run = async (mode, denied, toolName) => {
  process.env.BACKPLANE_PI_MODE = mode; if (denied === null) delete process.env.BACKPLANE_PI_DENIED; else process.env.BACKPLANE_PI_DENIED = denied;
  const on = {}; pi({ registerMcpServer() {}, on: (e, f) => { on[e] = f; } }); let asked = 0;
  const r = await on.tool_call({ toolName, input: {} }, { ui: { confirm: async () => { asked++; return true; } } });
  return (r?.block ? 'blocked' : 'ran') + (asked ? ' asked' : '');
};
const out = [];
for (const mode of ['ask', 'edit', 'allow']) for (const denied of [null, 'bash', 'bash,edit,write']) out.push(`${mode}/${denied}: ` + (await Promise.all(['bash', 'write', 'edit', 'read', 'mcp__backplane__x'].map(t => run(mode, denied, t)))).join(', '));
console.log(out.join('\n'));
"#).unwrap();
    let o = std::process::Command::new(node).arg("t.mjs").current_dir(&*d).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "\
ask/null: ran asked, ran asked, ran asked, ran, ran
ask/bash: blocked, ran asked, ran asked, ran, ran
ask/bash,edit,write: blocked, blocked, blocked, ran, ran
edit/null: ran asked, ran, ran, ran, ran
edit/bash: blocked, ran, ran, ran, ran
edit/bash,edit,write: blocked, blocked, blocked, ran, ran
allow/null: ran, ran, ran, ran, ran
allow/bash: blocked, ran, ran, ran, ran
allow/bash,edit,write: blocked, blocked, blocked, ran, ran", "{}", String::from_utf8_lossy(&o.stderr));
}

/// A turn as a routine's message comes, not through `turn.start`.
async fn go(hub: &Arc<Hub>, ag: &Arc<Agents>, n: usize) {
    let from = len(hub).await; ag.deliver(T1, &format!("m-pa{n}"), "zq go", None, vec![]).await.unwrap();
    let ev = until(hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await; assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}");
}
fn runs(f: PathBuf) -> Vec<String> { std::fs::read_to_string(f).unwrap_or_default().lines().map(str::to_string).collect() }

#[tokio::test(flavor = "multi_thread")] async fn a_codex_turn_starts_under_the_policy_of_the_moment() {
    let sd = dir("pa-cx"); script(&sd, "codex", CODEX_STANDIN);
    let (hub, ag, home, _w) = start("pa-cx", |w| codex_log(w), |_| Cli::standin(&sd)).await;
    go(&hub, &ag, 0).await; set_for_test(&home, &[]); go(&hub, &ag, 1).await; set_for_test(&home, &[ToolsFilesWrite]); go(&hub, &ag, 2).await;
    let v = runs(sd.join("argv.log")); assert_eq!(v.len(), 3, "{v:?}");
    for l in &v[..2] { assert!(!l.contains("read-only"), "nothing is denied: {l}") } assert!(v[2].contains("sandbox_mode=read-only"), "{}", v[2]);
    ag.shutdown();
}

/// Antigravity's process stays between turns: one started before the policy is not used after it.
#[tokio::test(flavor = "multi_thread")] async fn a_kept_antigravity_starts_again_when_the_policy_changes() {
    let (home, work, bin) = (dir("pa-ag-home"), dir("pa-ag-work"), dir("pa-ag-bin")); script(&bin, "sh", "#!/bin/sh\nexec /bin/sh \"$@\"\n");
    script(&home, "test-agy", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$(dirname \"$0\")/argv.log\"\nwhile IFS= read -r l; do [ -z \"$l\" ] && continue\n  printf '{\"event\":\"init\",\"conversation_id\":\"c1\",\"init\":{}}\\n{\"event\":\"result\",\"result\":{\"conversation_id\":\"c1\",\"status\":\"SUCCESS\",\"response\":\"done\"}}\\n'\ndone\n");
    std::fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap(); std::fs::write(home.join(".gemini/antigravity-cli/settings.json"), r#"{"permissions":{"deny":["read_file(/secret)"]}}"#).unwrap();
    std::fs::write(home.join("events.jsonl"), base_log(&work, 1, "").replace("\"provider\":\"claude\"", "\"provider\":\"antigravity\"")).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_host(hub.clone(), Cli::standin(&bin), host::HostInfo { home: home.to_path_buf(), ..Default::default() }).await.unwrap();
    go(&hub, &ag, 0).await; set_for_test(&home, &[]); go(&hub, &ag, 1).await;
    let v = runs(home.join("argv.log")); assert_eq!(v.len(), 1, "kept while nothing is denied: {v:?}"); assert!(!v[0].contains("--settings"));
    set_for_test(&home, &[ToolsShellExec]); for n in 2..4 { go(&hub, &ag, n).await }
    let v = runs(home.join("argv.log")); assert_eq!(v.len(), 2, "one new process, kept from then on: {v:?}"); assert!(v[1].ends_with(r#"--settings {"permissions":{"deny":["read_file(/secret)","command(*)"]}}"#), "{}", v[1]);
    ag.shutdown();
}
