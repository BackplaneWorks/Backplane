//! What to do after a hub exits. Pure: no clock, no files, so every step of the ladder has a test.
//!
//! The ladder: the same build again (with a pause), then the last build that started cleanly, then safe mode, then rescue (the guard itself answers on the hub's
//! port and keeps trying). A failure of the machine rather than of the build (port taken, disk full) never marks a build bad.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode { Normal, Safe }
impl Mode { pub fn name(self) -> &'static str { match self { Mode::Normal => "normal", Mode::Safe => "safe" } } }

/// How a hub ended.
#[derive(Clone, PartialEq, Debug)]
pub enum End {
    /// the guard stopped it on request: not a failure
    Asked,
    /// someone else ended it with a signal, or it left with 0: it comes back, and repeated external stops back off
    External(String),
    /// the machine, not the build (exit 75: port or home lock held, disk full)
    Machine(String),
    /// a refusal that a retry cannot change (exit 78: a copy gate, a bad flag)
    Refused(String),
    /// it died (a panic, a signal, out of memory), or it hung and was killed
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Tuning { pub tries: usize, pub window: u64, pub pause: u64, pub machine_pause: u64, pub rescue_retry: u64 }
impl Default for Tuning { fn default() -> Tuning { Tuning { tries: 3, window: 600, pause: 1, machine_pause: 5, rescue_retry: 120 } } }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FailKind { Build, Machine, External }

/// One failed or externally interrupted start/run, for counting.
#[derive(Clone, Debug, PartialEq)]
pub struct Fail { pub at: u64, pub build: String, pub mode: Mode, pub kind: FailKind }

#[derive(Clone, PartialEq, Debug)]
pub enum Next {
    /// the same build and mode, after this many seconds
    Again { after: u64 },
    /// `from` failed `tries` times: mark it bad and run `to`
    Fallback { from: String, to: String },
    /// no build left to try: safe mode on this one
    Safe { build: String, bad: Option<String> },
    /// nothing starts: answer on the port and try again later
    Rescue { after: u64, why: String },
}

fn recent<'a>(hist: &'a [Fail], now: u64, window: u64) -> impl Iterator<Item = &'a Fail> { hist.iter().filter(move |f| now.saturating_sub(f.at) < window) }

/// The newest build known to start on this home that is not bad, is not `not`, and still exists (`good` is oldest first).
pub fn fallback<'a>(good: &'a [String], bad: &[String], not: &str, exists: &dyn Fn(&str) -> bool) -> Option<&'a String> {
    good.iter().rev().find(|b| b.as_str() != not && !bad.iter().any(|x| x == *b) && exists(b))
}

/// `hist` already holds the failure that just happened.
pub fn next(t: &Tuning, hist: &[Fail], end: &End, build: &str, mode: Mode, good: &[String], bad: &[String], exists: &dyn Fn(&str) -> bool, now: u64) -> Next {
    next_on(t, hist, end, build, mode, good, bad, exists, now, None)
}
/// `probation`: the build an update left, while the new one has not proved itself. The first failure goes straight back to it: no retries, and the update is marked bad.
pub fn next_on(t: &Tuning, hist: &[Fail], end: &End, build: &str, mode: Mode, good: &[String], bad: &[String], exists: &dyn Fn(&str) -> bool, now: u64, probation: Option<&str>) -> Next {
    if let (End::Failed(_), Some(back)) = (end, probation) { if exists(back) { return Next::Fallback { from: build.into(), to: back.into() } } }
    match end {
        End::Asked => Next::Again { after: 0 },
        End::External(why) => {
            let n = recent(hist, now, t.window).filter(|f| f.kind == FailKind::External).count();
            if n <= 1 { Next::Again { after: 0 } }
            else if n < t.tries { Next::Again { after: t.machine_pause } }
            else { Next::Rescue { after: t.machine_pause * 6, why: format!("stopped externally repeatedly ({why})") } }
        }
        End::Refused(why) => Next::Rescue { after: t.rescue_retry, why: why.clone() },
        End::Machine(why) => {
            let n = recent(hist, now, t.window).filter(|f| f.kind == FailKind::Machine).count();
            if n >= t.tries { Next::Rescue { after: t.machine_pause * 6, why: why.clone() } } else { Next::Again { after: t.machine_pause } }
        }
        End::Failed(why) => {
            let n = recent(hist, now, t.window).filter(|f| f.kind == FailKind::Build && f.build == build && f.mode == mode).count();
            if n < t.tries { return Next::Again { after: t.pause << (n.saturating_sub(1).min(5)) } }
            match mode {
                Mode::Normal => {
                    // another build failed here a moment ago as well: the fault is in the home, not in a build, so no third build is tried
                    let other = recent(hist, now, t.window).any(|f| f.kind == FailKind::Build && f.build != build && f.mode == Mode::Normal);
                    match fallback(good, bad, build, exists) {
                        Some(to) if !other => Next::Fallback { from: build.into(), to: to.clone() },
                        _ => Next::Safe { build: build.into(), bad: None },
                    }
                }
                Mode::Safe => Next::Rescue { after: t.rescue_retry, why: why.clone() },
            }
        }
    }
}

/// An update on probation must answer as the build it was staged as (`EXPECT` in its folder, from the signed manifest): `Some(why)` when it does not. Fields left out of
/// EXPECT are not checked. EXPECT holds the full hash the manifest signed: the hub's commit (its short hash, or the full one) must be a prefix of it, of 7 or more
/// characters; never the other way round, or a short EXPECT would accept less than was signed.
pub fn identity_mismatch(expect: &serde_json::Value, said: &serde_json::Value) -> Option<String> {
    let s = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    let (ev, ec, gv, gc) = (s(expect, "version"), s(expect, "commit"), s(said, "version"), s(said, "commit"));
    let commit_ok = ec.is_empty() || (!gc.is_empty() && gc != "unknown" && ec.starts_with(&gc) && gc.len() >= 7);
    let version_ok = ev.is_empty() || ev == gv;
    if commit_ok && version_ok { return None }
    let or = |x: &str| if x.is_empty() { "?".to_string() } else { x.to_string() };
    Some(format!("answered as {}/{}, expected {}/{}", or(&gv), or(&gc), or(&ev), or(&ec)))
}

/// A filesystem the hub writes to is nearly full: under `floor` (1 GiB), or under 5 % and under 10 GiB (a big disk with 90 GB left is not full). The temp folder counts as much as the home's disk: on a desktop where /tmp is a RAM
/// tmpfs shared by every agent, it fills first, and every agent's writes then fail (ENOSPC, EDQUOT) as they would on a full disk.
pub fn low_space(free: u64, total: u64, floor: u64) -> bool { free < floor || (free.saturating_mul(20) < total && free < 10 << 30) }
/// A dev machine's home disk (one with the janitor: lanes' builds and test runs fill it by tens of GB an hour) is told about sooner: under `warn` (BACKPLANE_DISK_WARN_GB,
/// 75 GB; 0: never), once the janitor has done what it may (Nov 17: the disk reached 98% with no alert, the person found it).
pub fn warn_space(free: u64, warn: u64) -> bool { warn > 0 && free < warn }
/// What the half-minute look at one filesystem does. Low space first gets the janitor (lanes' worktrees, build dirs, stale temp files; scripts/worktree-gc.sh), and
/// the person is told only if it is still low once the janitor is done; room again clears what was told, also an alert a guard before this one left open.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Space { Nothing, Sweep, Wait, Alert, Clear }
pub fn space_step(low: bool, told: bool, open: bool, sweeping: bool, swept: bool, can_sweep: bool) -> Space {
    match (low, told) {
        (true, false) if sweeping => Space::Wait,
        (true, false) if !swept && can_sweep => Space::Sweep,
        (true, false) => Space::Alert,
        (false, _) if told || open => Space::Clear,
        _ => Space::Nothing,
    }
}
pub fn gb(n: u64) -> String { format!("{:.1} GB", n as f64 / 1e9) }

/// The parts an update came up without that the build before it had running (both from /healthz `degraded`). A part that was already down is the home's, not the update's.
pub fn lost_parts(before: &[String], now: &[String]) -> Vec<String> { now.iter().filter(|p| !before.contains(p)).cloned().collect() }

/// What a person or a client may ask for.
#[derive(Clone, PartialEq, Debug)]
pub enum Action { Restart, Safe, Rollback, Use(String), Update(String), Stop, OpenApp }
impl Action {
    pub fn parse(s: &str, build: &str) -> Option<Action> {
        match s { "restart" | "normal" => Some(Action::Restart), "safe" => Some(Action::Safe), "rollback" => Some(Action::Rollback), "stop" => Some(Action::Stop), "open-app" => Some(Action::OpenApp), "use" if !build.is_empty() => Some(Action::Use(build.into())), "update" if !build.is_empty() => Some(Action::Update(build.into())), _ => None }
    }
}

/// A build that can be reached again from far away: its hub has the control route. A remote rollback goes to such a build only, or the person could not come back.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate { pub build: String, pub control: bool }

/// Why a request from another machine or a phone is refused; None lets it through. A remote request can never stop the hub, can only roll back to a build that can be reached
/// again, and a client that keeps asking cannot hold the hub down. The person at the machine is not limited.
pub fn refuse_remote(a: &Action, recent_remote: &[u64], now: u64, target: Option<&Candidate>) -> Option<String> {
    if *a == Action::Stop { return Some("stopping the hub is only possible at its machine: nothing could bring it back from here".into()) }
    if *a == Action::OpenApp { return Some("opening the desktop app is only possible at its machine".into()) }
    if recent_remote.iter().filter(|t| now.saturating_sub(**t) < 300).count() >= 3 { return Some("three restarts in five minutes from other devices: wait, or use `backplane hub` at the machine".into()) }
    if let Action::Rollback | Action::Use(_) | Action::Update(_) = a {
        match target { None => return Some("no build to go back to".into()), Some(c) if !c.control => return Some(format!("{} has no remote control: going back to it from here would lock you out", c.build)), _ => {} }
    }
    None
}

/// Whether what `/healthz` said holds the "proven" clock back: history still folding, or a migration (0.14's import) under way. Such a hub is well and stays on
/// probation; its stable seconds start when both are over. A crash or missed probes meanwhile still fail it.
pub fn holds_proof(health: &serde_json::Value) -> bool {
    health["folding"].as_u64().unwrap_or(0) > 0 || health["migrating"]["state"] == "running" || health["status"] == "migrating"
}

/// Whether a probe proves this build started cleanly: requires a healthy (`well`) answer, not already stable,
/// no fold/migration holding proof, and `up_s >= need_s` awake seconds since ready.
pub fn proven(well: bool, body: &serde_json::Value, stable: bool, up_s: u64, need_s: u64) -> bool {
    well && !stable && !holds_proof(body) && up_s >= need_s
}

/// The machine slept since the last look: the wall clock moved this much more than the suspend-excluding awake clock.
/// A clock set by hand or by NTP can look the same; that only costs a short grace.
pub const SLEEP_JUMP_S: u64 = 10;
/// How long after a wake a failed health check is not counted: a Mac's DarkWake lasts about 2 s, too short for the hub's 10 s checks to run, and
/// a full wake gives the hub one round of them to catch up.
pub const WAKE_GRACE_S: u64 = 30;
/// Tells a sleep from a hang. `tick` each turn of the guard's loop: true when the machine slept since the last tick.
pub struct SleepClock { last: Option<(std::time::SystemTime, u64)>, woke: Option<u64> }
impl SleepClock {
    pub fn new() -> SleepClock { SleepClock { last: None, woke: None } }
    pub fn tick(&mut self, wall: std::time::SystemTime, awake_s: u64) -> bool {
        let slept = self.last.map_or(false, |(w, a)| {
            let dw = wall.duration_since(w).map_or(0, |d| d.as_secs());
            let da = awake_s.saturating_sub(a);
            dw > da + SLEEP_JUMP_S
        });
        self.last = Some((wall, awake_s));
        if slept { self.woke = Some(awake_s) }
        slept
    }
    /// Whether `awake_s` is within the grace after the last wake.
    pub fn waking(&self, awake_s: u64) -> bool { self.woke.map_or(false, |w| awake_s.saturating_sub(w) < WAKE_GRACE_S) }
}

/// Tracks whether the guard is currently in rescue mode so automatic retry loops alert once on entry,
/// never re-alert on each retry (even though `one_run` transitions `state` through `"starting"`), and
/// reset only on hub recovery or an explicit control request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RescueState { pub active: bool }
impl RescueState {
    /// Enter or stay in rescue. Returns `true` only on the first entry (when an alert should fire).
    pub fn enter(&mut self) -> bool {
        if self.active { return false }
        self.active = true;
        true
    }
    /// Leave rescue (hub came up healthy, or a control request reset the plan). Returns `true` if previously in rescue.
    pub fn leave(&mut self) -> bool { std::mem::replace(&mut self.active, false) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(at: u64, b: &str, m: Mode) -> Fail { Fail { at, build: b.into(), mode: m, kind: FailKind::Build } }
    fn ext(at: u64, b: &str) -> Fail { Fail { at, build: b.into(), mode: Mode::Normal, kind: FailKind::External } }
    fn all(_: &str) -> bool { true }
    fn none(_: &str) -> bool { false }
    fn s(x: &[&str]) -> Vec<String> { x.iter().map(|y| y.to_string()).collect() }
    const T: fn() -> Tuning = Tuning::default;
    fn died() -> End { End::Failed("panic".into()) }

    #[test] fn a_first_failure_tries_again_with_a_growing_pause() {
        assert_eq!(next(&T(), &[f(100, "b2", Mode::Normal)], &died(), "b2", Mode::Normal, &s(&["b1"]), &[], &all, 100), Next::Again { after: 1 });
        assert_eq!(next(&T(), &[f(99, "b2", Mode::Normal), f(100, "b2", Mode::Normal)], &died(), "b2", Mode::Normal, &s(&["b1"]), &[], &all, 100), Next::Again { after: 2 });
    }
    #[test] fn three_failures_fall_back_to_the_last_good_build() {
        let h = [f(98, "b2", Mode::Normal), f(99, "b2", Mode::Normal), f(100, "b2", Mode::Normal)];
        assert_eq!(next(&T(), &h, &died(), "b2", Mode::Normal, &s(&["b0", "b1"]), &[], &all, 100), Next::Fallback { from: "b2".into(), to: "b1".into() });
    }
    #[test] fn old_failures_do_not_count() {
        let h = [f(1, "b2", Mode::Normal), f(2, "b2", Mode::Normal), f(1000, "b2", Mode::Normal)];
        assert_eq!(next(&T(), &h, &died(), "b2", Mode::Normal, &s(&["b1"]), &[], &all, 1000), Next::Again { after: 1 });
    }
    #[test] fn a_fallback_skips_bad_gone_and_failing_builds() {
        assert_eq!(fallback(&s(&["a", "b", "c"]), &s(&["b"]), "c", &all), Some(&"a".to_string()), "c is the failing one, b is bad");
        assert_eq!(fallback(&s(&["a"]), &[], "c", &none), None, "pruned from disk");
        assert_eq!(fallback(&[], &[], "c", &all), None);
    }
    #[test] fn with_nothing_to_fall_back_to_it_goes_to_safe_mode() {
        let h = [f(98, "b", Mode::Normal), f(99, "b", Mode::Normal), f(100, "b", Mode::Normal)];
        assert_eq!(next(&T(), &h, &died(), "b", Mode::Normal, &[], &[], &all, 100), Next::Safe { build: "b".into(), bad: None });
    }
    #[test] fn when_the_fallback_fails_too_the_home_is_at_fault_and_safe_mode_follows() {
        // b2 failed, b1 (the last good build) failed the same way: no third build, safe mode on b1
        let h = [f(90, "b2", Mode::Normal), f(91, "b2", Mode::Normal), f(92, "b2", Mode::Normal), f(98, "b1", Mode::Normal), f(99, "b1", Mode::Normal), f(100, "b1", Mode::Normal)];
        assert_eq!(next(&T(), &h, &died(), "b1", Mode::Normal, &s(&["b0", "b1"]), &s(&["b2"]), &all, 100), Next::Safe { build: "b1".into(), bad: None });
    }
    #[test] fn a_safe_mode_that_fails_ends_in_rescue_and_never_gives_up() {
        let h = [f(98, "b", Mode::Safe), f(99, "b", Mode::Safe), f(100, "b", Mode::Safe)];
        assert!(matches!(next(&T(), &h, &died(), "b", Mode::Safe, &s(&["a"]), &[], &all, 100), Next::Rescue { after: 120, .. }));
    }
    #[test] fn the_machine_failing_never_blames_a_build() {
        let m = |at| Fail { at, build: "b".into(), mode: Mode::Normal, kind: FailKind::Machine };
        let end = End::Machine("port 3797 is taken".into());
        assert_eq!(next(&T(), &[m(100)], &end, "b", Mode::Normal, &s(&["a"]), &[], &all, 100), Next::Again { after: 5 });
        match next(&T(), &[m(98), m(99), m(100)], &end, "b", Mode::Normal, &s(&["a"]), &[], &all, 100) { Next::Rescue { why, .. } => assert!(why.contains("3797")), o => panic!("{o:?}") }
    }
    #[test] fn a_single_external_stop_restarts_immediately_and_repeated_stops_back_off_to_rescue() {
        let end = End::External("exit 143 (SIGTERM)".into());
        assert_eq!(
            next_on(&T(), &[ext(100, "nightly")], &end, "nightly", Mode::Normal, &s(&["v0.16.4"]), &[], &all, 100, Some("v0.16.4")),
            Next::Again { after: 0 },
            "single external stop restarts at once without triggering probation rollback"
        );
        assert_eq!(
            next_on(&T(), &[ext(98, "nightly"), ext(100, "nightly")], &end, "nightly", Mode::Normal, &s(&["v0.16.4"]), &[], &all, 100, Some("v0.16.4")),
            Next::Again { after: 5 },
            "second external stop within window backs off"
        );
        match next_on(&T(), &[ext(96, "nightly"), ext(98, "nightly"), ext(100, "nightly")], &end, "nightly", Mode::Normal, &s(&["v0.16.4"]), &[], &all, 100, Some("v0.16.4")) {
            Next::Rescue { after: 30, why } => assert!(why.contains("SIGTERM"), "{why}"),
            other => panic!("expected Rescue after repeated external stops, got {other:?}"),
        }
        assert_eq!(
            next_on(&T(), &[ext(1, "nightly"), ext(2, "nightly"), ext(1000, "nightly")], &end, "nightly", Mode::Normal, &s(&["v0.16.4"]), &[], &all, 1000, Some("v0.16.4")),
            Next::Again { after: 0 },
            "external stops outside window age out"
        );
    }
    #[test] fn a_refusal_is_not_retried_at_once_and_blames_nothing() {
        assert!(matches!(next(&T(), &[], &End::Refused("a copy".into()), "b", Mode::Normal, &s(&["a"]), &[], &all, 100), Next::Rescue { .. }));
    }
    #[test] fn a_requested_stop_is_no_failure() { assert_eq!(next(&T(), &[], &End::Asked, "b", Mode::Normal, &[], &[], &all, 1), Next::Again { after: 0 }); }

    #[test] fn an_update_on_probation_goes_back_at_the_first_failure() {
        let h = [f(100, "new", Mode::Normal)];
        assert_eq!(next_on(&T(), &h, &died(), "new", Mode::Normal, &s(&["old"]), &[], &all, 100, Some("old")), Next::Fallback { from: "new".into(), to: "old".into() });
        assert_eq!(next_on(&T(), &h, &End::Machine("disk".into()), "new", Mode::Normal, &s(&["old"]), &[], &all, 100, Some("old")), Next::Again { after: 5 }, "the machine failing proves nothing about the update");
        assert_eq!(next_on(&T(), &h, &died(), "new", Mode::Normal, &[], &[], &none, 100, Some("old")), Next::Again { after: 1 }, "the old build is gone: the normal ladder");
    }
    #[test] fn a_remote_request_cannot_stop_the_hub() { assert!(refuse_remote(&Action::Stop, &[], 100, None).unwrap().contains("only possible at its machine")); }
    #[test] fn a_remote_rollback_refuses_a_build_it_could_not_come_back_from() {
        let old = Candidate { build: "old".into(), control: false }; let new = Candidate { build: "new".into(), control: true };
        assert!(refuse_remote(&Action::Rollback, &[], 100, Some(&old)).unwrap().contains("lock you out"));
        assert!(refuse_remote(&Action::Rollback, &[], 100, None).is_some(), "nothing to go back to");
        assert_eq!(refuse_remote(&Action::Rollback, &[], 100, Some(&new)), None);
        assert!(refuse_remote(&Action::Use("old".into()), &[], 100, Some(&old)).is_some());
    }
    #[test] fn a_client_that_keeps_asking_cannot_hold_the_hub_down() {
        assert_eq!(refuse_remote(&Action::Restart, &[90, 95], 100, None), None);
        assert!(refuse_remote(&Action::Restart, &[90, 95, 99], 100, None).is_some());
        assert_eq!(refuse_remote(&Action::Restart, &[1, 2, 3], 1000, None), None, "the limit passes");
    }
    #[test] fn an_update_must_answer_as_the_build_it_was_staged_as() {
        use serde_json::json;
        let e = json!({"version": "0.15.0", "commit": "4369a55773"});
        assert_eq!(identity_mismatch(&e, &json!({"version": "0.15.0", "commit": "4369a55773"})), None);
        let full = json!({"version": "0.15.0", "commit": "4369a55773abcdef0123456789abcdef01234567"});
        assert_eq!(identity_mismatch(&full, &json!({"version": "0.15.0", "commit": "4369a55773"})), None, "the hub's short hash against the signed full one");
        assert_eq!(identity_mismatch(&full, &json!({"version": "0.15.0", "commit": "4369a55773abcdef0123456789abcdef01234567"})), None);
        assert!(identity_mismatch(&e, &json!({"version": "0.15.0", "commit": "4369a55773abcdef"})).is_some(), "a short EXPECT does not vouch for a longer commit");
        assert_eq!(identity_mismatch(&e, &json!({"version": "0.14.2", "commit": "4369a55773"})).unwrap(), "answered as 0.14.2/4369a55773, expected 0.15.0/4369a55773");
        assert!(identity_mismatch(&e, &json!({"version": "0.15.0", "commit": "unknown"})).is_some(), "a build that cannot say its commit is not proven");
        assert!(identity_mismatch(&e, &json!({"version": "0.15.0"})).is_some(), "a hub that did not say (no credential, an old build)");
        assert!(identity_mismatch(&e, &json!({"version": "0.15.0", "commit": "43"})).is_some(), "too short to mean anything");
        assert_eq!(identity_mismatch(&json!({"version": "0.15.0"}), &json!({"version": "0.15.0", "commit": "x"})), None, "only what EXPECT names is checked");
    }
    #[test] fn a_full_temp_folder_counts_as_a_full_disk() {
        let g = 1u64 << 30;
        assert!(low_space(g / 2, 2000 * g, g), "under 1 GiB, whatever the size");
        assert!(low_space(g * 14 / 10, 30 * g, g), "a 30 GB tmpfs with 1.4 GB left: under 5 %");
        assert!(!low_space(10 * g, 30 * g, g)); assert!(!low_space(90 * g, 1800 * g, g), "90 GB free of 1.8 TB is under 5 % and not low");
    }
    #[test] fn a_dev_disk_under_its_warning_is_told() {
        let g = 1_000_000_000u64;
        assert!(warn_space(74 * g, 75 * g) && !warn_space(76 * g, 75 * g), "under 75 GB: told");
        assert!(!warn_space(g, 0), "0: never");
    }
    #[test] fn low_space_gets_the_janitor_first_and_room_again_clears_the_alert() {
        use Space::*;
        assert_eq!(space_step(true, false, false, false, false, true), Sweep, "the janitor runs before anyone is told");
        assert_eq!(space_step(true, false, false, true, true, true), Wait, "nothing is told while it runs");
        assert_eq!(space_step(true, false, false, false, true, true), Alert, "still low once it is done: told");
        assert_eq!(space_step(true, false, false, false, false, false), Alert, "no janitor on this machine: told at once");
        assert_eq!(space_step(true, true, true, false, true, true), Nothing, "told once");
        assert_eq!(space_step(false, true, true, false, true, true), Clear, "room again clears it");
        assert_eq!(space_step(false, false, true, false, false, true), Clear, "an alert an earlier guard left open is cleared once there is room");
        assert_eq!(space_step(false, false, false, false, true, true), Nothing, "the janitor made room before anyone was told: nothing to clear");
    }
    #[test] fn an_update_that_loses_a_part_fails_and_one_the_home_had_down_does_not() {
        assert_eq!(lost_parts(&[], &s(&["bots"])), s(&["bots"]), "bots panicked at start: the update goes back");
        assert!(lost_parts(&s(&["pairing"]), &s(&["pairing"])).is_empty(), "pairing was down before as well: the home's, not the update's");
        assert_eq!(lost_parts(&s(&["pairing"]), &s(&["pairing", "agents"])), s(&["agents"]));
        assert!(lost_parts(&s(&["bots"]), &[]).is_empty(), "coming up with more is fine");
    }
    #[test] fn actions_parse() {
        assert_eq!(Action::parse("restart", ""), Some(Action::Restart)); assert_eq!(Action::parse("normal", ""), Some(Action::Restart));
        assert_eq!(Action::parse("open-app", ""), Some(Action::OpenApp));
        assert!(refuse_remote(&Action::OpenApp, &[], 1000, None).is_some(), "open-app is local-only");
        assert_eq!(Action::parse("use", "b"), Some(Action::Use("b".into()))); assert_eq!(Action::parse("use", ""), None); assert_eq!(Action::parse("x", ""), None);
    }
    #[test] fn a_migration_or_a_fold_holds_the_proof_back() {
        use serde_json::json;
        assert!(holds_proof(&json!({"status": "ok", "folding": 2})));
        assert!(holds_proof(&json!({"status": "migrating", "folding": 1, "migrating": {"state": "running", "phase": "copying", "done": 120000, "total": 462847}})));
        assert!(holds_proof(&json!({"status": "ok", "folding": 0, "migrating": {"state": "running", "done": 1, "total": 9}})), "running, whatever folding says");
        assert!(!holds_proof(&json!({"status": "ok", "folding": 0, "migrating": {"state": "done", "done": 9, "total": 9}})), "a finished import no longer holds it");
        assert!(!holds_proof(&json!({"status": "ok", "folding": 0, "migrating": {"state": "failed"}})), "nor a failed one: the start is judged as any other");
        assert!(!holds_proof(&json!({"status": "ok", "folding": 0})), "nothing running: the clock runs");
        assert!(!holds_proof(&json!({"status": "ok", "folding": 0, "migrating": null})));
        assert!(!holds_proof(&serde_json::Value::Null), "an old build's /hello says neither");
    }

    #[test]
    fn a_sleep_is_told_from_a_hang_by_the_two_clocks() {
        use std::time::{Duration, SystemTime};

        let mut clock = SleepClock::new();
        let mut wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mut awake = 100u64;

        assert!(!clock.tick(wall, awake));
        assert!(!clock.waking(awake));

        // Normal awake advance (5s wall, 5s awake): not sleep.
        wall += Duration::from_secs(5);
        awake += 5;
        assert!(!clock.tick(wall, awake));
        assert!(!clock.waking(awake));

        // 17-minute lid-close sleep: wall jumps 1020s while awake clock ticks only 1s.
        wall += Duration::from_secs(17 * 60);
        awake += 1;
        assert!(clock.tick(wall, awake));
        assert!(clock.waking(awake));
        assert!(clock.waking(awake + WAKE_GRACE_S - 1));
        assert!(!clock.waking(awake + WAKE_GRACE_S));

        // Normal ticks right after waking stay false without clearing the grace window early.
        wall += Duration::from_secs(SLEEP_JUMP_S - 5);
        awake += SLEEP_JUMP_S - 5;
        assert!(!clock.tick(wall, awake));
        assert!(clock.waking(awake));

        // Backward wall-clock jump (e.g. NTP step) is not treated as sleep.
        wall -= Duration::from_secs(60);
        awake += 2;
        assert!(!clock.tick(wall, awake));
    }

    #[test]
    fn a_failed_probe_never_proves_a_build_even_past_stable() {
        use serde_json::json;
        assert!(!proven(false, &serde_json::Value::Null, false, 120, 60));
        assert!(!proven(false, &json!({"status": "starting"}), false, 120, 60));
        assert!(!proven(true, &json!({"status": "ok", "folding": 1}), false, 120, 60));
        assert!(!proven(true, &json!({"status": "ok", "folding": 0}), false, 59, 60));
        assert!(proven(true, &json!({"status": "ok", "folding": 0}), false, 60, 60));
        assert!(!proven(true, &json!({"status": "ok", "folding": 0}), true, 120, 60));
    }

    #[test]
    fn rescue_alerts_once_across_retries_until_recovery_or_reset() {
        let mut r = RescueState::default();
        assert!(!r.leave(), "not in rescue yet");
        assert!(r.enter(), "first entry into rescue fires an alert");
        assert!(!r.enter(), "subsequent automatic retries stay silent");
        assert!(!r.enter(), "even across multiple retries");
        assert!(r.leave(), "hub recovered or control request cleared rescue");
        assert!(!r.leave(), "already left");
        assert!(r.enter(), "a later rescue episode alerts again");
    }
}
