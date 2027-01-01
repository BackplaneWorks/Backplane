import Foundation

var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") {
    if cond { passed += 1 }
    else { failed += 1; print("FAIL \(name): got \(got)") }
}

// Parse wrapped result payload with all sections populated.
let payload: [String: Any] = [
    "result": [
        "enabled": true,
        "soloCalendar": true,
        "rhythm": "manual",
        "pendingCount": 2,
        "pillars": [
            ["id": "p1", "title": "Ship rev B sensor board", "detail": "Finalize bring-up and DFM.", "openDecisions": 1],
            ["title": "Firmware telemetry", "detail": "Low-power sleep verified.", "openDecisions": 0],
        ],
        "decisions": [
            [
                "id": "d1",
                "urgency": "overdue",
                "kindLabel": "Fab release",
                "dueLabel": "Overdue 2h",
                "title": "Release 10-unit SMT batch",
                "context": "Gerbers and BOM passed DRC.",
                "guardrailNote": "External fab order requires sign-off.",
                "stagedAction": [
                    "type": "fab_release",
                    "order_id": "ORD-4012",
                    "summary": "4-layer ENIG rev B",
                ],
            ],
            [
                "id": "d2",
                "urgency": "normal",
                "kindLabel": "Email",
                "dueLabel": "Today",
                "title": "Reply to enclosure vendor",
                "context": "Confirm tolerance on USB-C cutout.",
                "stagedAction": [
                    "type": "email_draft",
                    "to": ["vendor@example.com"],
                    "subject": "Rev B cutout tolerance",
                    "body": "  Please hold +/- 0.1 mm on the front bezel opening.  ",
                ],
            ],
        ],
        "radar": [
            ["id": "r1", "source": "project", "title": "Display housing", "reason": "Idle 5d", "context": "Waiting on tolerance reply."],
            ["id": "r2", "source": "commitment", "title": "Thermal report", "reason": "Due tomorrow", "context": "Needs final soak chart."],
        ],
        "morningBrief": [
            "summary": "Two items need sign-off; bring-up is on track.",
            "topMovers": [
                ["kind": "Decision", "detail": "2h", "title": "Release SMT batch", "pillarTitle": "Ship rev B sensor board"],
            ],
        ],
        "eodSweep": [
            "id": "eod-1",
            "summary": "Three milestones landed today.",
            "shipped": [
                ["project": "Power module", "title": "Input protection verified"],
                ["project": "", "title": "Updated test fixtures"],
            ],
            "overnightProposals": [
                ["id": "ov-1", "launchedThreadId": "", "title": "Run full DRC sweep", "prompt": "Check clearances across all revisions."],
                ["id": "ov-2", "launchedThreadId": "t-99", "title": "Benchmark sleep current", "prompt": "Measure standby draw."],
            ],
        ],
    ]
]

let snap = HomeFocusSnapshot.parse(reply: payload)
check(snap.enabled && snap.soloCalendar && snap.rhythm == "manual" && snap.pendingCount == 2, "root fields", snap)
check(snap.pillars.count == 2 && snap.pillars[0].index == 1 && snap.pillars[1].id == "pillar-1", "pillars parsed", snap.pillars)
check(snap.decisions.count == 2, "decisions count")
check(snap.decisions[0].isUrgent && !snap.decisions[1].isUrgent, "decision urgency")
check(snap.decisions[0].staged?.head == "Release ORD-4012 · 4-layer ENIG rev B" && snap.decisions[0].staged?.symbol == "shippingbox", "fab staged preview", snap.decisions[0].staged as Any)
check(snap.decisions[1].staged?.head == "Draft to vendor@example.com · Rev B cutout tolerance", "email staged head", snap.decisions[1].staged as Any)
check(snap.decisions[1].staged?.prose == "Please hold +/- 0.1 mm on the front bezel opening.", "email staged prose trimmed", snap.decisions[1].staged as Any)

// Radar action ordering: Idle prioritizes delegate; non-idle prioritizes resume.
check(snap.radar.count == 2, "radar count")
check(snap.radar[0].isIdle && snap.radar[0].primaryAction == "delegate" && snap.radar[0].secondaryAction == "resume", "idle radar actions", snap.radar[0])
check(!snap.radar[1].isIdle && snap.radar[1].primaryAction == "resume" && snap.radar[1].secondaryAction == "delegate", "non-idle radar actions", snap.radar[1])

// Morning brief & EOD sweep.
check(snap.morningBrief?.topMovers.count == 1 && snap.morningBrief?.topMovers[0].index == 1, "morning brief movers")
check(snap.eodSweep?.shipped.map(\.displayLabel) == ["Power module · Input protection verified", "Updated test fixtures"], "shipped labels")
check(snap.eodSweep?.overnightProposals.map(\.isLaunched) == [false, true], "overnight launched flags")

// Calendar invite & PR staged previews.
let cal = HomeFocusSnapshot.parseStagedPreview(["type": "calendar_invite", "summary": "Design review", "when": "Thu 14:00", "attendees": ["alex@example.com", "sam@example.com"]])
check(cal?.head == "Invite: Design review · Thu 14:00" && cal?.prose == "Guests: alex@example.com, sam@example.com" && cal?.symbol == "calendar", "calendar preview", cal as Any)
let pr = HomeFocusSnapshot.parseStagedPreview(["type": "approve_pr", "url": "https://example.com/pr/42"])
check(pr?.head == "https://example.com/pr/42" && pr?.symbol == "checkmark.seal", "pr preview", pr as Any)
check(HomeFocusSnapshot.parseStagedPreview(["type": "unknown"]) == nil, "unknown staged type returns nil")

// JSON Data parsing fallback (flat without result wrapper).
let flatJSON = Data(#"{"enabled":true,"rhythm":"","pillars":[],"decisions":[],"radar":[]}"#.utf8)
let flat = HomeFocusSnapshot.parse(jsonData: flatJSON)
check(flat?.enabled == true && flat?.rhythm == "adaptive", "flat json default rhythm", flat as Any)

// Sentence-case heading normalization (Latin ALL-CAPS -> sentence case; CJK untouched).
check(HomeFocusSnapshot.sectionHeading("DECISIONS WAITING ON YOU") == "Decisions waiting on you", "en sentence case")
check(HomeFocusSnapshot.sectionHeading("DECISIONES PENDIENTES DE TI") == "Decisiones pendientes de ti", "es sentence case")
check(HomeFocusSnapshot.sectionHeading("承認待ちの判断事項") == "承認待ちの判断事項", "ja untouched")
check(HomeFocusSnapshot.sectionHeading("Morning Brief") == "Morning Brief", "mixed case untouched")

print("home focus model: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
