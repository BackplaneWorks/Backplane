# ADE & Persistent Agent Sidebar Benchmark

An objective 1–10 comparative benchmark of current Agentic Development Environment (ADE) and persistent-agent sidebars, evaluated specifically for **multi-project hardware + software work** (40–50+ concurrent projects, multi-week physical-world waits such as PCB fab, parts shipments, 3D prints, bench tests, and client reviews, alongside fast software threads, multi-agent swarms, and persistent bots).

This benchmark serves two purposes:
1. Establish what works best in the current state of the art (T3 Code, Grok Bot, Codex App, Claude Code, Cursor Agents, Devin, OpenHands) and where software-only assumptions break down for hardware.
2. Provide a fixed, objective rubric to score Backplane's **BEFORE** baseline (`origin/main`) and every **AFTER** hillclimb round until Backplane reaches **≥ 9.5 / 10** across GPUI, Web, iOS, and Android.

---

## Evaluation Rubric (1–10 per dimension)

| # | Dimension | What 10/10 looks like |
|---|---|---|
| **D1** | **Next-action clarity (< 2s)** | Unmistakable top-of-rail signal for what needs *human* action right now, ordered by urgency (approval → question → failed → due external check-in), plus a distinct unread-review vs. read-done cue so finished work never gets missed. |
| **D2** | **Long-horizon hardware memory** | Projects waiting weeks on the outside world (fab, parts, 3D print, bench test, client review) live in a dedicated, calm, ETA-sorted state — auto-populated from placed orders, never clogging the active bench, never silently rotting in a 14-day archive, and re-surfacing cleanly when due. |
| **D3** | **Staleness & settle ergonomics** | Old/idle items visually read as old without cluttering fresh items; ready-to-settle projects and threads clear in one reversible press (individual + batch sweep) so the sidebar stays trustworthy as working memory. |
| **D4** | **Calm / signal-to-noise (50+ projects)** | Under 50 concurrent projects, swarms, and bots, the rail stays within a tight always-open section budget (≤ 5 open sections), zero ambiguous badges, and zero dashboard bloat. |
| **D5** | **Keyboard & triage velocity** | Instant `Cmd/Ctrl+K` jump across projects/threads/swarms/machines, 1-click inline triage (`Settle`, `Snooze`, `Resume`, `+3d`), and zero unnecessary modal detours. |
| **D6** | **Cross-client coherence** | One server-driven presenter contract rendered with full feature and visual parity across Desktop (GPUI), Web, iOS, and Android — dumb clients, zero divergent logic. |

---

## Comparative Scorecard (1–10)

| System | D1 Next-Action | D2 HW Memory | D3 Staleness / Settle | D4 Calm (50+ proj) | D5 Velocity | D6 Cross-Client | **Overall** |
|---|---:|---:|---:|---:|---:|---:|---:|
| **T3 Code** *(Sidebar V2 + `boringSidebar`)* | 7.5 | 3.0 | 8.5 | 6.5 | 8.5 | 5.0 | **6.5** |
| **Backplane (BEFORE, `origin/main` verified)** | 6.5 | 1.5 | 3.0 | 5.5 | 7.0 | 8.0 | **5.3** |
| **Grok Bot** *(Agent Teams + Projects)* | 8.0 | 3.5 | 4.5 | 6.0 | 6.5 | 7.5 | **6.0** |
| **Claude Code** *(Desktop Code Tab + Projects)* | 6.5 | 3.0 | 5.0 | 6.0 | 7.5 | 6.5 | **5.8** |
| **Cursor Agents** *(Cloud / Mission Control)* | 7.5 | 2.0 | 6.0 | 6.0 | 7.5 | 5.5 | **5.8** |
| **Cognition Devin** *(Sessions Home)* | 6.5 | 2.0 | 5.0 | 5.5 | 6.0 | 5.5 | **5.1** |
| **OpenAI Codex App** *(Command Center)* | 6.0 | 2.5 | 4.5 | 5.0 | 6.5 | 5.5 | **5.0** |
| **OpenHands** *(Agent Canvas)* | 4.5 | 2.0 | 3.5 | 4.5 | 5.5 | 4.5 | **4.1** |

*Note: Backplane BEFORE scores are verified against real GPUI and Web dense-workload screenshots (`build/gpui/shots/sidebar-hillclimb/before-{dark,light}-sidebar.png` and `before-web-{dark,light}-sidebar-p{1,2}.png`, 40 projects, 4 asks, 6 running, 6 hardware waits).*

---

## System-by-System Takeaways

### 1. T3 Code (6.5 / 10)
- **What works brilliantly:** Sidebar V2 proved that an **inbox-first top** beats deep static project trees for agentic work. Active threads surface as live cards; **Settle** collapses finished work out of working memory; **Snooze** defers until a time or external event (PR update, usage reset); `Cmd+K` and `Cmd+1–9` make triage fast.
- **Key lesson (`boringSidebar`):** T3 Code had to add an opt-in project-grouped mode because a pure flat inbox breaks down once an engineer juggles many concurrent repositories. A hybrid — inbox top + bounded project bench below — is strictly stronger.
- **Where it breaks for hardware:** Built around 10-minute coding threads that merge or auto-settle in hours. A board waiting 10 days at the fab is neither active nor settled, and auto-settling it makes it vanish.

### 2. Grok Bot (6.0 / 10)
- **What works brilliantly:** Clean **3-tier attention grammar** — *Needs attention* (blocking approval/question/handoff), *Working* (live execution), and *Unread activity* (finished result waiting for human review, cleared on open with manual mark-unread). Anchoring a persistent coordinator at the top and re-surfacing timed-out gates keeps trust high.
- **Where it breaks for hardware:** Approval timeouts are measured in minutes, and flat bot-contact / custom-section lists do not model multi-week physical-world waits or 50-project staleness.

### 3. Claude Code — Desktop & Web (5.8 / 10)
- **What works:** Dedicated Code tab isolates engineering work from casual chats; Projects coordinate parallel sub-threads with an Overview pane for finished work and PRs; `Ctrl+O` density cycling and `Cmd+;` side chats reduce context pollution.
- **Gaps:** No explicit 1-click settle/snooze lifecycle, no bounded active bench for 50 projects, and no external hardware wait tracking.

### 4. Cursor Agents — Cloud / Mission Control (5.8 / 10)
- **What works:** Unified multi-source feed (local, cloud VMs, Slack, GitHub, Linear) with crisp triage badges (`running`, `waiting for input`, `test failed`, `ready for PR`) and frictionless resolution actions (`Create PR`, `Apply Locally`).
- **Gaps:** Strictly software/PR-oriented; no multi-week physical-world wait state and not structured around 50 concurrent heterogeneous projects.

### 5. Cognition Devin (5.1 / 10)
- **What works:** Notification drawer ("You're all caught up"), parent-child Managed Devins trees, and side chats.
- **Gaps:** Session-centric rather than project-lifecycle-centric; no hardware wait primitive or staleness/settle sweep.

### 6. OpenAI Codex App (5.0 / 10)
- **What works:** Clear project containers with parallel threads and custom collapsible sections.
- **Gaps:** Visual fatigue at high project/thread counts (hard to distinguish project headers from nested threads), no top-level cross-project Needs-you queue, no staleness or hardware wait model.

### 7. OpenHands (4.1 / 10)
- **What works:** Clean resizable rail + mobile drawer, hover tooltips with metadata.
- **Gaps:** Flat conversation panel lacks prioritized attention tiers, settle/snooze ergonomics, and multi-project hardware memory.

### 8. Backplane BEFORE — `origin/main` (5.3 / 10, screenshot-verified)
- **Strengths already in place:** Hybrid inbox top (`Needs you` / `Running` / `Recently finished`) + bounded 8-slot `Recent` bench + folded `All projects` & `Quiet`; 1-click thread Settle & Snooze; single Rust presenter (`present/sections.rs`) driving GPUI, Web, iOS, and Android.
- **Verified visual gaps blocking 9.5+ / 10 (from `before-{dark,light}-sidebar.png`):**
  1. **Hardware waits are invisible (D2 = 1.5):** Of 6 hardware projects waiting on the outside world, 5 are buried inside folded `All projects 17` / `Quiet 15` (including a boards-arrived bench test). The 1 visible fab order sits inside `RUNNING` badged `"Waiting · 6d"` right beside a 3h CI watch.
  2. **Page 1 has zero projects (D4 = 5.5):** `RUNNING 6` burns ~480px on 2–3 line rows for agents that don't need human action, pushing `RECENTLY FINISHED` and the entire project bench below the 900px fold.
  3. **Unread finished work is hidden (D1 = 6.5):** `RECENTLY FINISHED 6` is folded shut behind a grey caret with the same visual weight as `SNOOZED 1`; read and unread results are indistinguishable.
  4. **Zero project staleness or settle cues (D3 = 3.0):** Bench rows show bare boxed digits (`[1]`, `[2]`), no age, and no settle affordance; 32 of 40 projects sit in two folds with no reason or sweep path.
  5. **Duplicate coordinator rows (D4):** The top coordinator bot appears simultaneously in the header (`working`), in `RUNNING`, and in `CHATS`.

---

## Hillclimb Target & Round Log

Target architecture synthesized from SOTA + Backplane's hardware/software reality:
- **Top 3 = Grok Bot's 3-tier attention loop:** `Needs you` (Act: approval > question > failed > due-wait with inline `Resume` / `+3d`) → `Running` (Watch: `Background` / `Limit` badges, zero word collision) → `Recently finished` (Review: unread marked & sorted first, read dimmed, 1-click Settle).
- **Physical-world `Waiting` = T3 Code Snooze generalized:** Unifies snoozed threads + waiting projects (`fab | parts | print | review | test | other`), auto-populated from placed orders (`order.wait.*`), auto-cleared on new turns, leaves the 8-slot `Recent` bench, folded by default with a next-due header summary (`Waiting 6 · Fab Dec 12`).
- **Calm 2-second scan & settle ladder:** Project age shown only at `≥ 3d`; `settleReady` (idle `≥ 7d`, nothing live/needing/waiting, not pinned) gets 1-click hover/swipe settle + `Recent` header `"N to settle"` reversible sweep.

### Round-by-Round Scoring

| Round | Date | D1 | D2 | D3 | D4 | D5 | D6 | **Overall** | Evidence / Notes |
|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| **BEFORE** (`origin/main`) | 2026-12-03 | 6.5 | 1.5 | 3.0 | 5.5 | 7.0 | 8.0 | **5.3** | Verified on GPUI + Web BEFORE shots (`before-{dark,light}-sidebar.png`, `before-web-{dark,light}-sidebar-p{1,2}.png`) |
| **Round 1** (Web) | 2026-12-03 | 8.0 | 8.0 | 5.0 | 6.5 | 7.5 | 8.5 | **7.3** | +2.0 over BEFORE (now #1 vs all ADEs). `after-r1-web-{dark,light}-sidebar-p{1,2}.png`. NOT GO: R2-1 page-1 budget (due-wait 3-line/filled-blue buttons, folded Recently finished uncapped at 8, failed rows 4 lines), R2-2 no double-listing (due waits in both Needs you & Waiting; fab order in Running & Waiting), R2-3 order by whose move (`Needs you → Running → Waiting → Recently finished`), R2-4 `All projects` head `"N idle · Settle N"` + `Quiet` summary, R2-5 snoozed clock glyph + `Other` tag. |
| **Round 2** (GPUI) | 2026-12-03 | 9.0 | 9.0 | 8.0 | 8.0 | 8.0 | 8.5 | **8.4** | +3.1 over BEFORE (`after-r2-gpui-{dark,light}-sidebar.png`). Q1 PASS (1s), Q2/Q3 HALF. Needs G1 parity with Web R2 (`B1`–`B5`). |
| **Round 2** (Web) | 2026-12-03 | 9.5 | 9.5 | 9.0 | 9.0 | 8.5 | 8.5 | **9.0** | +3.7 over BEFORE (`after-r2-web-{dark,light}-sidebar-p{1,2}.png`, `-411.png`). Q1/Q2/Q3 all PASS; single left rail, Page 1 fits Me → Agents → World → Results → Pinned. Remaining for ≥ 9.5: G1 GPUI parity with Web R2, G2 Approve red badge + bench wait chip + `"New results"` title parity, G3 `Ctrl+K` lifecycle commands (`Waiting on`, `Resume`, `Settle idle`), G4 proof shots (open `All projects` with `age`, Undo bar after `Settle 5`, `Waiting on ›` menu). |
| **Round 3** (GPUI + Web, landed) | 2026-12-03 | 9.5 | 9.5 | 9.5 | 9.3 (GPUI) / 9.5 (Web) | 9.5 | 9.0 | **9.4** (9.5 for desktop + web) | All three acceptance questions PASS on both (`after-r3-gpui-{dark,light}-sidebar.png`, `after-r3-web-*`, proof shots `after-r3-gpui-proof-sheet.png`, `after-r3-web-proof-*.png`). The missing tenth is named: the phone apps are code-complete and catalog-gated but not picture-verified (cross-client 9.0), and the desktop's permanent `+ bot` / `+ room` rows keep Waiting's last row off the first screen (calm 9.3). |
