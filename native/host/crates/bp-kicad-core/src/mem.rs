//! The machine's memory and a KiCad's, for the warm-up's rule (embed.rs `warm_decision`): free memory, total memory, memory pressure,
//! and a process's resident and peak memory. One function each; each OS's reader is small and the text it parses has a unit test.
//! Linux reads /proc; macOS the Mach host statistics, sysctl and proc_pid_rusage; Windows GlobalMemoryStatusEx and GetProcessMemoryInfo.
//! None: this platform cannot say (or the call failed).

/// A process's memory now and at its peak, in MB: (resident, peak). Linux VmRSS / VmHWM; macOS resident size / lifetime maximum
/// physical footprint (what Activity Monitor calls Memory, compressed pages included; it reads higher than `ps` RSS); Windows working set /
/// peak working set.
pub fn proc_mb(pid: u32) -> Option<(u64, u64)> {
    if pid == 0 { return None }
    #[cfg(target_os = "linux")]
    { let st = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
      return Some((kb_field(&st, "VmRSS:")? / 1024, kb_field(&st, "VmHWM:").or_else(|| kb_field(&st, "VmRSS:"))? / 1024)) }
    #[cfg(target_os = "macos")]
    unsafe {
        let mut ri: libc::rusage_info_v4 = std::mem::zeroed();
        if libc::proc_pid_rusage(pid as libc::c_int, libc::RUSAGE_INFO_V4, &mut ri as *mut _ as *mut libc::rusage_info_t) != 0 { return None }
        return Some((ri.ri_resident_size >> 20, ri.ri_lifetime_max_phys_footprint.max(ri.ri_phys_footprint) >> 20))
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::{Foundation::CloseHandle, System::{ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS}, Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ}}};
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid); if h.is_null() { return None }
        let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed(); c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = GetProcessMemoryInfo(h, &mut c, c.cb) != 0; CloseHandle(h);
        return ok.then(|| ((c.WorkingSetSize >> 20) as u64, (c.PeakWorkingSetSize >> 20) as u64))
    }
    #[allow(unreachable_code)]
    None
}

/// This process's own memory in MB, without the pages of files it reads (a program going through a big log would count the log): Linux resident
/// less shared pages; macOS the physical footprint; Windows the private memory it has committed.
pub fn own_mb() -> Option<u64> {
    #[cfg(target_os = "linux")]
    { let st = std::fs::read_to_string("/proc/self/statm").ok()?; let v: Vec<u64> = st.split_whitespace().filter_map(|x| x.parse().ok()).collect();
      return Some(v.get(1)?.saturating_sub(*v.get(2)?) * unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64 >> 20) }
    #[cfg(target_os = "macos")]
    unsafe {
        let mut ri: libc::rusage_info_v4 = std::mem::zeroed();
        if libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, &mut ri as *mut _ as *mut libc::rusage_info_t) != 0 { return None }
        return Some(ri.ri_phys_footprint >> 20)
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::{ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS}, Threading::GetCurrentProcess};
        let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed(); c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        return (GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) != 0).then(|| (c.PagefileUsage >> 20) as u64)
    }
    #[allow(unreachable_code)]
    None
}

/// Memory a new program can have without the machine swapping, in MB: Linux MemAvailable; macOS free + inactive + purgeable pages, less
/// speculative ones (free_count includes them; they are file cache read ahead); Windows the available physical memory.
pub fn free_mb() -> Option<u64> {
    #[cfg(target_os = "linux")]
    { return kb_field(&std::fs::read_to_string("/proc/meminfo").ok()?, "MemAvailable:").map(|kb| kb / 1024) }
    #[cfg(target_os = "macos")]
    { let (v, page) = mac_vm()?;
      return Some(mac_free_mb(v.free_count as u64, v.inactive_count as u64, v.purgeable_count as u64, v.speculative_count as u64, page)) }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m: MEMORYSTATUSEX = std::mem::zeroed(); m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        return (GlobalMemoryStatusEx(&mut m) != 0).then(|| m.ullAvailPhys >> 20)
    }
    #[allow(unreachable_code)]
    None
}

/// The machine's page counts and the size of a page.
#[cfg(target_os = "macos")]
fn mac_vm() -> Option<(libc::vm_statistics64, u64)> {
    unsafe {
        let mut v: libc::vm_statistics64 = std::mem::zeroed();
        let mut n = libc::HOST_VM_INFO64_COUNT;
        #[allow(deprecated)]
        let host = libc::mach_host_self();
        if libc::host_statistics64(host, libc::HOST_VM_INFO64, &mut v as *mut _ as libc::host_info64_t, &mut n) != libc::KERN_SUCCESS { return None }
        #[allow(deprecated)]
        let page = libc::vm_page_size as u64;
        Some((v, page))
    }
}

/// What MemAvailable means, on every system: memory that is free or holds files the system can read again, in MB, and no program's own pages.
/// [`free_mb`] on macOS counts the inactive pages of programs, which must be compressed first, and misses file cache in use: on a small Mac it
/// can stay low for good. Linux and Windows: [`free_mb`].
pub fn avail_mb() -> Option<u64> {
    #[cfg(target_os = "macos")]
    { let (v, page) = mac_vm()?;
      return Some(mac_avail_mb(v.free_count as u64, v.speculative_count as u64, v.purgeable_count as u64, v.external_page_count as u64, page)) }
    #[allow(unreachable_code)]
    free_mb()
}

/// [`free_mb`], or less when this process runs under a memory limit (Linux: its cgroup's or a parent's, which what it starts counts
/// toward): what is left under the tightest one.
pub fn room_mb() -> Option<u64> {
    let free = free_mb()?;
    #[cfg(target_os = "linux")]
    if let Some(own) = std::fs::read_to_string("/proc/self/cgroup").ok().as_deref().and_then(|t| t.lines().find_map(|l| l.strip_prefix("0::/"))) {
        let root = std::path::Path::new("/sys/fs/cgroup");
        return Some(root.join(own).ancestors().take_while(|d| *d != root).filter_map(|d| {
            let read = |f: &str| std::fs::read_to_string(d.join(f)).unwrap_or_default();
            ["memory.max", "memory.high"].iter().filter_map(|f| under_limit_mb(&read(f), &read("memory.stat"))).min()
        }).fold(free, u64::min))
    }
    Some(free)
}
/// What a cgroup's limit (`memory.max`'s text) leaves, in MB, its file cache counted as free. None: no limit.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn under_limit_mb(limit: &str, stat: &str) -> Option<u64> {
    let limit: u64 = limit.trim().parse().ok()?;
    let used: u64 = stat.lines().filter_map(|l| l.split_once(' ')).filter(|(k, _)| ["anon", "shmem", "slab_unreclaimable"].contains(k)).filter_map(|(_, v)| v.trim().parse::<u64>().ok()).sum();
    Some(limit.saturating_sub(used) >> 20)
}

/// The most a new program could ever have, whatever runs now, in MB: the machine's memory and its swap, or less under a cgroup's limit (this
/// process's or a parent's). Linux only; None elsewhere (macOS and Windows make swap as they need it).
pub fn most_mb() -> Option<u64> {
    #[cfg(target_os = "linux")] {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?; let swap = kb_field(&info, "SwapTotal:").unwrap_or(0) / 1024;
        let all = kb_field(&info, "MemTotal:")? / 1024 + swap;
        let Some(own) = std::fs::read_to_string("/proc/self/cgroup").ok().and_then(|t| t.lines().find_map(|l| l.strip_prefix("0::/")).map(str::to_string)) else { return Some(all) };
        let root = std::path::Path::new("/sys/fs/cgroup"); let read = |d: &std::path::Path, f: &str| std::fs::read_to_string(d.join(f)).unwrap_or_default();
        return Some(root.join(own).ancestors().take_while(|d| d.starts_with(root)).filter_map(|d| most_under(&read(d, "memory.max"), &read(d, "memory.swap.max"), swap)).fold(all, u64::min))
    }
    #[allow(unreachable_code)]
    None
}
/// What a cgroup's limits (`memory.max`'s and `memory.swap.max`'s text) allow in all, in MB. None: no limit.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn most_under(max: &str, swap_max: &str, swap: u64) -> Option<u64> {
    let mb = |t: &str| t.trim().parse::<u64>().ok().map(|b| b >> 20);
    Some(mb(max)? + mb(swap_max).unwrap_or(swap).min(swap))
}

/// The machine's physical memory in MB.
pub fn total_mb() -> Option<u64> {
    #[cfg(target_os = "linux")]
    { return kb_field(&std::fs::read_to_string("/proc/meminfo").ok()?, "MemTotal:").map(|kb| kb / 1024) }
    #[cfg(target_os = "macos")]
    unsafe {
        let mut b: u64 = 0; let mut len = std::mem::size_of::<u64>();
        if libc::sysctlbyname(b"hw.memsize\0".as_ptr() as *const libc::c_char, &mut b as *mut u64 as *mut libc::c_void, &mut len, std::ptr::null_mut(), 0) != 0 { return None }
        return Some(b >> 20)
    }
    #[cfg(windows)]
    { return crate::plat::proc::total_ram().map(|b| b >> 20) }
    #[allow(unreachable_code)]
    None
}

/// The memory this process has to share with what it starts, in MB: the machine's ([`total_mb`]), or less under a limit (Linux: its cgroup's or a parent's).
pub fn size_mb() -> Option<u64> {
    let total = total_mb();
    #[cfg(target_os = "linux")]
    if let Some(own) = std::fs::read_to_string("/proc/self/cgroup").ok().as_deref().and_then(|t| t.lines().find_map(|l| l.strip_prefix("0::/"))) {
        return size_under(std::path::Path::new("/sys/fs/cgroup"), own, total)
    }
    total
}
/// `total`, or the tightest `memory.max` or `memory.high` from the group `own` up to below `root`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn size_under(root: &std::path::Path, own: &str, total: Option<u64>) -> Option<u64> {
    root.join(own).ancestors().take_while(|d| *d != root).flat_map(|d| ["memory.max", "memory.high"].map(|f| d.join(f)))
        .filter_map(|f| std::fs::read_to_string(f).ok()?.trim().parse::<u64>().ok()).map(|b| b >> 20).chain(total).min()
}

/// The share of the last 10 s in which every non-idle task waited for memory at once (Linux PSI `/proc/pressure/memory`, `full avg10`,
/// percent): the machine thrashing. Not `some`: system-wide it counts a task stalled inside a capped cgroup (a build slot reclaiming against
/// its own memory.max), which read 18 on a Linux build host with 12.8 GB free. None elsewhere or unreadable (a kernel without PSI): no pressure.
pub fn pressure_avg10() -> Option<f64> {
    #[cfg(target_os = "linux")]
    { return psi_full_avg10(&std::fs::read_to_string("/proc/pressure/memory").ok()?) }
    #[allow(unreachable_code)]
    None
}

/// A `Key:   1234 kB` line's number (/proc/meminfo, /proc/<pid>/status).
pub fn kb_field(text: &str, key: &str) -> Option<u64> {
    text.lines().find(|l| l.starts_with(key))?.split_whitespace().nth(1)?.parse().ok()
}
/// `full avg10=…` of a PSI file.
pub fn psi_full_avg10(text: &str) -> Option<f64> {
    text.lines().find(|l| l.starts_with("full "))?.split_whitespace().find_map(|f| f.strip_prefix("avg10="))?.parse().ok()
}
/// macOS: what can be had without paging, from the VM page counts.
pub fn mac_free_mb(free: u64, inactive: u64, purgeable: u64, speculative: u64, page: u64) -> u64 {
    (free.saturating_sub(speculative) + inactive + purgeable) * page >> 20
}
/// macOS: free pages, purgeable ones and those of files. Speculative pages are in the free count and among the files': counted once.
pub fn mac_avail_mb(free: u64, speculative: u64, purgeable: u64, files: u64, page: u64) -> u64 {
    (free.saturating_sub(speculative) + purgeable + files) * page >> 20
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn parses_proc_and_psi_text() {
        let status = "Name:\tkicad\nVmPeak:\t 9000000 kB\nVmHWM:\t 1048576 kB\nVmRSS:\t  786432 kB\n";
        assert_eq!(kb_field(status, "VmHWM:"), Some(1048576));
        assert_eq!(kb_field(status, "VmRSS:"), Some(786432));
        assert_eq!(kb_field(status, "VmSwap:"), None);
        let meminfo = "MemTotal:       32617428 kB\nMemFree:         1000000 kB\nMemAvailable:   14336000 kB\n";
        assert_eq!(kb_field(meminfo, "MemAvailable:").map(|k| k / 1024), Some(14000));
        assert_eq!(kb_field(meminfo, "MemTotal:").map(|k| k / 1024), Some(31852));
        // Linux build host during a build, 12.8 GB free: some high (capped build slots), full low
        let busy = "some avg10=18.19 avg60=9.40 avg300=2.10 total=8732072\nfull avg10=0.31 avg60=0.20 avg300=0.46 total=8122749\n";
        assert_eq!(psi_full_avg10(busy), Some(0.31));
        let thrash = "some avg10=64.02 avg60=40.00 avg300=12.00 total=99999999\nfull avg10=37.50 avg60=20.00 avg300=6.00 total=88888888\n";
        assert_eq!(psi_full_avg10(thrash), Some(37.5));
        assert_eq!(psi_full_avg10("some avg10=4.00 avg60=1.00 avg300=0.20 total=1\n"), None, "no full line: unknown");
        assert_eq!(psi_full_avg10(""), None);
    }
    #[test] fn a_limit_of_the_group_or_of_one_above_it_is_the_size() {
        let root = std::env::temp_dir().join(format!("bp-mem-size-{}", std::process::id())); let own = root.join("a/b"); std::fs::create_dir_all(&own).unwrap();
        let put = |f: &str, t: &str| std::fs::write(root.join(f), t).unwrap();
        assert_eq!(size_under(&root, "a/b", Some(32_000)), Some(32_000), "no limit");
        put("a/b/memory.max", "max\n"); put("memory.max", "1048576\n"); assert_eq!(size_under(&root, "a/b", Some(32_000)), Some(32_000), "max is none, and the root's is not asked");
        put("a/memory.max", "2147483648\n"); assert_eq!(size_under(&root, "a/b", Some(32_000)), Some(2048));
        put("a/b/memory.high", "1073741824\n"); assert_eq!(size_under(&root, "a/b", Some(32_000)), Some(1024)); assert_eq!(size_under(&root, "a/b", Some(512)), Some(512), "the machine is smaller");
        assert_eq!(size_under(&root, "a/b", None), Some(1024)); let _ = std::fs::remove_dir_all(&root);
    }
    #[test] fn the_most_a_program_can_have_counts_swap_and_the_tightest_limit() {
        assert_eq!(most_under("max\n", "max\n", 512), None); assert_eq!(most_under("2147483648\n", "max\n", 512), Some(2048 + 512));
        assert_eq!(most_under("2147483648\n", "0\n", 512), Some(2048)); assert_eq!(most_under("2147483648\n", "4294967296\n", 512), Some(2560), "no more swap than there is");
        #[cfg(target_os = "linux")] assert!(most_mb().unwrap() > 0);
    }
    /// On each system the tests run on: a reading of 0 would let any limit through.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test] fn this_process_and_the_machine_have_a_reading() {
        let before = own_mb().unwrap();
        let held = std::hint::black_box(vec![1u8; 64 << 20]); // written, so it is really there
        let with = own_mb().unwrap();
        assert!(with >= 60 && with >= before, "64 MB held, read {with} MB (before: {before})"); drop(held);
        assert!(free_mb().unwrap() > 0 && avail_mb().unwrap() > 0 && avail_mb() <= total_mb()); assert!(size_mb().unwrap() > 0 && size_mb() <= total_mb());
    }
    #[test] fn a_memory_limit_leaves_what_is_not_used_for_good() {
        let stat = "anon 1073741824\nfile 8589934592\nshmem 536870912\nslab_reclaimable 104857600\nslab_unreclaimable 536870912\n";
        assert_eq!(under_limit_mb("4294967296\n", stat), Some(2048), "the file cache does not count");
        assert_eq!(under_limit_mb("1073741824\n", stat), Some(0));
        assert_eq!(under_limit_mb("max\n", stat), None);
        assert_eq!(under_limit_mb("", ""), None);
    }
}
