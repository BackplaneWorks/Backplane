import Foundation

// Deterministic, realistic made-up fixtures for iOS Home & navigation previews, stress tests (300 threads),
// and Wing 4 capture harnesses. Zero personal info, zero real machine names or paths (BRIEF.md Rule 6).
// Pure Foundation so standalone Swift unit tests and SwiftUI previews both share the exact same dataset.

enum HomePreviewFixtures {
    /// Fixed reference epoch (2027-01-01 18:40:00 UTC) so day buckets and relative timestamps are deterministic.
    static let referenceNowMs: Int = 1_798_828_800_000

    struct Dataset {
        let nowMs: Int
        let projects: [DProject]
        let threads: [DThread]
        let bots: [DBot]
        let rooms: [DRoom]
        let projectsJSON: Data
        let threadsJSON: Data
        let directoryJSON: Data
        let sectionsJSON: Data
        let shellSyncJSON: Data
    }

    /// Cached default 300-thread stress dataset for SwiftUI previews.
    static let stress300: Dataset = make(threadCount: 300)

    /// Smaller 24-thread dataset for fast lightweight previews.
    static let compact: Dataset = make(threadCount: 24)

    /// Build a deterministic dataset with `threadCount` total threads (minimum 24).
    static func make(threadCount: Int = 300, nowMs: Int = referenceNowMs) -> Dataset {
        let targetCount = max(24, threadCount)
        let projectSpecs = makeProjectSpecs(nowMs: nowMs)
        let botSpecs = makeBotSpecs()
        let roomSpecs = makeRoomSpecs()
        let threadSpecs = makeThreadSpecs(count: targetCount, projects: projectSpecs, bots: botSpecs, nowMs: nowMs)
        let sectionsObj = makeSectionsObject(projects: projectSpecs, threads: threadSpecs, rooms: roomSpecs)

        let projectsJSON = encodeJSON(projectSpecs)
        let threadsJSON = encodeJSON(threadSpecs)
        let directoryJSON = encodeJSON(["bots": botSpecs, "rooms": roomSpecs])
        let sectionsJSON = encodeJSON(sectionsObj)
        let shellSyncJSON = encodeJSON([
            "sub": 1,
            "seq": 42,
            "epoch": "fixture-v1",
            "unchanged": false,
            "projects": projectSpecs,
            "threads": threadSpecs,
            "sections": sectionsObj,
        ] as [String: Any])

        let decoder = JSONDecoder()
        let projects = (try? decoder.decode([DProject].self, from: projectsJSON)) ?? []
        let threads = (try? decoder.decode([DThread].self, from: threadsJSON)) ?? []
        let dir = try? decoder.decode(DDirectory.self, from: directoryJSON)

        return Dataset(
            nowMs: nowMs,
            projects: projects,
            threads: threads,
            bots: dir?.bots ?? [],
            rooms: dir?.rooms ?? [],
            projectsJSON: projectsJSON,
            threadsJSON: threadsJSON,
            directoryJSON: directoryJSON,
            sectionsJSON: sectionsJSON,
            shellSyncJSON: shellSyncJSON
        )
    }

    /// Build wire-format `DSearch` JSON matching `query` against the dataset's projects, threads, and message snippets.
    static func searchJSON(query: String, in dataset: Dataset? = nil) -> Data {
        let data = dataset ?? stress300
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !needle.isEmpty else {
            return encodeJSON(["threads": [], "projects": [], "messages": []] as [String: Any])
        }

        let matchedProjects = data.projects.filter {
            $0.title.lowercased().contains(needle) || $0.root.lowercased().contains(needle)
        }
        let matchedThreads = data.threads.filter {
            $0.title.lowercased().contains(needle) || $0.preview.lowercased().contains(needle)
        }.prefix(25)

        let projectTitles = Dictionary(uniqueKeysWithValues: data.projects.map { ($0.id, $0.title) })
        let messageHits: [[String: Any]] = matchedThreads.prefix(12).enumerated().map { idx, t in
            let snippet = t.preview.isEmpty ? t.title : "\(t.title) — \(t.preview)"
            return [
                "thread": t.id,
                "title": t.title,
                "project": projectTitles[t.project] ?? "",
                "msg": "m-hit-\(idx + 1)",
                "role": idx % 2 == 0 ? "assistant" : "user",
                "text": snippet,
                "at": t.updatedAt,
            ]
        }

        let encoder = JSONEncoder()
        let encProjects = (try? JSONSerialization.jsonObject(with: encoder.encode(matchedProjects))) ?? []
        let encThreads = (try? JSONSerialization.jsonObject(with: encoder.encode(Array(matchedThreads)))) ?? []

        return encodeJSON([
            "projects": encProjects,
            "threads": encThreads,
            "messages": messageHits,
        ] as [String: Any])
    }

    /// Decoded `DSearch` result for `query` against the dataset.
    static func search(query: String, in dataset: Dataset? = nil) -> DSearch {
        let raw = searchJSON(query: query, in: dataset)
        return (try? JSONDecoder().decode(DSearch.self, from: raw))
            ?? (try! JSONDecoder().decode(DSearch.self, from: Data("{}".utf8)))
    }

    /// Realistic sample entries (approval card, tool call, code/table markdown, error note) for previewing a selected thread.
    static func sampleEntriesJSON(for threadId: String, nowMs: Int = referenceNowMs) -> Data {
        let m = 60_000
        let entries: [[String: Any]] = [
            [
                "id": "\(threadId)-e1",
                "kind": "user",
                "text": "Check connector clearance and differential pair impedance across the 4-layer USB-C PD mezzanine board revision C before we cut Gerbers.",
                "at": nowMs - 14 * m,
                "live": false,
            ],
            [
                "id": "\(threadId)-e2",
                "kind": "tool",
                "text": "kicad-cli pcb drc --severity-all --format json power-rev-c.kicad_pcb",
                "at": nowMs - 12 * m,
                "live": false,
                "tool": [
                    "name": "Shell",
                    "summary": "DRC check on power-rev-c.kicad_pcb (0 errors, 2 silkscreen warnings)",
                    "state": "done",
                ],
            ],
            [
                "id": "\(threadId)-e3",
                "kind": "assistant",
                "text": "Measured J1 USB-C receptacle keepout and D+/D- 90 ohm differential pair:\n\n| Net | Target | Routed | Margin |\n| --- | --- | --- | --- |\n| USB_DP/DM | 90 Ω | 89.4 Ω | +0.6% |\n| VBUS_20V | 5.0 A | 2 oz, 2.4 mm | +18% |\n\n```sh\nkicad-cli pcb export gerbers --layers F.Cu,In1.Cu,In2.Cu,B.Cu power-rev-c.kicad_pcb\n```\n\nReady to export fabrication outputs once you approve the shell command.",
                "at": nowMs - 9 * m,
                "live": false,
            ],
            [
                "id": "\(threadId)-e4",
                "kind": "ask",
                "text": "Approve Gerber and drill export for PowerBoard Rev C?",
                "at": nowMs - 3 * m,
                "live": false,
                "ask": [
                    "id": "ask-\(threadId)-1",
                    "state": "open",
                    "kind": "approval",
                    "head": "Run command",
                    "question": "Export 4-layer Gerbers, drill files, and centroid CSV to mfg/rev-c/.",
                    "options": [
                        ["id": "allow", "label": "Approve", "description": "Run export and attach verification renders"],
                        ["id": "deny", "label": "Decline", "description": "Hold export until silkscreen warnings are fixed"],
                    ],
                ],
            ],
        ]
        return encodeJSON(entries)
    }

    static func sampleEntries(for threadId: String, nowMs: Int = referenceNowMs) -> [DEntry] {
        (try? JSONDecoder().decode([DEntry].self, from: sampleEntriesJSON(for: threadId, nowMs: nowMs))) ?? []
    }

    // MARK: - Private Builders

    private static func encodeJSON(_ obj: Any) -> Data {
        (try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys])) ?? Data("{}".utf8)
    }

    private static func makeProjectSpecs(nowMs: Int) -> [[String: Any]] {
        let h = 3_600_000
        let d = 86_400_000
        return [
            [
                "id": "p-power-revc",
                "key": "github.com/acme-hw/power-board",
                "title": "PowerBoard Rev C",
                "root": "/home/user/hw/power-board",
                "threadCount": 58,
                "settledCount": 34,
                "updatedAt": nowMs - 2 * 60_000,
                "waiting": 3,
                "icon": "bolt",
                "css": "#1f6fd1",
                "also": "also on bench-01",
                "runsOn": "runs on this machine",
                "newOn": [
                    ["value": "p-power-revc", "label": "New thread on this machine", "away": false],
                    ["value": "m1~p-power-revc", "label": "New thread on bench-01", "away": false],
                ],
            ],
            [
                "id": "p-flight-ctrl",
                "key": "github.com/acme-hw/flight-ctrl",
                "title": "FlightCtrl STM32",
                "root": "/home/user/fw/flight-ctrl",
                "threadCount": 52,
                "settledCount": 29,
                "updatedAt": nowMs - 5 * 60_000,
                "waiting": 2,
                "icon": "cpu",
                "css": "#1c8550",
                "also": "",
                "runsOn": "runs on this machine",
                "newOn": [],
            ],
            [
                "id": "p-enclosure-cnc",
                "key": "github.com/acme-hw/enclosure-cnc",
                "title": "Enclosure CNC",
                "root": "/home/user/mech/enclosure-cnc",
                "threadCount": 41,
                "settledCount": 22,
                "updatedAt": nowMs - 18 * 60_000,
                "waiting": 1,
                "icon": "cube",
                "css": "#9a6700",
                "mark": ["name": "lab-host", "short": "lab", "away": false, "label": "on lab-host", "runs": "runs on lab-host"],
                "also": "",
                "runsOn": "runs on lab-host",
                "newOn": [],
            ],
            [
                "id": "p-rf-frontend",
                "key": "github.com/acme-hw/rf-frontend",
                "title": "RF Front-End 2.4G",
                "root": "/home/user/hw/rf-frontend",
                "threadCount": 39,
                "settledCount": 25,
                "updatedAt": nowMs - 2 * h,
                "waiting": 1,
                "icon": "antenna.radiowaves.left.and.right",
                "css": "#c93434",
                "also": "",
                "runsOn": "",
                "newOn": [],
            ],
            [
                "id": "p-motordrive",
                "key": "github.com/acme-fw/motordrive-foc",
                "title": "MotorDrive FOC",
                "root": "/home/user/fw/motordrive-foc",
                "threadCount": 36,
                "settledCount": 21,
                "updatedAt": nowMs - 6 * h,
                "waiting": 0,
                "icon": "gearshape.2",
                "css": "#6f42c1",
                "also": "",
                "runsOn": "",
                "newOn": [],
            ],
            [
                "id": "p-telemetry-cli",
                "key": "github.com/acme-sw/telemetry-cli",
                "title": "Telemetry CLI",
                "root": "/home/user/sw/telemetry-cli",
                "threadCount": 31,
                "settledCount": 19,
                "updatedAt": nowMs - 1 * d,
                "waiting": 0,
                "icon": "terminal",
                "css": "#0e7490",
                "also": "",
                "runsOn": "",
                "newOn": [],
            ],
            [
                "id": "p-bench-rig",
                "key": "github.com/acme-hw/bench-rig",
                "title": "Bench Test Rig",
                "root": "/home/user/hw/bench-rig",
                "threadCount": 24,
                "settledCount": 17,
                "updatedAt": nowMs - 4 * d,
                "waiting": 0,
                "icon": "waveform.path.ecg",
                "css": "#b45309",
                "also": "",
                "runsOn": "",
                "newOn": [],
            ],
            [
                "id": "p-sensor-archive",
                "key": "github.com/acme-hw/sensor-archive",
                "title": "Legacy Sensor Archive",
                "root": "/home/user/hw/sensor-archive",
                "threadCount": 19,
                "settledCount": 18,
                "updatedAt": nowMs - 19 * d,
                "waiting": 0,
                "icon": "archivebox",
                "css": "#5b6068",
                "also": "",
                "runsOn": "",
                "newOn": [],
            ],
        ]
    }

    private static func makeBotSpecs() -> [[String: Any]] {
        // Rule 2: cats belong ONLY to persistent bots.
        return [
            ["id": "b-bub", "name": "Bub", "thread": "t-bot-bub", "uber": true, "look": 0, "color": "", "delete": false],
            ["id": "b-kicad", "name": "KicadBot", "thread": "t-bot-kicad", "uber": false, "look": 12, "color": "#1f6fd1", "delete": true],
            ["id": "b-bench", "name": "BenchBot", "thread": "t-bot-bench", "uber": false, "look": 27, "color": "#1c8550", "delete": true],
            ["id": "b-fab", "name": "FabBot", "thread": "t-bot-fab", "uber": false, "look": 41, "color": "#9a6700", "delete": true],
            ["id": "b-fw", "name": "FirmwareBot", "thread": "t-bot-fw", "uber": false, "look": 53, "color": "#c93434", "delete": true],
            ["id": "b-docs", "name": "DocsBot", "thread": "t-bot-docs", "uber": false, "look": 64, "color": "#5b6068", "delete": true],
        ]
    }

    private static func makeRoomSpecs() -> [[String: Any]] {
        return [
            ["id": "r-crew-hw", "name": "Hardware Sync", "project": "", "delete": true],
            ["id": "r-crew-triage", "name": "Release Triage", "project": "", "delete": true],
            ["id": "r-proj-power", "name": "PowerBoard Bringup", "project": "p-power-revc", "delete": true],
            ["id": "r-proj-flight", "name": "FlightCtrl Bench", "project": "p-flight-ctrl", "delete": true],
            ["id": "r-proj-cnc", "name": "Enclosure Fit", "project": "p-enclosure-cnc", "delete": true],
        ]
    }

    private static func makeThreadSpecs(
        count: Int,
        projects: [[String: Any]],
        bots: [[String: Any]],
        nowMs: Int
    ) -> [[String: Any]] {
        let m = 60_000
        let h = 3_600_000
        let d = 86_400_000
        let projectIds = projects.compactMap { $0["id"] as? String }
        var out: [[String: Any]] = []
        out.reserveCapacity(count)

        func addThread(
            id: String,
            project: String,
            name: String,
            state: String,
            status: String,
            updatedAt: Int,
            pinned: Bool = false,
            pinOrder: Int = 0,
            settled: Bool = false,
            provider: String = "claude",
            model: String = "opus",
            effort: String = "high",
            chip: String = "claude / opus / high",
            preview: String = "",
            waiting: Int = 0,
            parent: String = "",
            swarm: String = "",
            ctxPct: Int? = nil,
            mark: [String: Any]? = nil
        ) {
            var obj: [String: Any] = [
                "id": id,
                "project": project,
                "title": name,
                "state": state,
                "status": status,
                "updatedAt": updatedAt,
                "pinned": pinned,
                "pinOrder": pinOrder,
                "settled": settled,
                "settledAt": settled ? updatedAt : 0,
                "archived": false,
                "provider": provider,
                "model": model,
                "effort": effort,
                "runtime": "default",
                "chip": chip,
                "preview": preview,
                "waiting": waiting,
                "parent": parent,
                "history": false,
                "swarm": swarm,
                "suggest": "",
            ]
            if let ctxPct { obj["ctxPct"] = ctxPct }
            if let mark { obj["mark"] = mark }
            out.append(obj)
        }

        // 1. Hand-crafted high-signal threads: Needs you (7 threads: approval, question, sign-in, failed, stopped, CJK, ES)
        addThread(
            id: "t-need-approval",
            project: "p-power-revc",
            name: "Check connector clearance and differential pair impedance across 4-layer USB-C PD mezzanine board revision C",
            state: "asking",
            status: "blocked",
            updatedAt: nowMs - 2 * m,
            pinned: true,
            pinOrder: 1,
            preview: "Approve kicad-cli DRC & Gerber export to mfg/rev-c/",
            waiting: 1,
            ctxPct: 62
        )
        addThread(
            id: "t-need-input",
            project: "p-power-revc",
            name: "Select LDO vs buck-boost topology for 3.3V analog rail under 450mA load",
            state: "asking",
            status: "blocked",
            updatedAt: nowMs - 5 * m,
            provider: "codex",
            model: "astra",
            effort: "medium",
            chip: "codex / astra / medium",
            preview: "TPS63020 gives 94% efficiency at 3.6V LiFePO4 but adds 6.2 mm² footprint",
            waiting: 1,
            ctxPct: 48
        )
        addThread(
            id: "t-need-signin",
            project: "p-rf-frontend",
            name: "Refresh cloud distributor API credentials for BOM stock pricing",
            state: "asking",
            status: "blocked",
            updatedAt: nowMs - 9 * m,
            preview: "Sign in required to refresh pricing for 42 passives",
            waiting: 1,
            ctxPct: 24
        )
        addThread(
            id: "t-need-failed",
            project: "p-flight-ctrl",
            name: "Verify CAN-FD timing recovery and DMA ring buffer wraparound under 8 Mbps burst traffic",
            state: "failed",
            status: "failed",
            updatedAt: nowMs - 11 * m,
            provider: "codex",
            model: "astra",
            effort: "high",
            chip: "codex / astra / high",
            preview: "Assertion failed in can_rx_ring_test.c:148 — 3 dropped frames at 8 MHz",
            waiting: 1,
            ctxPct: 79
        )
        addThread(
            id: "t-need-stopped",
            project: "p-enclosure-cnc",
            name: "STEP thermal enclosure mesh export for anodized aluminum housing",
            state: "idle",
            status: "stalled",
            updatedAt: nowMs - 16 * m,
            provider: "antigravity",
            model: "neon",
            effort: "high",
            chip: "antigravity / neon / high",
            preview: "Stopped mid-export on lab-host; partial STEP written",
            waiting: 1,
            ctxPct: 41,
            mark: ["name": "lab-host", "short": "lab", "away": false, "label": "on lab-host", "runs": "runs on lab-host"]
        )
        addThread(
            id: "t-need-ja",
            project: "p-power-revc",
            name: "USB-C PD 4層基板のコネクタクリアランスと差動インピーダンス整合チェック（Rev C）",
            state: "asking",
            status: "blocked",
            updatedAt: nowMs - 21 * m,
            preview: "電源プレーン分割とガードリングの最終確認が必要です",
            waiting: 1,
            ctxPct: 35
        )
        addThread(
            id: "t-need-es",
            project: "p-bench-rig",
            name: "Verificar holgura del conector y prueba térmica del regulador de 5V antes de fabricar",
            state: "asking",
            status: "blocked",
            updatedAt: nowMs - 25 * m,
            preview: "Listo para generar archivos Gerber y lista de materiales",
            waiting: 1,
            ctxPct: 29
        )

        // 2. Running threads (12 active threads across projects & providers)
        let runningSeeds: [(String, String, String, String, String, String, Int, Bool)] = [
            ("t-run-1", "p-flight-ctrl", "Tune EKF2 accelerometer bias estimation during high-vibration hover test", "claude", "opus", "Running 240s bench replay on log_0412.bin", 1, false),
            ("t-run-2", "p-power-revc", "Audit thermal via stitching under Q3 GaN half-bridge FETs and measure copper pour clearance", "claude", "opus", "Inspecting B.Cu thermal relief pads", 2, true),
            ("t-run-3", "p-enclosure-cnc", "Generate 5-axis CNC toolpath clearances for M2.5 brass heat-set inserts", "codex", "astra", "Checking wall thickness >= 1.8 mm around boss", 3, true),
            ("t-run-4", "p-rf-frontend", "Simulate 2.45 GHz pi-matching network S11 return loss with 0402 Murata caps", "antigravity", "neon", "Sweeping 2.38–2.52 GHz across ±5% tolerance", 4, false),
            ("t-run-5", "p-motordrive", "Implement dead-time compensation lookup table for 48V 60A phase shunts", "codex", "astra", "Compiling stm32g4 target with -O2", 5, false),
            ("t-run-6", "p-telemetry-cli", "Stream CBOR frame deltas over UART at 2 Mbps without heap allocations", "antigravity", "neon", "Benchmarking zero-copy ring parser", 7, false),
            ("t-run-7", "p-power-revc", "Cross-check BOM alternates for 10uF 50V X7R 0805 MLCCs with >= 2,000 in stock", "claude", "sonnet", "Querying stock levels across 3 packages", 8, false),
            ("t-run-8", "p-flight-ctrl", "Add brownout reset counter to blackbox telemetry header", "codex", "astra", "Running unit tests (48/52 passed)", 10, false),
            ("t-run-9", "p-bench-rig", "Calibrate INA228 current shunt amplifier offset across -10C to +65C sweep", "claude", "opus", "Fitting 2nd-order temperature curve", 12, true),
            ("t-run-10", "p-motordrive", "Verify field-weakening transition smoothness above 14,000 ERPM", "antigravity", "neon", "Plotting Id/Iq step response", 14, false),
            ("t-run-11", "p-telemetry-cli", "Add Parquet export command for multi-hour flight bench captures", "claude", "sonnet", "Writing schema tests for 100k rows", 16, false),
            ("t-run-12", "p-enclosure-cnc", "Render exploded assembly views for gasket compression spec sheet", "claude", "opus", "Rendering Cycles pass 64/128", 19, true),
        ]
        for (idx, item) in runningSeeds.enumerated() {
            let remoteMark: [String: Any]? = item.7
                ? ["name": "bench-01", "short": "b01", "away": false, "label": "on bench-01", "runs": "runs on bench-01"]
                : nil
            addThread(
                id: item.0,
                project: item.1,
                name: item.2,
                state: "working",
                status: "active",
                updatedAt: nowMs - item.6 * m,
                pinned: idx < 2,
                pinOrder: idx < 2 ? idx + 2 : 0,
                provider: item.3,
                model: item.4,
                effort: "high",
                chip: "\(item.3) / \(item.4) / high",
                preview: item.5,
                ctxPct: 30 + (idx * 5) % 55,
                mark: remoteMark
            )
        }

        // 3. Persistent bot threads (excluded from project recent lists by HomeFeed)
        for (idx, bot) in bots.enumerated() {
            let tid = bot["thread"] as? String ?? "t-bot-\(idx)"
            let bname = bot["name"] as? String ?? "Bot"
            let asks = (idx == 1) // KicadBot waiting on user
            let works = (idx == 2) // BenchBot working
            addThread(
                id: tid,
                project: "",
                name: bname,
                state: asks ? "asking" : (works ? "working" : "idle"),
                status: asks ? "blocked" : (works ? "active" : "finished"),
                updatedAt: nowMs - (idx + 1) * 4 * m,
                preview: asks ? "DRC found 1 courtyard overlap on U4 — keep or shift?" : (works ? "Running nightly power rail regression" : "Standing by"),
                waiting: asks ? 1 : 0
            )
        }

        // 4. Swarm member threads (excluded from project lists when `swarm` is non-empty)
        for idx in 1...4 {
            addThread(
                id: "t-swarm-member-\(idx)",
                project: "p-power-revc",
                name: "Layout Swarm Worker \(idx): thermal & impedance pass",
                state: idx == 1 ? "working" : "idle",
                status: idx == 1 ? "active" : "finished",
                updatedAt: nowMs - (idx * 6) * m,
                preview: "Worker \(idx) completed pass on In1.Cu ground return",
                swarm: "r-fixture-swarm-1"
            )
        }

        // 5. Subthreads (attached to a parent thread)
        addThread(
            id: "t-sub-1",
            project: "p-power-revc",
            name: "Subtask: extract pad coordinates for J1",
            state: "idle",
            status: "finished",
            updatedAt: nowMs - 32 * m,
            preview: "Extracted 24 pad coordinates",
            parent: "t-need-approval"
        )

        // 6. Project-free scratch chats
        for idx in 1...4 {
            addThread(
                id: "t-chat-\(idx)",
                project: Home.chats,
                name: [
                    "Quick calculation: trace width for 12A continuous on 2oz external layer",
                    "Compare STM32H7 vs STM32G4 ADC sampling jitter specs",
                    "Draft supplier email template for ENIG surface finish tolerance",
                    "Checklist for bringing up a fresh 4-layer SMPS board safely",
                ][idx - 1],
                state: "idle",
                status: "finished",
                updatedAt: nowMs - idx * 3 * h,
                preview: "Summary saved and ready to reference"
            )
        }

        // 7. Fill remaining threads up to `count` (300 total) across projects, days, and states
        let topicTemplates = [
            "Review schematic netlist and ERC warnings for",
            "Optimize BOM cost and dual-source passives for",
            "Run thermal simulation and copper pour check on",
            "Fix SPI DMA underrun under interrupt load in",
            "Update KiCad footprint courtyard clearance on",
            "Benchmark cold boot latency and flash wear on",
            "Validate ESD TVS diode clamping margin for",
            "Audit sleep current leakage and wake pins on",
            "Generate assembly drawings and pick-and-place CSV for",
            "Refactor ring buffer framing and CRC32 check in",
            "Compare inductor saturation curves at 85C for",
            "Inspect solder mask slivers between fine-pitch pins on",
        ]
        let subsystemNames = [
            "USB-C PD sink controller",
            "5V buck-boost stage",
            "CAN-FD transceiver bus",
            "IMU vibration isolation mount",
            "2.4 GHz ceramic chip antenna",
            "FOC gate driver bootstrap",
            "SWD debug header protection",
            "battery fuel gauge I2C link",
            "anodized heatsink interface",
            "external flash QSPI timing",
            "differential current sense amp",
            "high-side load switch",
        ]
        let providers = [
            ("claude", "opus", "high"),
            ("claude", "sonnet", "medium"),
            ("codex", "astra", "high"),
            ("antigravity", "neon", "medium"),
        ]

        var seq = 1
        while out.count < count {
            let pid = projectIds[seq % projectIds.count]
            let topic = topicTemplates[seq % topicTemplates.count]
            let sub = subsystemNames[(seq * 3) % subsystemNames.count]
            let prov = providers[seq % providers.count]

            // Spread timestamps across Today, Yesterday, This Week, and Last 45 Days
            let ageMs: Int
            if seq <= 18 {
                ageMs = (30 + seq * 17) * m // Today
            } else if seq <= 48 {
                ageMs = d + ((seq - 18) * 41) * m // Yesterday
            } else if seq <= 120 {
                ageMs = (2 + (seq % 5)) * d + (seq * 13) * m // This week
            } else {
                ageMs = (7 + (seq % 38)) * d + (seq * 19) * m // Older
            }

            let settled = seq > 40 && (seq % 3 != 0)
            let isWaiting = (seq >= 19 && seq <= 24)
            let statusWord = isWaiting ? (seq % 2 == 0 ? "monitoring" : "waiting") : "finished"
            let titleStr = seq % 11 == 0
                ? "\(topic) \(sub) — long regression verification pass #\(seq) across rev B and rev C prototypes"
                : "\(topic) \(sub) (#\(seq))"

            addThread(
                id: String(format: "t-bulk-%03d", seq),
                project: pid,
                name: titleStr,
                state: "idle",
                status: statusWord,
                updatedAt: nowMs - ageMs,
                settled: settled,
                provider: prov.0,
                model: prov.1,
                effort: prov.2,
                chip: "\(prov.0) / \(prov.1) / \(prov.2)",
                preview: settled ? "Completed and settled — all checks green" : "Ready for review · 0 errors, 1 note",
                ctxPct: 12 + (seq * 7) % 82
            )
            seq += 1
        }

        if out.count > count {
            out = Array(out.prefix(count))
        }
        return out
    }

    private static func makeSectionsObject(
        projects: [[String: Any]],
        threads: [[String: Any]],
        rooms: [[String: Any]]
    ) -> [String: Any] {
        let snoozeOpts: [[String: String]] = [
            ["label": "1 hour", "value": "snooze|1h"],
            ["label": "Tomorrow", "value": "snooze|tomorrow"],
            ["label": "1 week", "value": "snooze|1w"],
        ]

        func secRow(
            id: String,
            name: String,
            word: String,
            want: String = "",
            badgeLabel: String = "",
            tone: String = "",
            glyph: String = "circle",
            ago: String = "2m",
            project: String = "",
            projectKey: String = "",
            detail: String = "",
            next: String = "",
            checks: String = "",
            model: String = "opus",
            provider: String = "claude",
            unread: Bool = false,
            settleReady: Bool = false,
            refs: [[String: String]] = [],
            actions: [[String: Any]] = [],
            waitTag: String = "",
            waitWhen: String = "",
            waitOver: Bool = false,
            chat: Bool = false,
            wake: String = "",
            kind: String = "thread",
            nav: String = "",
            members: Int = 0,
            working: Int = 0,
            when: String = "",
            status: String = ""
        ) -> [String: Any] {
            var row: [String: Any] = [
                "id": id,
                "title": name,
                "word": word,
                "want": want,
                "label": badgeLabel,
                "tone": tone,
                "glyph": glyph,
                "ago": ago,
                "project": project,
                "projectKey": projectKey,
                "detail": detail,
                "say": detail,
                "next": next,
                "checks": checks,
                "model": model,
                "provider": provider,
                "unread": unread,
                "settleReady": settleReady,
                "settleAction": settleReady ? "settle|\(id)" : "",
                "settle": settleReady ? id : "",
                "snooze": snoozeOpts,
                "refs": refs,
                "actions": actions,
                "waitTag": waitTag,
                "waitWhen": waitWhen,
                "waitOver": waitOver,
                "chat": chat,
                "wake": wake,
                "kind": kind,
                "nav": nav,
                "members": members,
                "working": working,
                "when": when,
                "status": status,
            ]
            if kind == "swarm" {
                row["need"] = [
                    "line": "2 layout candidates ready — pick thermal via density before fab export",
                    "buttons": [
                        ["label": "Open swarm", "action": "open", "value": "r-fixture-swarm-1", "primary": true],
                    ],
                ]
            }
            return row
        }

        let needsRows: [[String: Any]] = [
            secRow(
                id: "t-need-approval",
                name: "Check connector clearance and differential pair impedance across 4-layer USB-C PD mezzanine board revision C",
                word: "needs", want: "approval", badgeLabel: "Approve", tone: "bad", glyph: "circle-alert", ago: "2m",
                project: "PowerBoard Rev C", projectKey: "github.com/acme-hw/power-board",
                detail: "Run kicad-cli drc --severity-all on power-rev-c.kicad_pcb and regenerate Gerbers",
                next: "Approve DRC & Gerber export",
                refs: [["label": "PR #412", "url": "https://github.com/acme-hw/power-board/pull/412"]]
            ),
            secRow(
                id: "t-need-input",
                name: "Select LDO vs buck-boost topology for 3.3V analog rail under 450mA load",
                word: "needs", want: "question", badgeLabel: "Input", tone: "bad", glyph: "circle-alert", ago: "5m",
                project: "PowerBoard Rev C", projectKey: "github.com/acme-hw/power-board",
                detail: "TPS63020 gives 94% efficiency at 3.6V LiFePO4 but adds 6.2 mm² footprint",
                next: "Choose regulator before routing", model: "astra", provider: "codex"
            ),
            secRow(
                id: "t-need-signin",
                name: "Refresh cloud distributor API credentials for BOM stock pricing",
                word: "needs", want: "sign-in", badgeLabel: "Sign in", tone: "bad", glyph: "circle-alert", ago: "9m",
                project: "RF Front-End 2.4G", projectKey: "github.com/acme-hw/rf-frontend",
                detail: "Session expired while pricing 42 passives for PowerBoard Rev C"
            ),
            secRow(
                id: "t-need-failed",
                name: "Verify CAN-FD timing recovery and DMA ring buffer wraparound under 8 Mbps burst traffic",
                word: "needs", want: "failed", badgeLabel: "Failed", tone: "bad", glyph: "circle-x", ago: "11m",
                project: "FlightCtrl STM32", projectKey: "github.com/acme-hw/flight-ctrl",
                detail: "Assertion failed in can_rx_ring_test.c:148 — 3 dropped frames at 8 MHz",
                checks: "2 failed · 18 passed", model: "astra", provider: "codex"
            ),
            secRow(
                id: "t-need-stopped",
                name: "STEP thermal enclosure mesh export for anodized aluminum housing",
                word: "needs", want: "stopped", badgeLabel: "Stopped", tone: "bad", glyph: "circle-pause", ago: "16m",
                project: "Enclosure CNC", projectKey: "github.com/acme-hw/enclosure-cnc",
                detail: "Stopped mid-export on lab-host; partial STEP written", model: "neon", provider: "antigravity"
            ),
            secRow(
                id: "s-power-swarm",
                name: "PCB Layout Swarm: PowerBoard Rev C routing & thermal vias",
                word: "needs", want: "question", badgeLabel: "Input", tone: "bad", glyph: "layers", ago: "4m",
                project: "PowerBoard Rev C", projectKey: "github.com/acme-hw/power-board",
                detail: "2 layout candidates ready — pick thermal via density before fab export",
                kind: "swarm", nav: "@room:r-fixture-swarm-1", members: 4, working: 1
            ),
            secRow(
                id: "t-need-ja",
                name: "USB-C PD 4層基板のコネクタクリアランスと差動インピーダンス整合チェック（Rev C）",
                word: "needs", want: "question", badgeLabel: "Input", tone: "bad", glyph: "circle-alert", ago: "21m",
                project: "PowerBoard Rev C", projectKey: "github.com/acme-hw/power-board",
                detail: "電源プレーン分割とガードリングの最終確認が必要です"
            ),
            secRow(
                id: "t-need-es",
                name: "Verificar holgura del conector y prueba térmica del regulador de 5V antes de fabricar",
                word: "needs", want: "approval", badgeLabel: "Approve", tone: "bad", glyph: "circle-alert", ago: "25m",
                project: "Bench Test Rig", projectKey: "github.com/acme-hw/bench-rig",
                detail: "Listo para generar archivos Gerber y lista de materiales"
            ),
        ]

        let runningRows: [[String: Any]] = [
            secRow(
                id: "t-run-1",
                name: "Tune EKF2 accelerometer bias estimation during high-vibration hover test",
                word: "running", badgeLabel: "Working", tone: "run", glyph: "circle-play", ago: "1m",
                project: "FlightCtrl STM32", projectKey: "github.com/acme-hw/flight-ctrl",
                detail: "Running 240s bench replay on log_0412.bin", checks: "12/12 passing",
                refs: [["label": "c8a1f02", "url": "https://github.com/acme-hw/flight-ctrl/commit/c8a1f02"]]
            ),
            secRow(
                id: "t-run-2",
                name: "Audit thermal via stitching under Q3 GaN half-bridge FETs and measure copper pour clearance",
                word: "running", badgeLabel: "Working", tone: "run", glyph: "circle-play", ago: "2m",
                project: "PowerBoard Rev C", projectKey: "github.com/acme-hw/power-board",
                detail: "Inspecting B.Cu thermal relief pads"
            ),
            secRow(
                id: "t-run-3",
                name: "Generate 5-axis CNC toolpath clearances for M2.5 brass heat-set inserts",
                word: "running", badgeLabel: "Working", tone: "run", glyph: "circle-play", ago: "3m",
                project: "Enclosure CNC", projectKey: "github.com/acme-hw/enclosure-cnc",
                detail: "Checking wall thickness >= 1.8 mm around boss", model: "astra", provider: "codex"
            ),
            secRow(
                id: "t-run-4",
                name: "Simulate 2.45 GHz pi-matching network S11 return loss with 0402 Murata caps",
                word: "running", badgeLabel: "Working", tone: "run", glyph: "circle-play", ago: "4m",
                project: "RF Front-End 2.4G", projectKey: "github.com/acme-hw/rf-frontend",
                detail: "Sweeping 2.38–2.52 GHz across ±5% tolerance", model: "neon", provider: "antigravity"
            ),
            secRow(
                id: "t-run-5",
                name: "Implement dead-time compensation lookup table for 48V 60A phase shunts",
                word: "running", badgeLabel: "Working", tone: "run", glyph: "circle-play", ago: "5m",
                project: "MotorDrive FOC", projectKey: "github.com/acme-fw/motordrive-foc",
                detail: "Compiling stm32g4 target with -O2", model: "astra", provider: "codex"
            ),
            secRow(
                id: "t-run-6",
                name: "Stream CBOR frame deltas over UART at 2 Mbps without heap allocations",
                word: "running", badgeLabel: "Working", tone: "run", glyph: "circle-play", ago: "7m",
                project: "Telemetry CLI", projectKey: "github.com/acme-sw/telemetry-cli",
                detail: "Benchmarking zero-copy ring parser", model: "neon", provider: "antigravity"
            ),
        ]

        let waitingRows: [[String: Any]] = [
            secRow(
                id: "t-bulk-019",
                name: "PowerBoard Rev C 4-layer fab batch order #FAB-2091",
                word: "monitoring", badgeLabel: "Fab", tone: "wait", glyph: "clock", ago: "6h",
                project: "PowerBoard Rev C", projectKey: "github.com/acme-hw/power-board",
                detail: "Solder mask cure in progress at fab house",
                waitTag: "Fab", waitWhen: "in 2d", waitOver: false
            ),
            secRow(
                id: "t-bulk-020",
                name: "Wait for 0402 10uF 50V X7R capacitor reel restock confirmation",
                word: "monitoring", badgeLabel: "Parts", tone: "wait", glyph: "clock", ago: "1d",
                project: "PowerBoard Rev C", projectKey: "github.com/acme-hw/power-board",
                detail: "Distributor ETA slipped by 24h",
                actions: [
                    ["label": "Resume", "action": "wait-resume", "value": "t-bulk-020"],
                    ["label": "+3 days", "action": "wait-extend", "value": "t-bulk-020|3d"],
                ],
                waitTag: "Parts", waitWhen: "1d overdue", waitOver: true
            ),
        ]

        let recentRows: [[String: Any]] = (1...8).map { idx in
            let id = String(format: "t-bulk-%03d", idx)
            let unread = idx <= 4
            return secRow(
                id: id,
                name: "Completed verification pass #\(idx): ERC clean, impedance within 2%, thermal margin nominal",
                word: "done", badgeLabel: "Done", tone: "ok", glyph: "circle-check", ago: "\(idx * 18)m",
                project: idx % 2 == 0 ? "FlightCtrl STM32" : "PowerBoard Rev C",
                projectKey: idx % 2 == 0 ? "github.com/acme-hw/flight-ctrl" : "github.com/acme-hw/power-board",
                detail: unread ? "New reply · 0 errors, 24 tests passed" : "Reviewed and clean",
                unread: unread,
                settleReady: unread,
                refs: idx == 1 ? [["label": "PR #409", "url": "https://github.com/acme-hw/power-board/pull/409"]] : []
            )
        }

        let snoozedRows: [[String: Any]] = [
            secRow(
                id: "t-bulk-022",
                name: "Re-evaluate EMI shielding can seam spacing before EMC pre-compliance",
                word: "monitoring", badgeLabel: "Waiting", tone: "wait", glyph: "moon", ago: "1d",
                project: "RF Front-End 2.4G", projectKey: "github.com/acme-hw/rf-frontend",
                detail: "Snoozed until tomorrow 09:00",
                wake: "wake|t-bulk-022"
            ),
        ]

        let agendaRows: [[String: Any]] = [
            secRow(
                id: "ag-1",
                name: "Nightly KiCad DRC & BOM stock drift check",
                word: "", glyph: "bell", ago: "",
                project: "PowerBoard Rev C",
                detail: "Checks 3 boards every night at 02:00",
                kind: "agenda", when: "Tomorrow 02:00", status: "scheduled"
            ),
            secRow(
                id: "ag-2",
                name: "Weekly firmware flash size & RAM budget report",
                word: "", glyph: "bell", ago: "",
                project: "FlightCtrl STM32",
                detail: "Posts summary to FlightCtrl Bench",
                kind: "agenda", when: "Mon 08:30", status: "scheduled"
            ),
        ]

        let chatRows: [[String: Any]] = [
            secRow(
                id: "t-chat-1",
                name: "Quick calculation: trace width for 12A continuous on 2oz external layer",
                word: "done", badgeLabel: "Done", tone: "ok", glyph: "message-square", ago: "3h",
                detail: "5.2 mm for 20C rise (IPC-2221 external)", chat: true
            ),
            secRow(
                id: "t-chat-2",
                name: "Compare STM32H7 vs STM32G4 ADC sampling jitter specs",
                word: "done", badgeLabel: "Done", tone: "ok", glyph: "message-square", ago: "6h",
                detail: "Summary table ready", chat: true
            ),
        ]

        // Build project rows for Bench / Projects sections
        func projectRow(_ p: [String: Any], hasBoard: Bool, running: Int, needsCount: Int) -> [String: Any] {
            let pid = p["id"] as? String ?? ""
            let pkey = p["key"] as? String ?? ""
            let ptitle = p["title"] as? String ?? ""
            let projRooms = rooms.filter { ($0["project"] as? String) == pid }
            let sampleChildThreads: [[String: Any]] = threads
                .filter { ($0["project"] as? String) == pid && (($0["swarm"] as? String) ?? "").isEmpty && (($0["parent"] as? String) ?? "").isEmpty }
                .prefix(3)
                .map { t in
                    secRow(
                        id: t["id"] as? String ?? "",
                        name: t["title"] as? String ?? "",
                        word: (t["state"] as? String) == "working" ? "running" : ((t["state"] as? String) == "asking" ? "needs" : "done"),
                        badgeLabel: (t["state"] as? String) == "working" ? "Working" : ((t["state"] as? String) == "asking" ? "Input" : ""),
                        tone: (t["state"] as? String) == "working" ? "run" : ((t["state"] as? String) == "asking" ? "bad" : ""),
                        ago: "12m",
                        project: ptitle,
                        projectKey: pkey,
                        detail: t["preview"] as? String ?? ""
                    )
                }
            return [
                "id": pid,
                "key": pkey,
                "title": ptitle,
                "icon": p["icon"] as? String ?? "folder",
                "css": p["css"] as? String ?? "#1f6fd1",
                "hasBoard": hasBoard,
                "running": running,
                "needsCount": needsCount,
                "threads": sampleChildThreads,
                "rooms": projRooms,
                "doneCount": p["settledCount"] as? Int ?? 0,
                "doneOpen": false,
                "more": max(0, (p["threadCount"] as? Int ?? 0) - sampleChildThreads.count),
                "rest": p["settledCount"] as? Int ?? 0,
                "fold": "fold|\(pkey)",
                "folded": false,
                "under": sampleChildThreads.count,
                "dots": [["short": "here", "here": true, "dim": false]],
            ]
        }

        let pinnedProjectRows = [
            projectRow(projects[0], hasBoard: true, running: 2, needsCount: 3),
            projectRow(projects[1], hasBoard: false, running: 2, needsCount: 1),
        ]
        let hardwareGroupRows = [
            projectRow(projects[2], hasBoard: false, running: 2, needsCount: 1),
            projectRow(projects[3], hasBoard: true, running: 1, needsCount: 1),
            projectRow(projects[6], hasBoard: true, running: 1, needsCount: 1),
        ]
        let firmwareGroupRows = [
            projectRow(projects[4], hasBoard: false, running: 2, needsCount: 0),
            projectRow(projects[5], hasBoard: false, running: 2, needsCount: 0),
        ]
        let quietProjectRows = [
            projectRow(projects[7], hasBoard: true, running: 0, needsCount: 0),
        ]

        let sections: [[String: Any]] = [
            [
                "id": "needs", "kind": "threads", "tab": "focus", "title": "Needs you",
                "count": needsRows.count, "more": 0, "fold": false, "open": true,
                "glyph": "circle-alert", "summary": "2 approvals · 1 failed", "summaryTone": "bad",
                "rows": needsRows,
            ],
            [
                "id": "running", "kind": "threads", "tab": "focus", "title": "Running",
                "count": runningRows.count, "more": 6, "fold": false, "open": true,
                "glyph": "circle-play", "summary": "12 active", "summaryTone": "run",
                "rows": runningRows,
            ],
            [
                "id": "waiting", "kind": "waiting", "tab": "focus", "title": "Waiting",
                "count": waitingRows.count, "more": 0, "fold": true, "open": true,
                "glyph": "clock", "summary": "1 overdue", "summaryTone": "wait",
                "rows": waitingRows,
            ],
            [
                "id": "recent", "kind": "threads", "tab": "focus", "title": "Recent",
                "count": recentRows.count, "more": 0, "fold": true, "open": true,
                "glyph": "circle-check", "summary": "4 unread", "summaryTone": "ok",
                "headAction": ["label": "Settle 4", "action": "settle-recent", "value": "recent"],
                "rows": recentRows,
            ],
            [
                "id": "agenda", "kind": "agenda", "tab": "focus", "title": "Agenda",
                "count": agendaRows.count, "more": 0, "fold": true, "open": false,
                "glyph": "bell", "rows": agendaRows,
            ],
            [
                "id": "chats", "kind": "threads", "tab": "focus", "title": "Chats",
                "count": chatRows.count, "more": 0, "fold": true, "open": false,
                "glyph": "message-square", "rows": chatRows,
            ],
            [
                "id": "snoozed", "kind": "threads", "tab": "focus", "title": "Snoozed",
                "count": snoozedRows.count, "more": 0, "fold": true, "open": false,
                "glyph": "moon", "rows": snoozedRows,
            ],
            [
                "id": "pinned", "kind": "projects", "tab": "projects", "title": "Pinned",
                "count": pinnedProjectRows.count, "more": 0, "fold": false, "open": true,
                "glyph": "pin", "rows": pinnedProjectRows,
            ],
            [
                "id": "group:hardware", "kind": "projects", "tab": "projects", "title": "Hardware",
                "count": hardwareGroupRows.count, "more": 0, "fold": true, "open": true,
                "group": "hardware", "rename": true, "glyph": "folder", "rows": hardwareGroupRows,
            ],
            [
                "id": "group:firmware", "kind": "projects", "tab": "projects", "title": "Firmware & Tools",
                "count": firmwareGroupRows.count, "more": 0, "fold": true, "open": true,
                "group": "firmware", "rename": true, "glyph": "folder", "rows": firmwareGroupRows,
            ],
            [
                "id": "quiet", "kind": "projects", "tab": "projects", "title": "Quiet",
                "count": quietProjectRows.count, "more": 0, "fold": true, "open": false,
                "glyph": "archive", "rows": quietProjectRows,
            ],
        ]

        let tabs: [[String: Any]] = [
            ["id": "focus", "title": "Focus", "count": needsRows.count, "tone": "bad", "open": true, "size": 45],
            ["id": "projects", "title": "Projects", "count": projects.count, "tone": "", "open": true, "size": 35],
            ["id": "crew", "title": "Crew", "count": 6, "tone": "bad", "open": true, "size": 20],
        ]

        let machines: [[String: Any]] = [
            ["value": "", "label": "All machines", "on": true, "away": false, "hint": "All machines"],
            ["value": "@here", "label": "This machine", "on": false, "away": false, "hint": "This machine"],
            ["value": "bench-01", "label": "bench-01", "on": false, "away": false, "hint": "bench-01"],
            ["value": "lab-host", "label": "lab-host", "on": false, "away": false, "hint": "lab-host"],
        ]

        return [
            "sections": sections,
            "groupsTo": [
                ["value": "hardware", "label": "Hardware"],
                ["value": "firmware", "label": "Firmware & Tools"],
            ],
            "tabs": tabs,
            "machines": machines,
        ]
    }
}
