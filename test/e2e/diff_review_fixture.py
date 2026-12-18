#!/usr/bin/env python3
"""A project with a messy diff for the Diff page's screenshots and e2e (scripts/diff-review-shot.sh, scripts/web-diff-review-shots.mjs):
a repository with one commit, the thread's first checkpoint on it, then work on top: a Rust file with three hunks (one of them staged,
one with half its lines staged), a TypeScript file with very long lines, a JSON file on one long line, a new file, a deleted file and a
file with no newline at its end. Usage: diff_review_fixture.py PROJECT_DIR THREAD_ID"""
import base64, os, subprocess, sys

root, thread = sys.argv[1], sys.argv[2]
ENV = {**os.environ, "GIT_AUTHOR_NAME": "f", "GIT_AUTHOR_EMAIL": "f@x", "GIT_COMMITTER_NAME": "f", "GIT_COMMITTER_EMAIL": "f@x", "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
def git(*a): subprocess.run(["git", *a], cwd=root, env=ENV, check=True, stdout=subprocess.DEVNULL)
def write(rel, text):
    p = os.path.join(root, rel); os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, "w", newline="") as f: f.write(text)

MOTOR = '''//! Motor controller firmware: PWM, current sense and the fault latch.
use core::sync::atomic::{AtomicU32, Ordering};

/// Duty cycle in 1/1000ths, clamped to the safe range.
pub const MAX_DUTY: u32 = 950;
static FAULTS: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State { Idle, Running { duty: u32 }, Fault(&'static str) }

pub fn step(state: State, current_ma: u32) -> State {
    match state {
        State::Running { duty } if current_ma > 4_200 => {
            FAULTS.fetch_add(1, Ordering::Relaxed);
            State::Fault("over-current")
        }
        State::Running { duty } => State::Running { duty: duty.min(MAX_DUTY) },
        other => other,
    }
}

/// The timer's reload value for a PWM frequency, center-aligned.
pub fn reload(f_pwm: u32) -> u32 {
    170_000_000 / (2 * f_pwm)
}

pub fn duty_to_compare(duty: u32, reload: u32) -> u32 {
    // 1/1000ths of the period
    duty * reload / 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_current_latches() {
        assert_eq!(step(State::Running { duty: 400 }, 5_000), State::Fault("over-current"));
    }

    #[test]
    fn duty_is_clamped() {
        assert_eq!(step(State::Running { duty: 999 }, 100), State::Running { duty: 950 });
    }
}
'''
PANEL = '''import { h, mount } from "./dom";
import type { Reading } from "./types";

// The bench panel: one row per rail, its voltage and current, red when out of range.
export function panel(root: HTMLElement, rails: Reading[]): void {
  const rows = rails.map((r) => h("tr", { class: r.ok ? "" : "bad" }, h("td", {}, r.name), h("td", {}, r.volts.toFixed(2) + " V"), h("td", {}, r.amps.toFixed(3) + " A")));
  mount(root, h("table", { class: "rails" }, ...rows));
}

export function summary(rails: Reading[]): string {
  const bad = rails.filter((r) => !r.ok);
  return bad.length === 0 ? "all rails in range" : bad.map((r) => r.name).join(", ") + " out of range";
}
'''
LIMITS = '{"rails":[{"name":"24V","min":22.8,"max":25.2,"limit_ma":200},{"name":"5V","min":4.75,"max":5.25,"limit_ma":1500},{"name":"3V3","min":3.2,"max":3.4,"limit_ma":800}],"fault":{"over_current_ma":4200,"latch":true,"retry_after_ms":0},"pwm":{"frequency_hz":20000,"dead_time_ns":0,"mode":"center-aligned"}}\n'
OLD_NOTES = "# Bench notes\n\n- 24 V rail current-limited to 200 mA\n- gate drive looks clean on phase A\n"
VERSION = "0.3.0"

write("firmware/src/motor.rs", MOTOR)
write("bench/src/panel.ts", PANEL)
write("firmware/limits.json", LIMITS)
write("docs/bench-notes.md", OLD_NOTES)
write("firmware/VERSION", VERSION)
write(".gitignore", "target/\n")
git("init", "-q"); git("add", "-A"); git("commit", "-qm", "rev B")
# the thread's first checkpoint: what "since this thread began" compares with
ref = "refs/backplane/checkpoints/" + base64.urlsafe_b64encode(thread.encode()).decode().rstrip("=") + "/turn/0"
git("update-ref", ref, "HEAD")

# what goes into the index first: the constants hunk whole, and half of the step() hunk
staged = MOTOR.replace("pub const MAX_DUTY: u32 = 950;", "pub const MAX_DUTY: u32 = 940;\n/// Dead time between the high and low side, ns.\npub const DEAD_TIME_NS: u32 = 120;") \
    .replace("if current_ma > 4_200 =>", "if current_ma > OVER_CURRENT_MA =>")
write("firmware/src/motor.rs", staged); git("add", "firmware/src/motor.rs")
# then the rest of the work, unstaged
work = staged.replace("            State::Fault(\"over-current\")\n", "            log_fault(duty, current_ma);\n            State::Fault(\"over-current\")\n") \
    .replace("    170_000_000 / (2 * f_pwm)\n", "    // the timer counts up and down: one period is two reloads\n    TIMER_CLOCK_HZ / (2 * f_pwm.max(1))\n") \
    .replace("        assert_eq!(step(State::Running { duty: 999 }, 100), State::Running { duty: 950 });", "        assert_eq!(step(State::Running { duty: 999 }, 100), State::Running { duty: MAX_DUTY });\n        assert_eq!(step(State::Idle, 9_999), State::Idle, \"an idle bridge has no current to trip on\");")
write("firmware/src/motor.rs", work)
write("bench/src/panel.ts", PANEL
    .replace('h("td", {}, r.volts.toFixed(2) + " V"), h("td", {}, r.amps.toFixed(3) + " A")));', 'h("td", { title: `${r.min.toFixed(2)} to ${r.max.toFixed(2)} V` }, r.volts.toFixed(2) + " V"), h("td", { title: `limit ${r.limit_ma} mA` }, (r.amps * 1000).toFixed(0) + " mA"), h("td", {}, r.ok ? "" : describe(r))));')
    .replace('  return bad.length === 0 ? "all rails in range" : bad.map((r) => r.name).join(", ") + " out of range";', '  if (bad.length === 0) return `all ${rails.length} rails in range`;\n  return bad.map((r) => `${r.name} ${describe(r)}`).join("; ");')
    + '\nfunction describe(r: Reading): string {\n  if (r.volts < r.min) return `low by ${(r.min - r.volts).toFixed(2)} V`;\n  if (r.volts > r.max) return `high by ${(r.volts - r.max).toFixed(2)} V`;\n  return `over its ${r.limit_ma} mA limit`;\n}\n')
write("firmware/limits.json", LIMITS.replace('"over_current_ma":4200', '"over_current_ma":4500').replace('"dead_time_ns":0', '"dead_time_ns":120'))
write("firmware/VERSION", "0.4.0-rc1")
os.remove(os.path.join(root, "docs/bench-notes.md"))
write("docs/thermal-test.md", "# Thermal test\n\n68 °C on the bridge at 3 A after 10 minutes, no airflow.\n\n| Point | °C |\n|---|---|\n| Q1 | 68 |\n| Q4 | 66 |\n| L1 | 51 |\n")
