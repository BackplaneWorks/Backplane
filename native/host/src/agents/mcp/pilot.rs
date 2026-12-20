//! One sealed worker per evaluation. Treat every frame as untrusted, even
//! after the worker has installed its kernel restrictions.
use super::{fail, gate::Caller, Agents};
use serde_json::{json, Value};
use tokio::net::TcpStream;

pub(crate) const SETTING: &str = "harness.code_run";
pub(crate) const SUPPORTED: bool = cfg!(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
));
pub(super) async fn enabled(ag: &Agents) -> bool {
    ag.hub.setting(SETTING).await.as_deref() == Some("on")
}

pub(super) fn definition() -> Value {
    json!({
        "name":"code_run",
        "description":"Read-only Linux QuickJS pilot. Supply an async function body. Use await callTool(name,args) for local files_list({path}) → {entries}, files_read({path}) → {text} (whole public text up to 64 KiB), thread_list({}) → {threads}, thread_read({threadId,limit?}) → {status,entries}. Return a small JSON value. No external calls or writes. 64 calls, 5 seconds. Use direct tools for single reads or if unavailable.",
        "annotations":{"readOnlyHint":true},
        "inputSchema":{"type":"object","properties":{"code":{"type":"string","maxLength":32768}},"required":["code"],"additionalProperties":false}
    })
}

pub(super) async fn run(caller: &Caller<'_>, args: &Value, sock: &TcpStream) -> (bool, Value) {
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    {
        let Some(code) = args["code"].as_str().filter(|s| s.len() <= 32768) else {
            return fail("expected code up to 32768 bytes");
        };
        return match linux::run(caller, code, sock, None).await {
            Ok(value) => (true, value),
            Err(reason) => fail(reason),
        };
    }
    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )))]
    {
        let _ = (caller, args, sock);
        fail("Code Mode sandbox unavailable on this platform")
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(super) mod linux {
    use super::super::gate::{local_read, Budget};
    use super::*;
    use crate::{
        proc::{tokio_cmd, Kind},
        settings::mask,
    };
    use std::{
        fs::File,
        io::Write,
        os::fd::{AsRawFd, FromRawFd},
        process::Stdio,
        time::{Duration, Instant},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        process::{Child, ChildStdin, ChildStdout},
        sync::Semaphore,
    };

    const IMAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cm-jail"));
    const UNAVAILABLE: &str = "Code Mode sandbox unavailable. Use direct tools.";
    const INVALID: &str = "invalid worker response";
    const SIZE: &str = "Code Mode byte limit exceeded";
    static SLOTS: Semaphore = Semaphore::const_new(2);
    type Res<T> = Result<T, &'static str>;

    fn spawn() -> std::io::Result<Child> {
        // No project-controlled executable or writable path. The memfd is
        // sealed before spawn and closed on exec. The child verifies its
        // parent after setting PDEATHSIG to close the parent-exit race.
        let fd = unsafe {
            libc::memfd_create(
                c"cm-jail".as_ptr(),
                libc::MFD_ALLOW_SEALING | libc::MFD_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut image = unsafe { File::from_raw_fd(fd) };
        image.write_all(IMAGE)?;
        let seals =
            libc::F_SEAL_SEAL | libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK;
        if unsafe { libc::fcntl(image.as_raw_fd(), libc::F_ADD_SEALS, seals) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        tokio_cmd(Kind::Local, format!("/proc/self/fd/{fd}"))
            .arg(std::process::id().to_string())
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
    }

    fn charge(b: &mut Budget, n: usize) -> Res<()> {
        b.bytes = b.bytes.checked_add(n).ok_or(SIZE)?;
        if n > 512 * 1024 || b.bytes > 2 * 1024 * 1024 {
            return Err(SIZE);
        }
        Ok(())
    }

    async fn receive(out: &mut ChildStdout, b: &mut Budget) -> Res<Value> {
        let len = out.read_u32().await.map_err(|_| INVALID)? as usize;
        charge(b, len)?;
        let mut buf = vec![0; len];
        out.read_exact(&mut buf).await.map_err(|_| INVALID)?;
        serde_json::from_slice(&buf).map_err(|_| INVALID)
    }

    async fn send(input: &mut ChildStdin, b: &mut Budget, msg: &Value) -> Res<()> {
        let buf = serde_json::to_vec(msg).map_err(|_| INVALID)?;
        charge(b, buf.len())?;
        input
            .write_u32(buf.len() as u32)
            .await
            .map_err(|_| INVALID)?;
        input.write_all(&buf).await.map_err(|_| INVALID)
    }

    async fn check(caller: &Caller<'_>, cad: bool) -> Res<()> {
        if !caller.current()
            || !(if cad {
                super::super::kicad_code::enabled(caller.ag).await
            } else {
                enabled(caller.ag).await
            })
            || !caller.ag.world().await.running(caller.thread)
            || crate::enterprise::policy::check_tool(
                &caller.ag.hub.cfg.home,
                if cad { "kicad_code" } else { "code_run" },
                &Value::Null,
            )
            .is_err()
        {
            return Err("Code Mode cancelled");
        }
        Ok(())
    }

    async fn evaluate(
        caller: &Caller<'_>,
        child: &mut Child,
        code: &str,
        b: &mut Budget,
        eval: u64,
        rows: Option<&Value>,
    ) -> Res<Value> {
        let mut input = child.stdin.take().ok_or(UNAVAILABLE)?;
        let mut output = child.stdout.take().ok_or(UNAVAILABLE)?;
        if receive(&mut output, b).await.map_err(|_| UNAVAILABLE)? != json!({"t":"ready"}) {
            return Err(UNAVAILABLE);
        }
        check(caller, rows.is_some()).await?;
        let mut req = json!({"t":"eval","id":1,"timeout_ms":5000,"code":code});
        if let Some(rows) = rows {
            req["rows"] = rows.clone();
        }
        send(&mut input, b, &req).await?;
        loop {
            let frame = receive(&mut output, b).await?;
            check(caller, rows.is_some()).await?;
            match frame["t"].as_str() {
                Some("call")
                    if rows.is_none()
                        && frame["eval_id"] == 1
                        && frame["call_id"].as_u64() == Some(b.calls as u64 + 1) =>
                {
                    let name = frame["tool"].as_str().ok_or(INVALID)?;
                    // Never log source, arguments, responses or attacker-chosen names.
                    let label = if local_read(name) { name } else { "other" };
                    let seq = b.calls + 1;
                    eprintln!("code_run eval={eval} call={seq} tool={label} begin");
                    let answer = caller.nested(name, frame["args"].clone(), b).await;
                    eprintln!("code_run eval={eval} call={seq} ok={}", answer.is_ok());
                    if b.calls > 64 {
                        return Err("Code Mode call budget exceeded");
                    }
                    let msg = match answer {
                        Ok(v) => {
                            json!({"t":"call_res","eval_id":1,"call_id":seq,"ok":true,"val":v})
                        }
                        Err(e) => {
                            json!({"t":"call_res","eval_id":1,"call_id":seq,"ok":false,"err":e})
                        }
                    };
                    send(&mut input, b, &msg).await?;
                }
                Some("eval_res") if frame["id"] == 1 => {
                    if rows.is_some() && frame["ok"] != true && frame["kind"] == "error" {
                        let message: String = frame["err"]
                            .as_str()
                            .unwrap_or("script failed")
                            .chars()
                            .take(1024)
                            .collect();
                        return Ok(json!({"error":mask::mask(&message),"stage":"script"}));
                    }
                    if frame["ok"] != true {
                        return Err(match frame["kind"].as_str() {
                            Some("timeout") => "Code Mode timeout",
                            _ => "script failed or exceeded a sandbox limit. Try a smaller read or use direct tools.",
                        });
                    }
                    let mut result = frame.get("val").cloned().ok_or(INVALID)?;
                    if result.to_string().len() > 32768 {
                        return Err(SIZE);
                    }
                    if rows.is_some() {
                        let original = result.clone();
                        mask::json(&mut result);
                        if original != result {
                            return Err("redacted script result");
                        }
                    } else {
                        mask::json(&mut result);
                    }
                    // Wrap even object results. Never interpret a script value as
                    // an MCP content block, a question, or a message.
                    return Ok(json!({"value":result,"calls":b.calls}));
                }
                _ => return Err(INVALID),
            }
        }
    }

    pub(in crate::agents::mcp) async fn run(
        caller: &Caller<'_>,
        code: &str,
        sock: &TcpStream,
        rows: Option<&Value>,
    ) -> Res<Value> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let _permit = SLOTS
            .try_acquire()
            .map_err(|_| "Code Mode busy. Use direct tools.")?;
        let eval = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let start = Instant::now();
        let mut child = spawn().map_err(|_| UNAVAILABLE)?;
        let mut budget = Budget::default();
        let cancelled = async {
            loop {
                tokio::time::sleep(Duration::from_millis(50)).await;
                if check(caller, rows.is_some()).await.is_err() {
                    break;
                }
            }
        };
        let mut probe = [0; 1];
        let outcome = tokio::select! {
            value = evaluate(caller,&mut child,code,&mut budget,eval,rows) => value,
            _ = tokio::time::sleep(Duration::from_secs(5)) => Err("Code Mode timeout"),
            _ = sock.peek(&mut probe) => Err("Code Mode client disconnected"),
            _ = cancelled => Err("Code Mode cancelled"),
        };
        // Includes failed probes, malformed frames, in-flight reads and hangs.
        let _ = child.start_kill();
        let _ = child.wait().await;
        eprintln!(
            "code_run eval={eval} calls={} bytes={} ms={} ok={}",
            budget.calls,
            budget.bytes,
            start.elapsed().as_millis(),
            outcome.is_ok()
        );
        outcome
    }
}
