//! A whole turn inside the sandbox, through the hub's own spawn path: a stand-in agent (never a model) is started by `turn.start`
//! with the sandbox on, and from inside it writes its workspace, tries to write outside, uses temp and git, and calls the hub's MCP
//! endpoint with the URL and key the hub gave it. Its reply still reaches the thread over the pipes. One test, in order: the
//! machine's capabilities are one process-wide fact (probe::set), and the last step takes them away to see Strict refuse to start.
use super::*;
use crate::agents::sandbox::{self, live_tests, policy, probe, Caps, Mechanism};
use serde_json::json;

/// This test's own thread: what a thread's agent was started with is kept by thread id for the whole process (one hub in a real
/// one), and the other tests here share the fixture's id.
const TH: &str = "t1700009001-sbx";

/// Run first by the stand-in on a real turn: what the sandbox let it do, one line each, in a file in its workspace.
const PRELUDE: &str = r#"
sbx_report() {
  D=$(dirname "$0")
  echo "sandbox=${BACKPLANE_SANDBOX:-none}"
  if echo x > "$PWD/made-by-agent" 2>/dev/null; then echo workspace=ok; else echo workspace=refused; fi
  if echo x > "$D/escape" 2>/dev/null; then echo outside=ok; else echo outside=refused; fi
  # its own temporary folder (TMPDIR). A Mac's mktemp with no name goes to the user's folder whatever TMPDIR says: this fixture's home is in that
  # folder, so it is not opened here (live_tests checks the bare mktemp, with a home outside it)
  if t=$(mktemp "${TMPDIR:-/tmp}/sbx.XXXXXX" 2>/dev/null) && echo x > "$t"; then echo temp=ok; else echo temp=refused; fi
  if gerr=$(HOME="$SBX_USER_HOME" git init -q "$PWD/repo" 2>&1 && HOME="$SBX_USER_HOME" git -C "$PWD/repo" -c user.name=Alex -c user.email=person@example.com commit -q --allow-empty -m one 2>&1); then echo git=ok; else echo "git=failed $(echo "$gerr" | head -c 300 | tr '\n' ' ')"; fi
  # the endpoint is in the turn's Codex profile (`-p bp-...`: $CODEX_HOME, or the hub's run folder for a stand-in), never on the command line
  url=; prof=; prev=; for a in "$@"; do [ "$prev" = -p ] && prof=$a; prev=$a; done
  if [ -n "$prof" ]; then for f in "${CODEX_HOME:-/nonexistent}/$prof.config.toml" "$SBX_HUB_HOME/secrets/run/$prof.config.toml"; do
    [ -r "$f" ] && url=$(sed -n 's/^mcp_servers\.backplane\.url = "\(.*\)"$/\1/p' "$f") && [ -n "$url" ] && break; done; fi
  if [ -z "$url" ]; then echo mcp=nourl; elif ! command -v bash > /dev/null 2>&1; then echo mcp=nobash; else
    hp=${url#http://}; path=/${hp#*/}; hp=${hp%%/*}
    ans=$(bash "$D/mcp-call.sh" "${hp#*:}" "$path" "$BACKPLANE_MCP_BEARER_TOKEN" 2>&1)
    case "$ans" in *'"tools"'*) echo mcp=ok;; *) echo "mcp=failed $(echo "$ans" | head -c 300 | tr '\n' ' ')";; esac
    # the parts server, by its own line in the profile: a call of one of its tools, and the service's own address tried directly
    hp=$(sed -n 's/^mcp_servers\.pcbparts\.url = "\(.*\)"$/\1/p' "$f"); hp=${hp#http://}; path=/${hp#*/}; hp=${hp%%/*}
    ans=$(bash "$D/mcp-call.sh" "${hp#*:}" "$path" "$BACKPLANE_MCP_BEARER_TOKEN" '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"jlc_search","arguments":{"q":"from-inside"}}}' 2>&1)
    case "$ans" in *from-inside*) echo parts=answered;; *"network is turned off"*) echo parts=refused;; *) echo "parts=failed $(echo "$ans" | head -c 300 | tr '\n' ' ')";; esac
    if bash -c "exec 3<>/dev/tcp/127.0.0.1/$SBX_SERVICE_PORT" 2>/dev/null; then echo service=open; else echo service=closed; fi
  fi
}
case " $* " in *" --version "*|*" --ephemeral "*) ;; *) sbx_report "$@" > "$PWD/sbx-report.txt" 2>&1;; esac
"#;
/// One JSON-RPC call to the thread's MCP endpoint over a plain socket (bash's /dev/tcp is a real connect(2)): `tools/list`.
const MCP_CALL: &str = r#"
exec 3<>"/dev/tcp/127.0.0.1/$1" || { echo "no connection to 127.0.0.1:$1"; exit 1; }
body=${4:-'{"jsonrpc":"2.0","id":1,"method":"tools/list"}'}
printf 'POST %s HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer %s\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: %s\r\nConnection: close\r\n\r\n%s' "$2" "$3" "${#body}" "$body" >&3
len=0
while IFS= read -r -t 10 l <&3; do l=${l%$'\r'}; [ -z "$l" ] && break; echo "$l"; case "$l" in [Cc]ontent-[Ll]ength:*) len=${l#*: };; esac; done
if [ "$len" -gt 0 ]; then b=$(head -c "$len" <&3); else IFS= read -r -t 3 b <&3; fi   # (macOS has bash 3.2: no read -N)
printf '%s\n' "$b"
"#;

/// `sandbox.thread`, as a client asks it (the handler is registered by the settings module in a whole hub; here it is called itself).
async fn badge(hub: &Arc<Hub>, ag: &Arc<Agents>) -> Value { use crate::api::RpcHandler; sandbox::rpc::SandboxRpc { agents: ag.clone() }.call(hub, &caller(), &json!(7), "sandbox.thread", &json!({"thread":TH})).await.remove(0) }
async fn set(hub: &Arc<Hub>, key: &str, value: &str) { hub.commit_many(&[json!({"$":"SettingSet","key":key,"value":value,"at":1700000100})]).await.unwrap(); }
fn report(work: &Path) -> String { std::fs::read_to_string(work.join("sbx-report.txt")).unwrap_or_default() }

#[tokio::test(flavor = "multi_thread")] async fn a_stand_in_agents_turn_runs_inside_the_sandbox_with_its_tools() {
    let real = tokio::task::spawn_blocking(|| probe::probe_with(Some(live_tests::helper()))).await.unwrap();
    if real.mechanism() == Mechanism::None {
        assert!(std::env::var("BACKPLANE_SANDBOX_REQUIRE").is_err(), "this machine was to have a sandbox: {real:?}");
        eprintln!("no sandbox mechanism on this machine: the in-sandbox turn is not run here"); return
    }
    probe::set(real.clone());
    let mut sd = dir("sbx-e2e-bin");
    let uh = dir("sbx-e2e-user");
    std::fs::write(uh.join(".gitconfig"), "[core]\n\tautocrlf = false\n").unwrap();
    let home = dir("sbx-e2e-home"); let work = dir("sbx-e2e-work");
    let q = |p: &Path| p.display().to_string().replace('\'', "'\\''");
    let service = super::parts::Service::start(super::parts::How::Json).await;
    let prelude = format!("\nSBX_SERVICE_PORT={}\nSBX_USER_HOME='{}'\nSBX_HUB_HOME='{}'\n{PRELUDE}", service.port, q(&uh.to_path_buf()), q(&home.to_path_buf()));
    script(&sd, "codex", &CODEX_STANDIN.replacen('\n', &prelude, 1)); script(&sd, "mcp-call.sh", MCP_CALL);
    std::fs::write(home.join("events.jsonl"), codex_log(&work).replace(T1, TH)).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_host(hub.clone(), Cli::standin(&sd), host::HostInfo { home: home.to_path_buf(), user_home: uh.to_string_lossy().into_owned(), ..Default::default() }).await.unwrap();
    *super::parts::parts(&ag).to.lock().unwrap() = format!("http://127.0.0.1:{}/mcp", service.port);
    let work_dir = work.to_path_buf(); sd.keep(home); sd.keep(work); sd.keep(uh);

    for (profile, net) in [("workspace", "on"), ("strict", "off")] {
        let _ = std::fs::remove_file(work_dir.join("sbx-report.txt")); let _ = std::fs::remove_file(sd.join("escape"));
        set(&hub, policy::PROFILE, profile).await; set(&hub, policy::NET, net).await;
        let st = sandbox::status(&policy::resolve(&|k| if k == policy::PROFILE { profile.to_string() } else if k == policy::NET { net.to_string() } else { String::new() }, "", Path::new("/home/user")), &real);
        if st.state == sandbox::State::Blocked { eprintln!("{profile}/{net}: this machine cannot keep it ({:?}); the refusal is checked below", st.gaps); continue }
        let from = len(&hub).await;
        assert_eq!(rpc(&hub, "turn.start", json!({"thread":TH,"text":format!("hello {profile}")})).await["ok"], true);
        let ev = until(&hub, from, 40, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
        let r = report(&work_dir);
        assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().is_some_and(|t| t.starts_with(&format!("re: hello {profile}")))), "[{profile}] the reply came back over the pipes\n{r}\n{ev:?}");
        assert!(r.contains(&format!("sandbox={profile}:{}", real.mechanism().id())), "[{profile}] the agent was told its sandbox\n{r}");
        for want in ["workspace=ok", "outside=refused", "temp=ok", "git=ok"] { assert!(r.contains(want), "[{profile}] {want}\n{r}") }
        assert!(!sd.join("escape").exists() && work_dir.join("made-by-agent").exists(), "[{profile}] the files say the same");
        // the hub's own tools: over loopback with the network on; with it off, by Landlock's rule or the bridge into the namespace
        if !r.contains("mcp=nobash") { assert!(r.contains("mcp=ok"), "[{profile}, network {net}] the agent's MCP call answered\n{r}") }
        // the parts service: a call is passed on for a thread that has the network, and is no way out for one that has not
        if !r.contains("mcp=nobash") {
            let n = service.count("tools/call");
            if net == "on" { assert!(r.contains("parts=answered") && r.contains("service=open"), "{r}"); assert_eq!(n, 1) }
            else { assert!(r.contains("parts=refused") && r.contains("service=closed"), "{r}"); assert_eq!(n, 1, "nothing went out for the thread without network") }
        }
        // what the thread's badge says is what the agent really got
        let v = badge(&hub, &ag).await;
        assert_eq!(v["ok"], true, "{v}"); assert_eq!(v["profile"], profile); assert_eq!(v["mechanism"], real.mechanism().id());
        assert!(v["writable"].as_array().is_some_and(|w| !w.is_empty()), "{v}");
        // and a helper the hub runs for the thread is held by the same sandbox
        crate::agents::tests::neutron::a_worker_keeps_the_sandbox(&ag, TH, &work_dir, &sd, profile).await;
    }

    // a machine that lost its sandbox: Strict starts nothing and says why; Workspace runs, and the badge never says "sandboxed"
    probe::set(Caps { os: "linux".into(), bwrap_error: "bwrap is not installed".into(), landlock_error: "the kernel has no Landlock".into(), ..Caps::default() });
    set(&hub, policy::PROFILE, "strict").await; set(&hub, policy::NET, "on").await;
    let spawned = ag.stats.procs_spawned.load(Relaxed); let _ = std::fs::remove_file(work_dir.join("sbx-report.txt"));
    let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":TH,"text":"never started"})).await;
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| e.to_string().contains("Strict sandbox cannot be enforced"))).await;
    assert!(ev.iter().any(|e| e.to_string().contains("Strict sandbox cannot be enforced")), "the thread is told why nothing started\n{ev:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), spawned, "no process was started"); assert!(report(&work_dir).is_empty());
    let v = badge(&hub, &ag).await; assert_eq!((v["state"].as_str(), v["icon"].as_str()), (Some("blocked"), Some("shield-x")), "{v}");
    set(&hub, policy::PROFILE, "workspace").await;
    let v = badge(&hub, &ag).await;
    assert_eq!((v["state"].as_str(), v["icon"].as_str()), (Some("degraded"), Some("shield-off")), "{v}"); assert!(v["headline"].as_str().unwrap().starts_with("Not sandboxed"), "{v}");
    probe::set(real); ag.shutdown();
}
