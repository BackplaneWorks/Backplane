---
name: manufacturing-review
description: "Follow when asked to review a project for manufacturing or order readiness."
---

# manufacturing-review

Review for fab rejection/query risks (not circuit design). **Read-only: change nothing.** Call the manufacturer **"the fab"** (never by brand), except **SendCutSend** for SendCutSend parts. Run all checks short and in the foreground.

1. Run `design_review` (`scope: "order"`), then `scope: "judged"`, recording datasheet checks via `design_review_judged`.
2. PCB DRC vs live `fab_profile` limits (source & date, never memory; `action: "drc"` writes project rules):
   - Under free limit, within paid tier → note extra cost (not error).
   - Under both → must change.
   - Between fab limit and `recommended` → note (`"meets the fab's 0.2 mm, under recommended 0.3 mm"`), not must-change.
3. BOM & PCB: every BOM line has an MPN in stock for **fab assembly** (`pcbparts`; prefer basic/preferred, name extended, flag warehouse stock with zero/unconfirmed assembly/reel stock); prefer single-sided assembly; check asymmetric footprint origins/rotations (RF, USB-C, headers) & `B.Cu` mirroring; closed outline.
4. Mechanical & `.fab.json`: every part to order has a current `.fab.json`, and check each ordered part's options against its kind in `fab-spec`. Printed walls ≥1.0 mm (≥0.8 mm SLA); sheet metal flange ≥4t, holes ≥1t from bend; CNC inside R ≥1 mm, no undercuts. SendCutSend (`sendcutsend` block): run `scs.py dfm <fab-file>` (live specs), cite failed rule sources, flag stale if part hash ≠ `dfm.source_sha256`.
   - **Unsupported options** (e.g. via fill, controlled impedance, custom stackup unavailable in Buy it): report as **blocker** and preserve requirement—never drop, switch board kind, or invent keys.
5. Write per-part findings to `.backplane/review.md`, call `order_review` (`action: "record"`, `verdict: "ok"|"issues"`, 1-line summary, concise 1-line `issues` e.g. `"Shade: walls 0.6 mm, need 0.8 for SLA"`), and end with that list + link to `.backplane/review.md`.
