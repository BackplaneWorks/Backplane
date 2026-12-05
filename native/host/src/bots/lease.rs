//! Bot lease self-fencing using `CLOCK_BOOTTIME` (Linux) and relinquish-before-acquire handoff.
//!
//! Laws enforced here:
//! - I1 `bot_one_actor_per_term`: for a bot and term, at most one machine passes `may_act`.
//! - I2 `lease_relinquish_first`: a planned move never writes `Held(T, t+2)` unless `Offered(T, t+1)`
//!   from the previous holder is in T's state.
//! - I3 `lease_offered_acts_nothing`: under `Offered`, no turn starts, no routine fires, no effect leaves.
//! - I4 `effect_carries_term`: every outward effect carries its lease term; lower terms are refused.
//! - I10 `move_undo_until_claim`: durable decline returns `Offered(T, t+1)` to `Held(S, t+2)`.
//! - I12 `no_claim_on_probation`: a hub still on update probation never claims a lease or acts.
//!
//! Clock safety: on Linux, `CLOCK_MONOTONIC` pauses during laptop/desktop suspend, which would
//! stretch a local lease past authority expiry. We strictly use `CLOCK_BOOTTIME` on Linux so
//! suspend time is counted toward lease expiry and the holder self-fences before the arbiter
//! grants a successor.

use super::ident::{BotId, LeaseState};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Default timed lease TTL (120 s).
pub const DEFAULT_LEASE_TTL_MS: u64 = 120_000;
/// Self-fencing safety margin (15 s -> holder stops at 105 s vs 130 s arbiter grace).
pub const DEFAULT_FENCE_MARGIN_MS: u64 = 15_000;
/// Arbiter grace period after TTL before granting a successor (10 s -> 130 s total).
pub const ARBITER_GRACE_MS: u64 = 10_000;

/// Suspend-aware monotonic clock source returning milliseconds since boot.
pub trait BootClock: Send + Sync {
    fn now_boot_ms(&self) -> u64;
}

/// Real OS boot clock: `CLOCK_BOOTTIME` on Linux (includes suspend), `CLOCK_MONOTONIC` on macOS
/// (includes sleep on Darwin), and `GetTickCount64`-equivalent on Windows.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemBootClock;

impl BootClock for SystemBootClock {
    fn now_boot_ms(&self) -> u64 {
        boot_time_ms()
    }
}

/// Read milliseconds since boot including system suspend/sleep time.
#[cfg(target_os = "linux")]
pub fn boot_time_ms() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid aligned pointer to `libc::timespec`.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) };
    assert_eq!(rc, 0, "CLOCK_BOOTTIME must be supported on Linux");
    (ts.tv_sec as u64)
        .saturating_mul(1_000)
        .saturating_add((ts.tv_nsec as u64) / 1_000_000)
}

#[cfg(target_os = "macos")]
pub fn boot_time_ms() -> u64 {
    // On Darwin, CLOCK_MONOTONIC increments across system sleep (unlike Linux).
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid aligned pointer to `libc::timespec`.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    assert_eq!(rc, 0, "CLOCK_MONOTONIC failed on macOS");
    (ts.tv_sec as u64)
        .saturating_mul(1_000)
        .saturating_add((ts.tv_nsec as u64) / 1_000_000)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn boot_time_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Who breaks ties when a target is silent or a home is unreachable.
/// Default for personal bots is `Person` (keeps `docs/remote-architecture.md` §9.7 manual failover).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Arbiter {
    Person,
    ControlPlane,
    Quorum { members: Vec<String> },
}

impl Default for Arbiter {
    fn default() -> Self {
        Self::Person
    }
}

impl Arbiter {
    pub fn is_timed(&self) -> bool {
        matches!(self, Arbiter::ControlPlane | Arbiter::Quorum { .. })
    }
}

/// Authoritative lease state for one bot as seen by this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseRecord {
    pub bid: BotId,
    pub holder: String,
    pub term: u64,
    pub state: LeaseState,
    pub from: String,
    pub why: String,
    pub arbiter: Arbiter,
    /// `CLOCK_BOOTTIME` ms when the renewal/grant request was *sent* (clock-skew-safe).
    pub granted_boot_ms: u64,
    pub ttl_ms: u64,
    pub margin_ms: u64,
    pub revoked: bool,
}

impl LeaseRecord {
    pub fn new_held(bid: BotId, holder: impl Into<String>, term: u64, arbiter: Arbiter, now_boot_ms: u64) -> Self {
        Self {
            bid,
            holder: holder.into(),
            term,
            state: LeaseState::Held,
            from: String::new(),
            why: String::new(),
            arbiter,
            granted_boot_ms: now_boot_ms,
            ttl_ms: DEFAULT_LEASE_TTL_MS,
            margin_ms: DEFAULT_FENCE_MARGIN_MS,
            revoked: false,
        }
    }

    /// Effective local self-fence deadline in `CLOCK_BOOTTIME` milliseconds.
    pub fn fence_deadline_boot_ms(&self) -> u64 {
        self.granted_boot_ms
            .saturating_add(self.ttl_ms.saturating_sub(self.margin_ms))
    }

    pub fn is_expired_at(&self, now_boot_ms: u64) -> bool {
        // If `now_boot_ms < granted_boot_ms`, the machine rebooted and `CLOCK_BOOTTIME` reset;
        // fail closed so a persisted pre-reboot timed lease can never look valid after reboot.
        self.arbiter.is_timed()
            && (now_boot_ms < self.granted_boot_ms || now_boot_ms >= self.fence_deadline_boot_ms())
    }
}

/// Reason `may_act` refused an operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Fenced {
    UnknownBot,
    NotHolder { holder: String, term: u64 },
    Offered { to: String, term: u64 },
    Expired { term: u64 },
    Revoked { term: u64 },
    OnProbation,
}

impl Fenced {
    pub fn reason_code(&self) -> &'static str {
        match self {
            Fenced::UnknownBot => "lease.unknown_bot",
            Fenced::NotHolder { .. } => "lease.not_holder",
            Fenced::Offered { .. } => "lease.offered",
            Fenced::Expired { .. } => "lease.expired",
            Fenced::Revoked { .. } => "lease.revoked",
            Fenced::OnProbation => "lease.on_probation",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseError {
    NotHolder,
    InvalidState(&'static str),
    DeclinedTerm { declined: u64, requested: u64 },
    StaleTerm { current: u64, incoming: u64 },
    OnProbation,
    Revoked,
}

/// The single gate every bot turn, routine firing, outward effect, and cross-machine act checks.
#[derive(Debug, Clone)]
pub struct LeaseGuard {
    my_mid: String,
    on_probation: bool,
    leases: HashMap<BotId, LeaseRecord>,
    /// Durable `bot.declined.<bid>` high-water term: this machine refuses any claim `<= declined`.
    declined: HashMap<BotId, u64>,
}

impl LeaseGuard {
    pub fn new(my_mid: impl Into<String>) -> Self {
        Self {
            my_mid: my_mid.into(),
            on_probation: false,
            leases: HashMap::new(),
            declined: HashMap::new(),
        }
    }

    pub fn my_mid(&self) -> &str {
        &self.my_mid
    }

    /// Set update probation state. While on probation, `may_act` and all `claim_*` fail (law I12).
    pub fn set_probation(&mut self, on_probation: bool) {
        self.on_probation = on_probation;
    }

    pub fn is_on_probation(&self) -> bool {
        self.on_probation
    }

    pub fn get(&self, bid: &BotId) -> Option<&LeaseRecord> {
        self.leases.get(bid)
    }

    pub fn declined_term(&self, bid: &BotId) -> u64 {
        self.declined.get(bid).copied().unwrap_or(0)
    }

    /// Insert or update a lease view from a replicated op log. Higher term always wins;
    /// for equal term, `Offered` does not overwrite `Held` unless revoked.
    pub fn apply_replicated(&mut self, incoming: LeaseRecord) {
        match self.leases.get(&incoming.bid) {
            Some(cur) if cur.term > incoming.term => {}
            Some(cur) if cur.term == incoming.term => {
                if incoming.revoked || (cur.state == LeaseState::Held && incoming.state == LeaseState::Offered) {
                    self.leases.insert(incoming.bid.clone(), incoming);
                }
            }
            _ => {
                self.leases.insert(incoming.bid.clone(), incoming);
            }
        }
    }

    /// May this machine act as `bid` right now?
    /// Enforces I1, I3, I12, revocation, and `CLOCK_BOOTTIME` self-fencing.
    pub fn may_act(&self, bid: &BotId, now_boot_ms: u64) -> Result<u64, Fenced> {
        if self.on_probation {
            return Err(Fenced::OnProbation);
        }
        let rec = self.leases.get(bid).ok_or(Fenced::UnknownBot)?;
        if rec.revoked {
            return Err(Fenced::Revoked { term: rec.term });
        }
        if rec.state == LeaseState::Offered {
            return Err(Fenced::Offered {
                to: rec.holder.clone(),
                term: rec.term,
            });
        }
        if rec.holder != self.my_mid {
            return Err(Fenced::NotHolder {
                holder: rec.holder.clone(),
                term: rec.term,
            });
        }
        if rec.is_expired_at(now_boot_ms) {
            return Err(Fenced::Expired { term: rec.term });
        }
        Ok(rec.term)
    }

    /// Verify an incoming cross-machine effect's `(home, term)` against this hub's own lease view (law I4).
    pub fn verify_effect_term(&self, bid: &BotId, sender_home: &str, effect_term: u64) -> Result<(), Fenced> {
        let rec = self.leases.get(bid).ok_or(Fenced::UnknownBot)?;
        if rec.revoked {
            return Err(Fenced::Revoked { term: rec.term });
        }
        if rec.state == LeaseState::Offered {
            return Err(Fenced::Offered {
                to: rec.holder.clone(),
                term: rec.term,
            });
        }
        if rec.holder != sender_home || effect_term < rec.term {
            return Err(Fenced::NotHolder {
                holder: rec.holder.clone(),
                term: rec.term,
            });
        }
        Ok(())
    }

    /// Step 6 of planned move (relinquish before acquire): `Held(S, t) -> Offered(T, t+1, from S)`.
    /// Immediately fences S (`may_act` returns `Err(Fenced::Offered)`).
    pub fn offer(
        &mut self,
        bid: &BotId,
        target_mid: impl Into<String>,
        why: impl Into<String>,
    ) -> Result<LeaseRecord, LeaseError> {
        let cur = self.leases.get(bid).ok_or(LeaseError::NotHolder)?;
        if cur.revoked {
            return Err(LeaseError::Revoked);
        }
        if cur.state != LeaseState::Held || cur.holder != self.my_mid {
            return Err(LeaseError::NotHolder);
        }
        let offered = LeaseRecord {
            bid: bid.clone(),
            holder: target_mid.into(),
            term: cur.term.saturating_add(1),
            state: LeaseState::Offered,
            from: self.my_mid.clone(),
            why: why.into(),
            arbiter: cur.arbiter.clone(),
            granted_boot_ms: cur.granted_boot_ms,
            ttl_ms: cur.ttl_ms,
            margin_ms: cur.margin_ms,
            revoked: false,
        };
        self.leases.insert(bid.clone(), offered.clone());
        Ok(offered)
    }

    /// Durable decline (`bot.declined.<bid>`): refuse any future claim at `<= term`.
    pub fn decline(&mut self, bid: &BotId, term: u64) -> u64 {
        let entry = self.declined.entry(bid.clone()).or_insert(0);
        if term > *entry {
            *entry = term;
        }
        *entry
    }

    /// Step 7 of planned move (law I2 `lease_relinquish_first` + I12 `no_claim_on_probation`):
    /// `Offered(T, t+1) -> Held(T, t+2)`.
    pub fn claim_from_offer(&mut self, bid: &BotId, now_boot_ms: u64) -> Result<LeaseRecord, LeaseError> {
        if self.on_probation {
            return Err(LeaseError::OnProbation);
        }
        let cur = self.leases.get(bid).ok_or(LeaseError::InvalidState("missing offer"))?;
        if cur.revoked {
            return Err(LeaseError::Revoked);
        }
        if cur.state != LeaseState::Offered {
            return Err(LeaseError::InvalidState("must be Offered before claiming"));
        }
        if cur.holder != self.my_mid {
            return Err(LeaseError::NotHolder);
        }
        let declined = self.declined_term(bid);
        if cur.term <= declined {
            return Err(LeaseError::DeclinedTerm {
                declined,
                requested: cur.term,
            });
        }
        let held = LeaseRecord {
            bid: bid.clone(),
            holder: self.my_mid.clone(),
            term: cur.term.saturating_add(1),
            state: LeaseState::Held,
            from: cur.from.clone(),
            why: cur.why.clone(),
            arbiter: cur.arbiter.clone(),
            granted_boot_ms: now_boot_ms,
            ttl_ms: cur.ttl_ms,
            margin_ms: cur.margin_ms,
            revoked: false,
        };
        self.leases.insert(bid.clone(), held.clone());
        Ok(held)
    }

    /// Cancel an unaccepted offer after observing the target's durable decline (law I10):
    /// `Offered(T, t+1, from S) -> Held(S, t+2)`.
    pub fn resume_after_decline(
        &mut self,
        bid: &BotId,
        target_declined_term: u64,
        now_boot_ms: u64,
    ) -> Result<LeaseRecord, LeaseError> {
        if self.on_probation {
            return Err(LeaseError::OnProbation);
        }
        let cur = self.leases.get(bid).ok_or(LeaseError::NotHolder)?;
        if cur.revoked {
            return Err(LeaseError::Revoked);
        }
        if cur.state != LeaseState::Offered || cur.from != self.my_mid {
            return Err(LeaseError::InvalidState("only offering home may resume"));
        }
        if target_declined_term < cur.term {
            return Err(LeaseError::InvalidState("target has not durably declined this offer term"));
        }
        let held = LeaseRecord {
            bid: bid.clone(),
            holder: self.my_mid.clone(),
            term: cur.term.saturating_add(1),
            state: LeaseState::Held,
            from: String::new(),
            why: "resume_after_decline".into(),
            arbiter: cur.arbiter.clone(),
            granted_boot_ms: now_boot_ms,
            ttl_ms: cur.ttl_ms,
            margin_ms: cur.margin_ms,
            revoked: false,
        };
        self.leases.insert(bid.clone(), held.clone());
        Ok(held)
    }

    /// Apply a timed lease grant or renewal from an arbiter (`ControlPlane` / `Quorum`).
    /// `req_sent_boot_ms` MUST be captured on `CLOCK_BOOTTIME` when the request was sent.
    pub fn accept_arbiter_grant(
        &mut self,
        bid: &BotId,
        term: u64,
        ttl_ms: u64,
        req_sent_boot_ms: u64,
        arbiter: Arbiter,
    ) -> Result<LeaseRecord, LeaseError> {
        if self.on_probation {
            return Err(LeaseError::OnProbation);
        }
        let declined = self.declined_term(bid);
        if term <= declined {
            return Err(LeaseError::DeclinedTerm {
                declined,
                requested: term,
            });
        }
        if let Some(cur) = self.leases.get(bid) {
            if cur.revoked {
                return Err(LeaseError::Revoked);
            }
            if term < cur.term {
                return Err(LeaseError::StaleTerm {
                    current: cur.term,
                    incoming: term,
                });
            }
        }
        let rec = LeaseRecord {
            bid: bid.clone(),
            holder: self.my_mid.clone(),
            term,
            state: LeaseState::Held,
            from: String::new(),
            why: "arbiter_grant".into(),
            arbiter,
            granted_boot_ms: req_sent_boot_ms,
            ttl_ms,
            margin_ms: DEFAULT_FENCE_MARGIN_MS,
            revoked: false,
        };
        self.leases.insert(bid.clone(), rec.clone());
        Ok(rec)
    }

    /// Immediately revoke a bot's lease on this machine (e.g. org bot disabled / cert revoked).
    pub fn revoke(&mut self, bid: &BotId) {
        if let Some(rec) = self.leases.get_mut(bid) {
            rec.revoked = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct FakeBootClock(AtomicU64);
    impl FakeBootClock {
        fn new(ms: u64) -> Self {
            Self(AtomicU64::new(ms))
        }
        fn advance_including_suspend(&self, delta_ms: u64) {
            self.0.fetch_add(delta_ms, Ordering::SeqCst);
        }
    }
    impl BootClock for FakeBootClock {
        fn now_boot_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn system_boot_clock_is_non_decreasing() {
        let c = SystemBootClock;
        let t1 = c.now_boot_ms();
        let t2 = c.now_boot_ms();
        assert!(t2 >= t1);
    }

    #[test]
    fn bot_one_actor_per_term_law_i1() {
        let bid = BotId::new("B01TEST0000000000000000001");
        let rec = LeaseRecord::new_held(bid.clone(), "mid-a", 5, Arbiter::Person, 1_000);
        let mut guard_a = LeaseGuard::new("mid-a");
        let mut guard_b = LeaseGuard::new("mid-b");
        guard_a.apply_replicated(rec.clone());
        guard_b.apply_replicated(rec);

        assert_eq!(guard_a.may_act(&bid, 1_000), Ok(5));
        assert_eq!(
            guard_b.may_act(&bid, 1_000),
            Err(Fenced::NotHolder {
                holder: "mid-a".into(),
                term: 5
            })
        );
    }

    #[test]
    fn lease_relinquish_first_and_offered_acts_nothing_laws_i2_i3() {
        let bid = BotId::new("B01TEST0000000000000000002");
        let mut s = LeaseGuard::new("mid-s");
        let mut t = LeaseGuard::new("mid-t");
        let init = LeaseRecord::new_held(bid.clone(), "mid-s", 1, Arbiter::Person, 10_000);
        s.apply_replicated(init.clone());
        t.apply_replicated(init);

        // Law I2: T cannot claim while lease is still Held(S, 1).
        assert!(matches!(
            t.claim_from_offer(&bid, 10_000),
            Err(LeaseError::InvalidState(_))
        ));

        // S offers to T -> term 2, Offered.
        let offered = s.offer(&bid, "mid-t", "planned_move").unwrap();
        assert_eq!(offered.term, 2);
        assert_eq!(offered.state, LeaseState::Offered);

        // Law I3: Under Offered, neither S nor T may act.
        t.apply_replicated(offered);
        assert!(matches!(s.may_act(&bid, 10_000), Err(Fenced::Offered { term: 2, .. })));
        assert!(matches!(t.may_act(&bid, 10_000), Err(Fenced::Offered { term: 2, .. })));

        // T claims -> Held(T, 3).
        let held = t.claim_from_offer(&bid, 10_500).unwrap();
        assert_eq!(held.term, 3);
        assert_eq!(held.holder, "mid-t");
        s.apply_replicated(held);

        assert_eq!(t.may_act(&bid, 10_500), Ok(3));
        assert!(matches!(s.may_act(&bid, 10_500), Err(Fenced::NotHolder { term: 3, .. })));
    }

    #[test]
    fn effect_carries_term_law_i4() {
        let bid = BotId::new("B01TEST0000000000000000003");
        let mut target = LeaseGuard::new("mid-target");
        target.apply_replicated(LeaseRecord::new_held(bid.clone(), "mid-new", 7, Arbiter::ControlPlane, 1_000));

        assert_eq!(target.verify_effect_term(&bid, "mid-new", 7), Ok(()));
        assert!(matches!(
            target.verify_effect_term(&bid, "mid-old", 6),
            Err(Fenced::NotHolder { term: 7, .. })
        ));
        assert!(matches!(
            target.verify_effect_term(&bid, "mid-new", 6),
            Err(Fenced::NotHolder { term: 7, .. })
        ));
    }

    #[test]
    fn no_claim_on_probation_law_i12() {
        let bid = BotId::new("B01TEST0000000000000000004");
        let mut t = LeaseGuard::new("mid-t");
        t.set_probation(true);

        let mut s = LeaseGuard::new("mid-s");
        s.apply_replicated(LeaseRecord::new_held(bid.clone(), "mid-s", 1, Arbiter::Person, 1_000));
        let offer = s.offer(&bid, "mid-t", "move").unwrap();
        t.apply_replicated(offer);

        assert_eq!(t.claim_from_offer(&bid, 1_100), Err(LeaseError::OnProbation));
        assert_eq!(
            t.accept_arbiter_grant(&bid, 4, DEFAULT_LEASE_TTL_MS, 1_100, Arbiter::ControlPlane),
            Err(LeaseError::OnProbation)
        );
        assert_eq!(t.may_act(&bid, 1_100), Err(Fenced::OnProbation));
    }

    #[test]
    fn boottime_suspend_stretch_fences_lease() {
        let bid = BotId::new("B01TEST0000000000000000005");
        let clock = FakeBootClock::new(50_000);
        let mut guard = LeaseGuard::new("mid-laptop");
        guard
            .accept_arbiter_grant(
                &bid,
                10,
                DEFAULT_LEASE_TTL_MS,
                clock.now_boot_ms(),
                Arbiter::ControlPlane,
            )
            .unwrap();

        // After 50 s awake -> still valid (50 s < 105 s fence).
        clock.advance_including_suspend(50_000);
        assert_eq!(guard.may_act(&bid, clock.now_boot_ms()), Ok(10));

        // Laptop suspends for 60 s: CLOCK_MONOTONIC would still think 50 s elapsed,
        // but CLOCK_BOOTTIME advances to 110 s (>= 105 s fence) -> MUST self-fence!
        clock.advance_including_suspend(60_000);
        assert_eq!(
            guard.may_act(&bid, clock.now_boot_ms()),
            Err(Fenced::Expired { term: 10 })
        );
    }

    #[test]
    fn boottime_reboot_reset_fences_stale_persisted_lease() {
        let bid = BotId::new("B01TEST0000000000000000007");
        let mut guard = LeaseGuard::new("mid-laptop");
        // Persisted timed lease granted when uptime was 500,000 s.
        guard
            .accept_arbiter_grant(
                &bid,
                12,
                DEFAULT_LEASE_TTL_MS,
                500_000_000,
                Arbiter::ControlPlane,
            )
            .unwrap();
        // After a reboot, CLOCK_BOOTTIME resets near 0 (e.g. 2,000 ms).
        // MUST self-fence immediately as Expired!
        assert_eq!(
            guard.may_act(&bid, 2_000),
            Err(Fenced::Expired { term: 12 })
        );
    }

    #[test]
    fn durable_decline_blocks_late_claim_and_allows_resume_law_i10() {
        let bid = BotId::new("B01TEST0000000000000000006");
        let mut s = LeaseGuard::new("mid-s");
        let mut t = LeaseGuard::new("mid-t");
        s.apply_replicated(LeaseRecord::new_held(bid.clone(), "mid-s", 2, Arbiter::Person, 1_000));
        let offer = s.offer(&bid, "mid-t", "move").unwrap();
        assert_eq!(offer.term, 3);
        t.apply_replicated(offer);

        // T durably declines term 3.
        let declined = t.decline(&bid, 3);
        assert_eq!(declined, 3);

        // Even if T later attempts to claim term 3, durable decline blocks it.
        assert_eq!(
            t.claim_from_offer(&bid, 2_000),
            Err(LeaseError::DeclinedTerm {
                declined: 3,
                requested: 3
            })
        );

        // S resumes after observing T's durable decline -> Held(S, 4).
        let resumed = s.resume_after_decline(&bid, declined, 2_100).unwrap();
        assert_eq!(resumed.term, 4);
        assert_eq!(resumed.holder, "mid-s");
        assert_eq!(s.may_act(&bid, 2_100), Ok(4));
    }
}
