//! The hub's own KiCad IPC transport: what the Bun helper's main.ts and worker.ts did (tools/kipc), inside the hub, so that no
//! Bun or JS process runs under it. It takes the helper's NDJSON objects and answers the same objects, without the pipe:
//!   {"id","sock","type","message","timeout"?,"desc"?} -> {"id","ok":true,"type","message"} | {"id","ok":false,"status"?,"error"}
//!   {"id","op":"close","sock"} drops a socket's connection
//!   {"id","op":"spawn","key","argv","env"?} starts a KiCad server -> {"id","ok":true}, then
//!   {"event":"line","key","text"} and {"event":"exit","key","code","tail"}
//! One task per socket owns its connection: requests go out one at a time in order, a failed one drops the connection and
//! the next dials again, and the token KiCad hands out is kept per socket. The `lib` field is ignored: there is no libnng.
//! NOTHING HERE SENDS A SIGNAL TO ANY PROCESS: a child is only ever `wait`ed for, and `kill_on_drop` stays off. Servers end
//! themselves (`--parent-pid`, `--idle-exit`, `kiapi.backplane.Shutdown`). Unix only, like the hub (the helper also did Windows' paths).
use super::{kserve, nng, proto::{self, Reply, Schema}};
use serde_json::{json, Value};
use std::{collections::{HashMap, VecDeque}, path::Path, process::Stdio, sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex}, time::Duration};
use tokio::{io::{AsyncBufReadExt, AsyncRead, BufReader}, sync::{mpsc, oneshot}};

/// Where answers and events go, as the objects the helper would have written.
pub type Sink = Arc<dyn Fn(Value) + Send + Sync>;
/// What a closed connection's requests hear (replies.ts): they may have reached KiCad, so an error is not a rollback.
pub const CONN_CLOSED: &str = "KiCad IPC connection closed; request outcome unknown";
const READY: &str = "KiCad API server listening at ";
/// The 3D model folder variables a server may need, newest first. The hub sends these and no others (`pcb3d::models::Env::missing_from`).
pub const MODEL_VARS: [&str; 6] = ["KICAD10_3DMODEL_DIR", "KICAD9_3DMODEL_DIR", "KICAD8_3DMODEL_DIR", "KICAD7_3DMODEL_DIR", "KICAD6_3DMODEL_DIR", "KISYS3DMOD"];
/// What a server may be started with: its library, settings, schema and model folders.
pub fn server_var(k: &str) -> bool { matches!(k, "BACKPLANE_KICAD_LIBRARY" | "KICAD_CONFIG_HOME" | "KICAD_API_DESCRIPTOR") || MODEL_VARS.contains(&k) }
const TIMEOUT_MS: u64 = 30000;
/// How long after child exit we keep draining stdout/stderr before emitting `exit` anyway (so a pipe-holding grandchild never stalls readiness invalidation).
pub const PIPE_DRAIN_GRACE: Duration = Duration::from_millis(1500);

// Interpolating a Value into json! serializes it again, including every filled polygon.
fn success(id: Value, ty: &str, message: Value) -> Value {
    let mut reply = json!({"id":id,"ok":true,"type":ty});
    reply["message"] = message;
    reply
}
fn fail(id: Value, error: &str, status: Option<&str>) -> Value { match status { Some(s) => json!({"id":id,"ok":false,"status":s,"error":error}), None => json!({"id":id,"ok":false,"error":error}) } }

struct Job { id: Value, schema: Arc<Schema>, ty: String, message: Value, timeout: u64, deadline: tokio::time::Instant, client: String }
struct Slot { jobs: mpsc::UnboundedSender<Job>, shut: oneshot::Sender<()> }
#[derive(Clone, Copy, Debug)]
struct SpawnState { seq: u64, pid: u32, exited: bool }

/// One hub's transport. `handle` never blocks: the work runs on tasks and answers through the sink. Call it on the runtime.
pub struct Native {
    socks: HashMap<String, Slot>,
    runs: Arc<Mutex<HashMap<String, SpawnState>>>,
    next_seq: u64,
    pipe_drain_grace: Duration,
    desc: String,
    client: String,
    sink: Sink,
}
impl Native {
    /// `desc`: the descriptor set for requests that name none (the helper's --desc).
    pub fn new(desc: &str, sink: Sink) -> Native {
        Native {
            socks: HashMap::new(),
            runs: Arc::new(Mutex::new(HashMap::new())),
            next_seq: 0,
            pipe_drain_grace: PIPE_DRAIN_GRACE,
            desc: desc.into(),
            client: format!("backplane-{}", std::process::id()),
            sink,
        }
    }
    #[cfg(test)]
    pub fn set_pipe_drain_grace(&mut self, grace: Duration) { self.pipe_drain_grace = grace; }
    /// Active PID of the latest spawned server for `key`, or 0 if unspawned or already exited.
    pub fn pid_of(&self, key: &str) -> u32 {
        self.runs.lock().unwrap().get(key).filter(|st| !st.exited).map_or(0, |st| st.pid)
    }
    /// Whether the latest spawned server for `key` is alive (`None` if unknown or still spawning).
    pub fn process_alive(&self, key: &str) -> Option<bool> {
        let st = *self.runs.lock().unwrap().get(key)?;
        if st.exited { return Some(false) }
        if st.pid == 0 { return None }
        Some(crate::plat::proc::alive(st.pid))
    }

    pub fn handle(&mut self, r: Value) {
        let id = r.get("id").cloned().unwrap_or(Value::Null);
        let op = r["op"].as_str().unwrap_or(""); let sock = r["sock"].as_str().unwrap_or("").to_string();
        if op != "spawn" && sock.is_empty() { return (self.sink)(fail(id, "no sock", None)) }
        if op == "close" {
            if let Some(s) = self.socks.remove(&sock) { let _ = s.shut.send(()); } // its task answers what it holds and drops the connection
            return (self.sink)(json!({"id":id,"ok":true}))
        }
        if op == "spawn" { return self.spawn(id, &r) }
        let ty = r["type"].as_str().unwrap_or("").to_string();
        if ty.is_empty() { return (self.sink)(fail(id, "no type", None)) }
        let schema = proto::load(r.get("desc").and_then(Value::as_str).unwrap_or(&self.desc));
        if !schema.knows(&ty) { return (self.sink)(fail(id, proto::NO_SCHEMA, None)) }
        // `client`: the request's actor (the fork's co-editing names undo groups and changes by it); default the hub's own name
        let timeout = r["timeout"].as_u64().unwrap_or(TIMEOUT_MS);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout);
        let job = Job { id, schema, ty, timeout, deadline, message: r.get("message").cloned().unwrap_or(Value::Null), client: r["client"].as_str().unwrap_or("").to_string() };
        let slot = self.socks.entry(sock.clone()).or_insert_with(|| {
            let (jobs, rx) = mpsc::unbounded_channel(); let (shut, down) = oneshot::channel();
            tokio::spawn(worker(sock.clone(), rx, down, self.client.clone(), self.sink.clone()));
            Slot { jobs, shut }
        });
        if let Err(e) = slot.jobs.send(job) {
            self.socks.remove(&sock);
            (self.sink)(fail(e.0.id, CONN_CLOSED, None))
        }
    }

    fn spawn(&mut self, id: Value, r: &Value) {
        let key = r["key"].as_str().unwrap_or("").to_string();
        let argv: Vec<String> = r["argv"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        if key.is_empty() || argv.is_empty() || argv.len() != r["argv"].as_array().map_or(0, Vec::len) { return (self.sink)(fail(id, "spawn needs key and argv", None)) }
        let mut env = vec![];
        match r.get("env") {
            None | Some(Value::Null) => {}
            Some(Value::Object(o)) => for (k, v) in o {
                let Some(v) = v.as_str().filter(|v| server_var(k) && !v.contains('\0')) else { return (self.sink)(fail(id, "invalid KiCad environment", None)) };
                if !v.is_empty() { env.push((k.clone(), v.to_string())) }
            },
            Some(_) => return (self.sink)(fail(id, "invalid KiCad environment", None)),
        }
        let launch_gen = r.get("gen").and_then(Value::as_u64);
        self.next_seq += 1;
        let seq = self.next_seq;
        self.runs.lock().unwrap().insert(key.clone(), SpawnState { seq, pid: 0, exited: false });
        start_server(key, seq, launch_gen, argv, env, self.runs.clone(), self.pipe_drain_grace, self.sink.clone());
        (self.sink)(json!({"id":id,"ok":true}))
    }
}

// One socket ------------------------------------------------------------------------------------------------------------

// Keep the prefix used by ipc::is_timeout_error. Only failures before request() guarantee
// no command reached KiCad. A reply that missed the decode deadline is not a rollback.
fn timed_out(id: Value, ty: &str, timeout: u64, phase: &str, sent_possible: bool) -> Value {
    let outcome = if sent_possible { "request outcome unknown, verify changes before retrying" } else { "request not sent" };
    fail(id, &format!("KiCad did not answer in {} s ({ty} timed out during {phase}, {outcome})", timeout as f64 / 1000.0), None)
}

async fn worker(sock: String, mut rx: mpsc::UnboundedReceiver<Job>, mut down: oneshot::Receiver<()>, client: String, sink: Sink) {
    let (mut conn, mut token) = (None, String::new());
    // Dispatch in arrival order, but expire short requests even while a long one owns
    // the socket. Keep only one timer per socket and never restart the in-flight future.
    let mut queue = std::collections::BTreeMap::<u64, Job>::new();
    let mut expiry = std::collections::BTreeSet::new();
    let mut seq = 0;
    'work: loop {
        let job = match queue.pop_first() {
            Some((key, j)) => {
                expiry.remove(&(j.deadline, key));
                j
            }
            None => tokio::select! { biased; _ = &mut down => break, j = rx.recv() => match j { Some(j) => j, None => break } },
        };
        if tokio::time::Instant::now() >= job.deadline {
            sink(timed_out(job.id, &job.ty, job.timeout, "queue", false));
            continue
        }
        let id = job.id.clone();
        let deadline = job.deadline;
        let active = one(&sock, job, &mut conn, &mut token, &client);
        tokio::pin!(active);
        loop {
            let (wake, key) = expiry.first().copied().unwrap_or((deadline, 0));
            tokio::select! {
                biased;
                _ = &mut down => { sink(fail(id, CONN_CLOSED, None)); break 'work }
                o = &mut active => { sink(o); break }
                _ = tokio::time::sleep_until(wake), if wake < deadline => {
                    expiry.pop_first();
                    if let Some(j) = queue.remove(&key) {
                        sink(timed_out(j.id, &j.ty, j.timeout, "queue", false));
                    }
                }
                Some(j) = rx.recv() => {
                    seq += 1;
                    expiry.insert((j.deadline, seq));
                    queue.insert(seq, j);
                }
            }
        }
    }
    drop(conn); rx.close();
    for j in queue.into_values() { sink(fail(j.id, CONN_CLOSED, None)) }
    while let Ok(j) = rx.try_recv() { sink(fail(j.id, CONN_CLOSED, None)) }
}
/// One request. The codec runs off the runtime's threads: a big board's reply takes a while, and a panic there must answer this request, not lose it.
async fn one(sock: &str, job: Job, conn: &mut Option<nng::Req>, token: &mut String, client: &str) -> Value {
    if kserve::needs_safe_sim(&job.ty, &job.message) {
        // A pooled process can outlive a runtime selection. Ask the peer on this very
        // connection, in the same queue slot and deadline, including after a redial.
        let probe = Job {
            id: job.id.clone(), schema: proto::builtin(), ty: "kiapi.backplane.GetCapabilities".into(),
            message: json!({}), timeout: job.timeout, deadline: job.deadline, client: job.client.clone(),
        };
        let mut reply = exchange(sock, probe, conn, token, client).await;
        // Preserve transport errors so the hub can recognize a failed dial and retry from the probe.
        if reply["ok"] != true { return reply }
        let caps = serde_json::from_value::<Vec<String>>(reply["message"]["capabilities"].take()).unwrap_or_default();
        if reply["type"] != "kiapi.backplane.GetCapabilitiesResponse" || !kserve::safe_sim(&caps) {
            return fail(job.id, kserve::SIM_REQUIREMENT, None)
        }
    }
    exchange(sock, job, conn, token, client).await
}

async fn exchange(sock: &str, job: Job, conn: &mut Option<nng::Req>, token: &mut String, client: &str) -> Value {
    let Job { id, schema, ty, mut message, timeout, deadline, client: actor } = job;
    // "$without": fields of the reply the caller has no use for (never sent to KiCad)
    let without: Vec<String> = message.as_object_mut().and_then(|m| m.remove("$without")).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let (s, t, tok, cl) = (schema.clone(), ty.clone(), token.clone(), if actor.is_empty() { client.to_string() } else { actor });
    let bytes = match tokio::time::timeout_at(deadline, tokio::task::spawn_blocking(move || proto::encode_request(&s, &t, &message, &tok, &cl))).await {
        Ok(Ok(Ok(b))) => b,
        Ok(Ok(Err(e))) => return fail(id, &format!("bad message for {ty}: {e}"), Some("AS_BAD_REQUEST")),
        Ok(Err(e)) => return fail(id, &format!("bad message for {ty}: {e}"), Some("AS_BAD_REQUEST")),
        Err(_) => return timed_out(id, &ty, timeout, "encode", false),
    };
    if tokio::time::Instant::now() >= deadline {
        return timed_out(id, &ty, timeout, "encode", false)
    }
    if conn.is_none() {
        match tokio::time::timeout_at(deadline, nng::Req::dial(sock)).await {
            Ok(Ok(c)) => *conn = Some(c),
            Ok(Err(e)) => return fail(id, &e, None),
            Err(_) => return timed_out(id, &ty, timeout, "dial", false),
        }
    }
    // timeout_at can poll a ready future even after the deadline. Do not start a
    // write if the handshake consumed the remaining budget.
    if tokio::time::Instant::now() >= deadline {
        return timed_out(id, &ty, timeout, "dial", false)
    }
    let Some(c) = conn else { return fail(id, CONN_CLOSED, None) };
    let reply = match tokio::time::timeout_at(deadline, c.request(&bytes)).await {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => { *conn = None; return fail(id, &e, None) }
        Err(_) => { *conn = None; return timed_out(id, &ty, timeout, "exchange", true) }
    };
    match tokio::time::timeout_at(deadline, tokio::task::spawn_blocking(move || proto::decode_response_without(&schema, &reply, without))).await {
        Ok(Ok(Ok(rep))) => {
            if !rep.token().is_empty() { *token = rep.token().to_string() }
            match rep { Reply::Ok { ty, message, .. } => success(id, &ty, message), Reply::Err { status, error, .. } => fail(id, &error, Some(&status)) }
        }
        Ok(Ok(Err(e))) => fail(id, &format!("bad reply: {e}"), None),
        Ok(Err(e)) => fail(id, &format!("bad reply: {e}"), None),
        Err(_) => timed_out(id, &ty, timeout, "decode reply", true),
    }
}

// Starting a server -----------------------------------------------------------------------------------------------------

/// KiCad may choose api-<pid>.sock when the requested path is occupied. Each socket with what tells it from one bound before.
#[cfg(unix)]
pub fn sockets_at(requested: &str) -> HashMap<String, String> {
    use crate::plat::fs::{FileTypeExt, MetadataExt};
    let mut out = HashMap::new();
    let at = Path::new(requested); let (Some(dir), Some(base)) = (at.parent(), at.file_name()) else { return out };
    let Ok(rd) = std::fs::read_dir(dir) else { return out }; // no socket directory yet
    for e in rd.flatten() {
        let name = e.file_name(); let n = name.to_string_lossy();
        let fallback = n.strip_prefix("api-").and_then(|r| r.strip_suffix(".sock")).is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit()));
        if name != base && !fallback { continue }
        let p = e.path();
        if let Ok(st) = std::fs::metadata(&p) { // the server can replace a stale socket during this scan
            if st.file_type().is_socket() { let born = st.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(st.ctime_nsec() as u128); out.insert(p.to_string_lossy().to_string(), format!("{}:{}:{born}", st.dev(), st.ino())); }
        }
    }
    out
}
/// Windows: nng's sockets are named pipes (`\\.\pipe\<path>`), listed in the pipe namespace; a pipe has no birth stamp, so its name is what tells it.
#[cfg(windows)]
pub fn sockets_at(requested: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let at = Path::new(requested); let (Some(dir), Some(base)) = (at.parent(), at.file_name()) else { return out };
    let Ok(rd) = std::fs::read_dir(r"\\.\pipe\") else { return out };
    for e in rd.flatten() {
        let full = e.file_name().to_string_lossy().into_owned(); let p = Path::new(&full);
        if p.parent() != Some(dir) { continue }
        let Some(n) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        let fallback = n.strip_prefix("api-").and_then(|r| r.strip_suffix(".sock")).is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit()));
        if n != base.to_string_lossy() && !fallback { continue }
        out.insert(full.clone(), full);
    }
    out
}
fn socket_arg(argv: &[String]) -> String { argv.iter().position(|a| a == "--socket").and_then(|i| argv.get(i + 1)).cloned().unwrap_or_default() }

struct Run { key: String, launch_gen: Option<u64>, said: AtomicBool, exited: AtomicBool, done: AtomicBool, tail: Mutex<VecDeque<String>>, sink: Sink }
impl Run {
    fn keep(&self, l: &str) { let mut t = self.tail.lock().unwrap(); t.push_back(l.to_string()); if t.len() > 12 { t.pop_front(); } }
    fn line(&self, text: String) {
        let mut o = json!({"event":"line","key":self.key,"text":text});
        if let Some(g) = self.launch_gen { o["gen"] = json!(g); }
        (self.sink)(o)
    }
    fn end(&self, code: i32, extra: Option<String>) {
        if self.done.swap(true, Ordering::SeqCst) { return }
        let t: Vec<String> = extra.into_iter().chain(self.tail.lock().unwrap().iter().cloned()).collect();
        let t = t.join("\n"); let n = t.chars().count();
        let mut o = json!({"event":"exit","key":self.key,"code":code,"tail":t.chars().skip(n.saturating_sub(400)).collect::<String>()});
        if let Some(g) = self.launch_gen { o["gen"] = json!(g); }
        (self.sink)(o)
    }
    fn out_line(&self, l: String) { // the ready line counts once, whoever saw it first
        self.keep(&l);
        if l.starts_with(READY) && self.said.swap(true, Ordering::SeqCst) { return }
        self.line(l)
    }
}
/// Lines of a pipe to its end. KiCad's output need not be UTF-8, and the pipe must be drained whatever it holds.
async fn lines<R: AsyncRead + Unpin>(r: R, mut each: impl FnMut(String)) {
    let (mut b, mut v) = (BufReader::new(r), Vec::new());
    loop {
        v.clear();
        match b.read_until(b'\n', &mut v).await { Ok(0) | Err(_) => return, Ok(_) => {} }
        if v.last() == Some(&b'\n') { v.pop(); } if v.last() == Some(&b'\r') { v.pop(); }
        each(String::from_utf8_lossy(&v).into_owned());
    }
}
fn start_server(
    key: String,
    seq: u64,
    launch_gen: Option<u64>,
    argv: Vec<String>,
    env: Vec<(String, String)>,
    runs: Arc<Mutex<HashMap<String, SpawnState>>>,
    pipe_drain_grace: Duration,
    sink: Sink,
) {
    let at = socket_arg(&argv); let before = sockets_at(&at);
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, &argv[0]);
    c.args(&argv[1..]).envs(env).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).current_dir("/").kill_on_drop(false);
    let run = Arc::new(Run { key, launch_gen, said: AtomicBool::new(false), exited: AtomicBool::new(false), done: AtomicBool::new(false), tail: Mutex::new(VecDeque::new()), sink });
    tokio::spawn(async move {
        // "Text file busy": a program written a moment ago is still open for writing in a child another thread just forked (the child holds the descriptor until its own exec);
        // it passes in a few milliseconds, as for the accounts' CLI (accounts_io)
        let mut tries = 0;
        let mut child = loop {
            match c.spawn() {
                Ok(c) => break c,
                Err(e) if e.raw_os_error() == Some(crate::plat::errno::ETXTBSY) && tries < 40 => { tries += 1; tokio::time::sleep(Duration::from_millis(25)).await }
                Err(e) => {
                    run.exited.store(true, Ordering::SeqCst);
                    if let Some(st) = runs.lock().unwrap().get_mut(&run.key).filter(|st| st.seq == seq) { st.exited = true; }
                    return run.end(127, Some(e.to_string()));
                }
            }
        };
        let pid = child.id().unwrap_or(0);
        if let Some(st) = runs.lock().unwrap().get_mut(&run.key).filter(|st| st.seq == seq) { st.pid = pid; }
        let (out, err) = (child.stdout.take(), child.stderr.take());
        if !at.is_empty() { // KiCad buffers stdout on a pipe: report its freshly bound socket; the hub still requires Ping and a matching GetVersion
            let run = run.clone();
            tokio::spawn(async move {
                while !run.done.load(Ordering::SeqCst) && !run.exited.load(Ordering::SeqCst) && !run.said.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    if run.exited.load(Ordering::SeqCst) { return }
                    if let Some((path, _)) = sockets_at(&at).into_iter().find(|(p, i)| before.get(p) != Some(i)) {
                        if !run.done.load(Ordering::SeqCst) && !run.exited.load(Ordering::SeqCst) && !run.said.swap(true, Ordering::SeqCst) { run.line(format!("{READY}{path}")) }
                        return
                    }
                }
            });
        }
        let (a, b) = (run.clone(), run.clone());
        let mut so = tokio::spawn(async move { if let Some(o) = out { lines(o, |l| a.out_line(l)).await } });
        let mut se = tokio::spawn(async move { if let Some(e) = err { lines(e, |l| b.keep(&l)).await } });
        let code = child.wait().await.map(|s| s.code().unwrap_or(128)).unwrap_or(1); // no code: a signal ended it, and not one of ours
        run.exited.store(true, Ordering::SeqCst);
        if let Some(st) = runs.lock().unwrap().get_mut(&run.key).filter(|st| st.seq == seq) { st.exited = true; }
        let drain = async { let _ = (&mut so).await; let _ = (&mut se).await; };
        if tokio::time::timeout(pipe_drain_grace, drain).await.is_err() {
            so.abort();
            se.abort();
        }
        run.end(code, None);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::nng::tests as stand_in;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

    #[test]
    fn kicad_reply_moves_the_decoded_list() {
        let message = json!({"items":[{"points":[1,2,3]}]});
        let items = message["items"].as_array().unwrap().as_ptr();
        let result = success(json!(2), "response", message);
        assert_eq!(result, json!({"id":2,"ok":true,"type":"response","message":{"items":[{"points":[1,2,3]}]}}));
        assert_eq!(result["message"]["items"].as_array().unwrap().as_ptr(), items);
    }

    fn native(desc: &str) -> (Native, UnboundedReceiver<Value>) { let (t, r) = unbounded_channel(); (Native::new(desc, Arc::new(move |v| { let _ = t.send(v); })), r) }
    async fn next(r: &mut UnboundedReceiver<Value>) -> Value { tokio::time::timeout(Duration::from_secs(60), r.recv()).await.expect("an answer in time").unwrap() }
    fn hex_of(s: &str) -> Vec<u8> { (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect() }
    /// The real server's answer to GetVersion (read off the wire, bp.4) under the token "tk".
    fn version_reply() -> Vec<u8> { hex_of("0a040a02746b120208011a5c0a3c747970652e676f6f676c65617069732e636f6d2f6b696170692e636f6d6d6f6e2e636f6d6d616e64732e47657456657273696f6e526573706f6e7365121c0a1a080a1063221431302e39392e302d756e6b6e6f776e2d62702e34") }

    #[tokio::test]
    async fn simulation_checks_the_live_peer_before_each_dispatch() {
        use prost::Message;
        use prost_reflect::prost_types::{DescriptorProto, FileDescriptorProto, FileDescriptorSet};
        let desc = FileDescriptorSet { file: vec![FileDescriptorProto {
            name: Some("sim.proto".into()), package: Some("kiapi.backplane.sim".into()),
            message_type: vec![DescriptorProto { name: Some("RunSimulation".into()), ..Default::default() }],
            ..Default::default()
        }] };
        let schema = Arc::new(proto::from_bytes(&desc.encode_to_vec()).unwrap());
        let ibis_requests = [
            ("kiapi.backplane.sim.GetSimulationModels", None),
            ("kiapi.backplane.sim.GetSimulationNetlist", None),
            ("kiapi.schematic.jobs.RunSchematicJobExportNetlist", Some(5)),
            ("kiapi.schematic.jobs.RunSchematicJobExportNetlist", Some(6)),
        ];
        let (sock, listener, _dir) = stand_in::sock("sim");
        let srv = tokio::spawn(async move {
            let (mut stream, _) = stand_in::accept(&listener).await;
            for (expected, response) in [
                ("GetCapabilities", proto::capabilities_reply(&["sim-run", "sim-safe-deck"])),
                ("RunSimulation", version_reply()),
                ("GetCapabilities", proto::capabilities_reply(&["sim-run"])),
                ("GetCapabilities", version_reply()),
            ] {
                let (id, bytes) = stand_in::read_req(&mut stream).await.unwrap();
                assert!(bytes.ends_with(expected.as_bytes()), "{expected}");
                stand_in::write_rep(&mut stream, id, &response).await;
            }
            for _ in ibis_requests {
                let (id, bytes) = stand_in::read_req(&mut stream).await.unwrap();
                assert!(bytes.ends_with(b"GetCapabilities"));
                stand_in::write_rep(&mut stream, id, &proto::capabilities_reply(&["sim-run"])).await;
            }
            assert!(stand_in::read_req(&mut stream).await.is_none());
        });
        let (mut conn, mut token) = (None, String::new());
        for allowed in [true, false, false] {
            let job = Job { id: json!(1), schema: schema.clone(), ty: "kiapi.backplane.sim.RunSimulation".into(),
                timeout: 5000, deadline: tokio::time::Instant::now() + Duration::from_secs(5), message: json!({}), client: String::new() };
            let reply = one(&sock, job, &mut conn, &mut token, "test").await;
            assert_eq!(reply["ok"], allowed, "{reply}");
            if !allowed { assert_eq!(reply["error"], kserve::SIM_REQUIREMENT) }
        }
        for (ty, format) in ibis_requests {
            let message = format.map_or_else(|| json!({}), |f| json!({"format":f}));
            let job = Job { id: json!(1), schema: schema.clone(), ty: ty.into(),
                timeout: 5000, deadline: tokio::time::Instant::now() + Duration::from_secs(5), message, client: String::new() };
            let reply = one(&sock, job, &mut conn, &mut token, "test").await;
            assert_eq!(reply["error"], kserve::SIM_REQUIREMENT, "{ty}");
        }
        drop(conn);
        srv.await.unwrap();
    }

    #[tokio::test]
    async fn simulator_ui_commands_stop_at_a_missing_capability_or_failed_probe() {
        let (sock, listener, _dir) = stand_in::sock("sim-ui");
        let srv = tokio::spawn(async move {
            let (mut stream, _) = stand_in::accept(&listener).await;
            for attempt in 0..3 {
                let (id, bytes) = stand_in::read_req(&mut stream).await.unwrap();
                assert!(bytes.ends_with(b"GetCapabilities"));
                if attempt == 2 { return } // disconnect before answering
                stand_in::write_rep(&mut stream, id, &proto::capabilities_reply(&["sim-run", "sim-frame"])).await;
            }
        });
        let (mut n, mut replies) = native("");
        for (ty, msg) in [
            ("kiapi.backplane.embed.ShowFrame", json!({"kind": "FK_SIMULATOR"})),
            ("kiapi.common.commands.RunAction", json!({"action": "eeschema.Simulation.runSimulation"})),
        ] {
            n.handle(json!({"id":1, "sock":sock, "type":ty, "message":msg}));
            assert_eq!(next(&mut replies).await, fail(json!(1), kserve::SIM_REQUIREMENT, None));
        }
        n.handle(json!({"id":2, "sock":sock, "type":"kiapi.backplane.embed.ShowFrame", "message":{"kind":8}}));
        let reply = next(&mut replies).await;
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["error"], nng::CLOSED);
        srv.await.unwrap();
    }

    #[tokio::test] async fn request_and_token_through_a_stand_in() {
        let (path, l, _d) = stand_in::sock("native");
        let srv = tokio::spawn(async move {
            let (mut s, _) = stand_in::accept(&l).await;
            let (id, first) = stand_in::read_req(&mut s).await.unwrap(); stand_in::write_rep(&mut s, id, &version_reply()).await;
            let (id, second) = stand_in::read_req(&mut s).await.unwrap(); stand_in::write_rep(&mut s, id, &version_reply()).await;
            (first, second)
        });
        let (mut n, mut r) = native("");
        n.handle(json!({"id":1,"sock":path,"type":"kiapi.common.commands.GetVersion","message":{}}));
        let o = next(&mut r).await;
        assert_eq!(o, json!({"id":1,"ok":true,"type":"kiapi.common.commands.GetVersionResponse","message":{"version":{"major":10,"minor":99,"full_version":"10.99.0-unknown-bp.4"}}}));
        n.handle(json!({"id":"two","sock":path,"type":"kiapi.common.commands.GetVersion"}));
        assert_eq!(next(&mut r).await["id"], json!("two"));
        let (first, second) = srv.await.unwrap();
        assert!(!first.windows(2).any(|w| w == b"tk"), "no token before KiCad gave one"); assert!(second.windows(2).any(|w| w == b"tk"), "the token goes back");
    }
    #[tokio::test] async fn a_timeout_drops_the_connection_and_the_next_dials_again() {
        let (path, l, _d) = stand_in::sock("late");
        let srv = tokio::spawn(async move {
            let (mut s, _) = stand_in::accept(&l).await; let _ = stand_in::read_req(&mut s).await; // no answer; the client hangs up
            let (mut s2, _) = stand_in::accept(&l).await; let (id, _) = stand_in::read_req(&mut s2).await.unwrap(); stand_in::write_rep(&mut s2, id, &version_reply()).await; drop(s);
        });
        let (mut n, mut r) = native("");
        n.handle(json!({"id":1,"sock":path,"type":"kiapi.common.commands.Ping","timeout":200})); assert_eq!(next(&mut r).await, json!({"id":1,"ok":false,"error":"KiCad did not answer in 0.2 s (kiapi.common.commands.Ping timed out during exchange, request outcome unknown, verify changes before retrying)"}));
        n.handle(json!({"id":2,"sock":path,"type":"kiapi.common.commands.GetVersion"})); assert_eq!(next(&mut r).await["ok"], json!(true));
        srv.await.unwrap();
    }
    /// A variable that is not on the list refuses the start, and the refusal is answered.
    #[tokio::test] async fn a_start_with_an_unknown_variable_is_refused() {
        for k in ["PATH", "LD_PRELOAD", "KICAD10_SYMBOL_DIR", "KICAD11_3DMODEL_DIR"] { assert!(!server_var(k), "{k}") }
        let (mut n, mut r) = native("");
        n.handle(json!({"id":1,"op":"spawn","key":"p","argv":["/nowhere"],"env":{"LD_PRELOAD":"/x"}}));
        assert_eq!(next(&mut r).await, json!({"id":1,"ok":false,"error":"invalid KiCad environment"}));
    }
    #[tokio::test] async fn close_answers_what_it_holds() {
        let (path, l, _d) = stand_in::sock("close");
        tokio::spawn(async move { let (mut s, _) = stand_in::accept(&l).await; let _ = stand_in::read_req(&mut s).await; std::future::pending::<()>().await; });
        let (mut n, mut r) = native("");
        for id in 1..=2 { n.handle(json!({"id":id,"sock":path,"type":"kiapi.common.commands.Ping"})) }
        tokio::time::sleep(Duration::from_millis(100)).await;
        n.handle(json!({"id":3,"op":"close","sock":path}));
        let mut got: Vec<Value> = vec![next(&mut r).await, next(&mut r).await, next(&mut r).await]; got.sort_by_key(|o| o["id"].as_i64());
        assert_eq!(got, vec![json!({"id":1,"ok":false,"error":CONN_CLOSED}), json!({"id":2,"ok":false,"error":CONN_CLOSED}), json!({"id":3,"ok":true})]);
    }
    #[cfg(unix)]
    fn script(d: &str, body: &str) -> String { let p = format!("{d}/fake"); crate::plat::tmp::exe(&p, format!("#!/bin/sh\n{body}\n")); p }
    #[cfg(unix)]
    fn tmp(name: &str) -> crate::plat::tmp::TempStr { crate::plat::tmp::short_dir_str(&format!("kipc-{name}")) }

    #[cfg(unix)]
    #[tokio::test] async fn exit_is_reported_even_when_a_grandchild_keeps_pipes_open() {
        let d = tmp("pipe-leak");
        let pidf = format!("{d}/grand.pid");
        let f = script(&d, &format!("sleep 30 &\npid=$!\necho $pid > '{pidf}'\necho hi\nexit 0"));
        let (mut n, mut r) = native("");
        n.set_pipe_drain_grace(Duration::from_millis(200));
        n.handle(json!({"id":1,"op":"spawn","key":"p","argv":[f]}));
        assert_eq!(next(&mut r).await, json!({"id":1,"ok":true}));
        let mut exit_ev = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(o)) = tokio::time::timeout(Duration::from_secs(3), r.recv()).await {
                if o["event"] == "exit" { exit_ev = Some(o); break }
            } else {
                break
            }
        }
        let exit_ev = exit_ev.expect("exit event must arrive even when grandchild holds pipes open");
        assert_eq!(exit_ev["code"], json!(0));
        assert_eq!(n.process_alive("p"), Some(false));
        if let Ok(s) = std::fs::read_to_string(&pidf) {
            if let Ok(gpid) = s.trim().parse::<u32>() {
                crate::plat::proc::kill(gpid, crate::plat::proc::KILL);
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test] async fn queued_request_past_deadline_is_not_sent_to_kicad() {
        let (path, l, _d) = stand_in::sock("kipc-deadline");
        let desc = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|d| d.join("test/fixtures/kipc/api.desc").is_file())
            .unwrap()
            .join("test/fixtures/kipc/api.desc")
            .to_string_lossy()
            .into_owned();
        let (release, held) = oneshot::channel();
        let srv = tokio::spawn(async move {
            let (mut s, _) = stand_in::accept(&l).await;
            let (id, _) = stand_in::read_req(&mut s).await.unwrap();
            // Do not release request 1 until the caller has heard about the expired edit.
            held.await.unwrap();
            stand_in::write_rep(&mut s, id, &version_reply()).await;
            for expected in ["GetVersion", "Ping"] {
                let (id, bytes) = stand_in::read_req(&mut s).await.unwrap();
                assert!(bytes.windows(expected.len()).any(|w| w == expected.as_bytes()));
                stand_in::write_rep(&mut s, id, &version_reply()).await;
            }
            assert!(stand_in::read_req(&mut s).await.is_none(), "unexpected extra request");
        });
        let (mut n, mut r) = native("");
        n.handle(json!({"id":1,"sock":path,"type":"kiapi.common.commands.Ping","timeout":2000}));
        n.handle(json!({"id":3,"sock":path,"type":"kiapi.common.commands.GetVersion"}));
        n.handle(json!({"id":2,"sock":path,"desc":desc,"type":"kiapi.common.commands.BeginCommit","message":{},"timeout":120}));
        n.handle(json!({"id":4,"sock":path,"type":"kiapi.common.commands.Ping"}));
        let expired = next(&mut r).await;
        assert_eq!(expired, json!({"id":2,"ok":false,"error":"KiCad did not answer in 0.12 s (kiapi.common.commands.BeginCommit timed out during queue, request not sent)"}));
        release.send(()).unwrap();
        for id in [1, 3, 4] {
            let reply = next(&mut r).await;
            assert_eq!(reply["id"], id);
            assert_eq!(reply["ok"], true);
        }
        n.handle(json!({"id":5,"op":"close","sock":path}));
        assert_eq!(next(&mut r).await["id"], 5);
        tokio::time::timeout(Duration::from_secs(5), srv).await.unwrap().unwrap();
    }
}
