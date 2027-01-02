use super::*;

/// What the relay counts: a minute that starts with its first frame, and all of it gone when one frame is too much.
fn relay_minute(takes: &[(f64, f64)], start: f64) -> f64 { takes.iter().filter(|(t, _)| *t >= start && *t < start + 60.).map(|x| x.1).sum() }
/// A gigabyte as fast as the pace lets sixteen senders go: no minute, wherever it starts, comes near the relay's limits.
fn paced(socket: bool, size: usize, calls: usize) -> Vec<(f64, f64)> {
    let t0 = Instant::now(); let mut p = Pace::new(t0);
    let mut free = [0f64; 16]; let mut out = vec![];
    for _ in 0..calls {
        let n = (0..16).min_by(|a, b| free[*a].total_cmp(&free[*b])).unwrap(); let now = free[n];
        let at = now + p.take(size, socket, t0 + Duration::from_secs_f64(now)).as_secs_f64();
        out.push((at, size as f64)); free[n] = at + 0.05;
    }
    out
}
#[test] fn a_copy_keeps_below_the_relays_bytes_in_any_minute_and_leaves_room() {
    let t = paced(true, 155 << 10, 7000);
    let most = (0..1400).map(|s| relay_minute(&t, s as f64)).fold(0., f64::max);
    assert!(most <= 52. * 1048576., "{} MiB of the relay's 64 in one minute", most / 1048576.);
    let end = t.last().unwrap().0; assert!((1200. ..1400.).contains(&end), "and it uses what it may: {end} s");
}
#[test] fn many_small_calls_keep_below_the_relays_requests() {
    let t = paced(false, 400, 3000); let most = (0..400).map(|s| relay_minute(&t, s as f64) / 400.).fold(0., f64::max);
    assert!(most <= 420., "{most} of 600 requests in one minute without the socket");
}
#[test] fn a_refusal_slows_the_copy_once_for_all_calls_on_the_way_and_it_recovers() {
    let t0 = Instant::now(); let mut p = Pace::new(t0);
    for _ in 0..16 { p.lower(t0) } assert_eq!(p.slow, 0.75);
    for n in 1..9 { p.lower(t0 + Duration::from_secs(30 * n)) } assert_eq!(p.slow, 0.25, "never slower than a quarter");
    for n in 1..12 { p.take(1, true, t0 + Duration::from_secs(300 + 61 * n)); } assert_eq!(p.slow, 1.);
}
#[test] fn the_wait_after_a_429_is_what_it_says_or_grows() {
    assert_eq!(busy_wait("relay busy\nRetry-After: 7", 1).as_secs(), 7); assert_eq!(busy_wait("Retry-After: 99999", 1).as_secs(), 300);
    assert_eq!([1, 2, 3, 4, 5, 9].map(|n| busy_wait("relay bridge rate limit exceeded", n).as_secs()), [2, 5, 10, 20, 30, 30]);
}
#[test] fn the_note_says_how_much_and_about_how_long() {
    let m = |files, bytes: u64, done, sent: u64, relayed| Meter { files, bytes, done: AtomicU64::new(done), sent: AtomicU64::new(sent), t0: Instant::now(), tick: Mutex::new(Instant::now()), relayed };
    assert_eq!(m(7, 9000, 3, 10, false).note(60.), "3 / 7 files");
    assert_eq!(m(100, 1000 << 20, 10, 100 << 20, true).note(120.), "10 / 100 files, 100 MB of 1000 MB, about 18 min left");
    assert_eq!(m(100, 480 << 20, 0, 0, true).note(0.), "0 / 100 files, 0 MB of 480 MB, about 10 min left", "the pace is known before the first answer");
}
#[test] fn a_log_call_costs_what_it_weighs_deflated() { assert!(cost(&"{\"a\":1}".repeat(10_000)) < 2_000); }
/// From one disk to another: a file next to the place, whatever it is called, is not written over, and a place that cannot be written leaves the source.
#[test] fn a_file_that_goes_to_another_disk_touches_nothing_beside_its_place() {
    let d = crate::plat::tmp::dir("hc-disk"); let (from, to) = (d.join("from"), d.join("t/x")); std::fs::create_dir_all(d.join("t")).unwrap();
    for f in ["t/x.move-tmp", "t/.bp-move-1"] { std::fs::write(d.join(f), b"own").unwrap() } std::fs::write(&from, b"moved").unwrap();
    over_disks(&from, &to, &d.join("t")).unwrap(); assert_eq!(std::fs::read(&to).unwrap(), b"moved"); assert!(!from.exists());
    std::fs::write(&from, b"again").unwrap(); std::fs::create_dir_all(d.join("t/full/in")).unwrap(); assert!(over_disks(&from, &d.join("t/full"), &d.join("t")).is_err()); assert_eq!(std::fs::read(&from).unwrap(), b"again");
    let mut left: Vec<_> = std::fs::read_dir(d.join("t")).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect(); left.sort(); assert_eq!(left, [".bp-move-1", "full", "x", "x.move-tmp"]);
}
