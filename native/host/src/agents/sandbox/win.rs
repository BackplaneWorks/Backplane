//! Windows: the agent runs under a restricted copy of the hub's token (every privilege but change-notify removed) at Low integrity, in
//! a Job Object of its own that dies with this launcher and keeps it off the desktop's clipboard, handles and settings. Windows refuses a
//! Low process any write to a Medium object ("no write up"), which is every file of the person's; the folders the spec opens are
//! labelled Low (inherited by what is in them), so those are the only ones it can write. Reads are not restricted by integrity, and
//! one program's network cannot be closed without an administrator: `status` says both and Strict does not start here.
//! This is the layer an AppContainer would replace: the launcher takes the same job (writable folders) and gives the same promise.
use std::path::PathBuf;

/// One argument as CommandLineToArgvW reads it back: quoted when it holds a space, a tab or a quote or is empty; backslashes doubled only before a quote.
#[cfg(any(windows, test))]
pub fn quote_arg(a: &str) -> String {
    if !a.is_empty() && !a.chars().any(|c| matches!(c, ' ' | '\t' | '"')) { return a.to_string() }
    let mut out = String::from("\""); let mut slashes = 0usize;
    for c in a.chars() {
        match c { '\\' => slashes += 1, '"' => { out.extend(std::iter::repeat('\\').take(slashes * 2 + 1)); slashes = 0; out.push('"'); continue } _ => { out.extend(std::iter::repeat('\\').take(slashes)); slashes = 0; out.push(c); continue } }
    }
    out.extend(std::iter::repeat('\\').take(slashes * 2)); out.push('"'); out
}
#[cfg(any(windows, test))]
pub fn command_line(cmd: &[String]) -> String { cmd.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" ") }
/// The label a writable folder gets: Low integrity, no write up, inherited by the files and folders in it.
#[cfg(any(windows, test))]
pub const LOW_LABEL_SDDL: &str = "S:(ML;OICI;NW;;;LW)";
/// `CREATE_SUSPENDED | CREATE_NO_WINDOW`: start the restricted child paused so it enters its Job Object before its first
/// instruction, and with a hidden console so sandboxed agent CLIs never open or hold a visible terminal window on Windows.
#[cfg(any(windows, test))]
pub const CREATION_FLAGS: u32 = 0x0000_0004 | 0x0800_0000;
/// `STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW`: pass our redirected pipes and request `SW_HIDE` for any initial window.
#[cfg(any(windows, test))]
pub const STARTUP_FLAGS: u32 = 0x0000_0100 | 0x0000_0001;

#[cfg(not(windows))]
pub fn run(_rw: &[PathBuf], cmd: &[String]) -> i32 { eprintln!("backplane sandbox: the restricted token is Windows'; {} was not started", cmd.first().map(String::as_str).unwrap_or("")); super::exec::EXIT_SETUP }
#[cfg(not(windows))]
pub fn can_restrict() -> Result<(), String> { Err("the restricted token is Windows'".into()) }

#[cfg(windows)]
mod sys {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, LocalFree, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{CreateRestrictedToken, CreateWellKnownSid, GetSecurityDescriptorSacl, SetTokenInformation, TokenIntegrityLevel, WinLowLabelSid, ACL, DISABLE_MAX_PRIVILEGE, LABEL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SID_AND_ATTRIBUTES, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_MANDATORY_LABEL, TOKEN_QUERY};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD};
    use windows_sys::Win32::System::Threading::{CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, ResumeThread, TerminateProcess, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, INFINITE, PROCESS_INFORMATION, STARTF_USESHOWWINDOW, STARTF_USESTDHANDLES, STARTUPINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    const SE_GROUP_INTEGRITY: u32 = 0x20;
    struct Handle(HANDLE);
    impl Drop for Handle { fn drop(&mut self) { if !self.0.is_null() { unsafe { CloseHandle(self.0); } } } }
    fn wide(s: &std::ffi::OsStr) -> Vec<u16> { s.encode_wide().chain(std::iter::once(0)).collect() }
    fn last(what: &str) -> String { format!("{what} failed (Windows error {})", unsafe { GetLastError() }) }

    /// A restricted, Low-integrity primary token made from this process's own.
    fn low_token() -> Result<Handle, String> {
        unsafe {
            let mut own: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT, &mut own) == 0 { return Err(last("OpenProcessToken")) }
            let own = Handle(own);
            let mut t: HANDLE = std::ptr::null_mut();
            if CreateRestrictedToken(own.0, DISABLE_MAX_PRIVILEGE, 0, std::ptr::null(), 0, std::ptr::null(), 0, std::ptr::null(), &mut t) == 0 { return Err(last("CreateRestrictedToken")) }
            let t = Handle(t);
            let mut sid = [0u8; 68]; let mut n = sid.len() as u32; // SECURITY_MAX_SID_SIZE
            if CreateWellKnownSid(WinLowLabelSid, std::ptr::null_mut(), sid.as_mut_ptr().cast(), &mut n) == 0 { return Err(last("CreateWellKnownSid")) }
            let label = TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: sid.as_mut_ptr().cast(), Attributes: SE_GROUP_INTEGRITY } };
            if SetTokenInformation(t.0, TokenIntegrityLevel, (&label as *const TOKEN_MANDATORY_LABEL).cast(), std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32 + n) == 0 { return Err(last("SetTokenInformation(integrity)")) }
            Ok(t)
        }
    }
    pub fn can_restrict() -> Result<(), String> { low_token().map(|_| ()) }

    /// Label `dir` Low so the restricted child can write it (and what is made in it from now on).
    fn label_low(dir: &std::path::Path) -> Result<(), String> {
        unsafe {
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(std::ffi::OsStr::new(LOW_LABEL_SDDL)).as_ptr(), 1, &mut sd, std::ptr::null_mut()) == 0 { return Err(last("the Low label")) }
            let (mut present, mut defaulted, mut sacl): (i32, i32, *mut ACL) = (0, 0, std::ptr::null_mut());
            let ok = GetSecurityDescriptorSacl(sd, &mut present, &mut sacl, &mut defaulted) != 0 && present != 0;
            let r = if ok { SetNamedSecurityInfoW(wide(dir.as_os_str()).as_ptr(), SE_FILE_OBJECT, LABEL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null(), sacl) } else { 1 };
            LocalFree(sd.cast());
            if r != 0 { return Err(format!("{} could not be opened to the sandbox (Windows error {r})", dir.display())) }
            Ok(())
        }
    }

    pub fn run(rw: &[PathBuf], cmd: &[String]) -> i32 {
        let fail = |e: String| -> i32 { eprintln!("backplane sandbox: the restricted token could not be set up, so nothing was started: {e}"); crate::agents::sandbox::exec::EXIT_SETUP };
        let token = match low_token() { Ok(t) => t, Err(e) => return fail(e) };
        // the workspace first: without it the agent can do nothing, so that is an error; a state folder that cannot be labelled is said and skipped
        for (i, d) in rw.iter().enumerate() { if !d.exists() { continue } if let Err(e) = label_low(d) { if i == 0 { return fail(e) } eprintln!("backplane sandbox: {e}") } }
        unsafe {
            let job = Handle(CreateJobObjectW(std::ptr::null(), std::ptr::null()));
            if job.0.is_null() { return fail(last("CreateJobObject")) }
            let mut lim: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed(); lim.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&lim as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32) == 0 { return fail(last("the job's limits")) }
            let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS { UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS | JOB_OBJECT_UILIMIT_EXITWINDOWS | JOB_OBJECT_UILIMIT_GLOBALATOMS | JOB_OBJECT_UILIMIT_HANDLES | JOB_OBJECT_UILIMIT_READCLIPBOARD | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS | JOB_OBJECT_UILIMIT_WRITECLIPBOARD };
            SetInformationJobObject(job.0, JobObjectBasicUIRestrictions, (&ui as *const JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(), std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32);
            let mut si: STARTUPINFOW = std::mem::zeroed(); si.cb = std::mem::size_of::<STARTUPINFOW>() as u32; si.dwFlags = STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW; si.wShowWindow = SW_HIDE as u16;
            si.hStdInput = GetStdHandle(STD_INPUT_HANDLE); si.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE); si.hStdError = GetStdHandle(STD_ERROR_HANDLE);
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let mut line = wide(std::ffi::OsStr::new(&command_line(cmd)));
            if CreateProcessAsUserW(token.0, std::ptr::null(), line.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 1, CREATE_SUSPENDED | CREATE_NO_WINDOW, std::ptr::null(), std::ptr::null(), &si, &mut pi) == 0 { return fail(last(&format!("starting {}", cmd[0]))) }
            let (proc_, thread) = (Handle(pi.hProcess), Handle(pi.hThread));
            // in the job before it runs a single instruction: nothing it starts can be outside it
            if AssignProcessToJobObject(job.0, proc_.0) == 0 { let e = last("putting the agent in its job"); TerminateProcess(proc_.0, 1); return fail(e) }
            ResumeThread(thread.0);
            if WaitForSingleObject(proc_.0, INFINITE) != WAIT_OBJECT_0 { return fail(last("waiting for the agent")) }
            let mut code: u32 = 1; GetExitCodeProcess(proc_.0, &mut code);
            code as i32
        }
    }
}
#[cfg(windows)]
pub use sys::{can_restrict, run};

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn arguments_are_quoted_as_windows_reads_them_back() {
        assert_eq!(quote_arg("plain"), "plain"); assert_eq!(quote_arg(""), "\"\""); assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg("C:\\dir with space\\"), "\"C:\\dir with space\\\\\"", "a trailing backslash must not eat the closing quote");
        assert_eq!(quote_arg("say \"hi\""), "\"say \\\"hi\\\"\""); assert_eq!(quote_arg("a\\\"b"), "\"a\\\\\\\"b\""); assert_eq!(quote_arg("C:\\x\\y"), "C:\\x\\y");
        assert_eq!(command_line(&["C:\\Program Files\\node.exe".into(), "cli.js".into(), "-p".into(), "".into()]), "\"C:\\Program Files\\node.exe\" cli.js -p \"\"");
        assert!(LOW_LABEL_SDDL.contains("NW") && LOW_LABEL_SDDL.contains("LW") && LOW_LABEL_SDDL.contains("OICI"));
        assert_eq!(CREATION_FLAGS & 0x0000_0004, 0x0000_0004, "CREATE_SUSPENDED");
        assert_eq!(CREATION_FLAGS & 0x0800_0000, 0x0800_0000, "CREATE_NO_WINDOW prevents visible console popups");
        assert_eq!(STARTUP_FLAGS & 0x0000_0100, 0x0000_0100, "STARTF_USESTDHANDLES");
        assert_eq!(STARTUP_FLAGS & 0x0000_0001, 0x0000_0001, "STARTF_USESHOWWINDOW");
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED, STARTF_USESHOWWINDOW, STARTF_USESTDHANDLES};
            assert_eq!(CREATION_FLAGS, CREATE_SUSPENDED | CREATE_NO_WINDOW);
            assert_eq!(STARTUP_FLAGS, STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW);
        }
    }
    /// The real thing, on Windows: a restricted Low child writes the folder it is given and is refused the one beside it.
    #[cfg(windows)]
    #[test] fn a_restricted_child_writes_its_folder_and_no_other() {
        let d = crate::plat::tmp::dir("sbx-win"); let (inside, outside) = (d.join("ws"), d.join("other")); std::fs::create_dir_all(&inside).unwrap(); std::fs::create_dir_all(&outside).unwrap();
        can_restrict().expect("a restricted Low token");
        let cmd = |target: &std::path::Path| vec!["cmd.exe".to_string(), "/d".into(), "/c".into(), format!("echo x> {}", target.display())];
        assert_eq!(run(&[inside.clone()], &cmd(&inside.join("ok.txt"))), 0); assert!(inside.join("ok.txt").exists());
        assert_ne!(run(&[inside.clone()], &cmd(&outside.join("no.txt"))), 0); assert!(!outside.join("no.txt").exists(), "a Low process cannot write a Medium folder");
    }
}
