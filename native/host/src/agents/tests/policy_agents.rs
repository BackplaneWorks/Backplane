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
    let of = |runtime: &str, session: &str, denied| { let a = codex::ArgsIn { model: "", session, runtime, effort: "", think: false, images: &[], mcp_url: "http://m", pcbparts: "", prompt: "", extra: &[], denied };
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
