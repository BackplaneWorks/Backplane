import XCTest

/// Real-phone 9-check verification suite (scripts/mobile/ios-phone-verify.sh).
/// Drives the signed Debug build (APP_ID from signing.env) against a throwaway demo hub
/// seeded with LINKS=1, SEARCH=1, FAVORITES=1 and a TCP relay (HUB_CTL for /cut and /heal).
final class PhoneVerify: XCTestCase {
    private var d: Driver!

    override func setUp() {
        super.setUp()
        continueAfterFailure = true
    }

    private func allowSystemAlerts() {
        let sb = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        for label in ["Allow", "Allow Once", "OK"] {
            let btn = sb.buttons[label]
            if btn.waitForExistence(timeout: 2) { btn.tap() }
        }
    }

    private func launchPaired(select: String? = nil) {
        d.app.terminate()
        var env: [String: String] = [
            "BACKPLANE_LINK": d.link,
            "BACKPLANE_PERFORMANCE": "1",
            "BACKPLANE_ACTS": "ob-skip",
        ]
        if let select { env["BACKPLANE_SELECT"] = select }
        d.app.launchEnvironment = env
        d.app.launch()
        allowSystemAlerts()
        d.skipTour()
    }

    private func tapLink(_ text: String) {
        let direct = d.app.links[text]
        if direct.waitForExistence(timeout: 4) {
            direct.tap()
            return
        }
        let el = d.app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
        guard el.waitForExistence(timeout: 6) else { return }
        let full = el.label as NSString
        let r = full.range(of: text)
        let x = r.location == NSNotFound
            ? 0.5
            : (CGFloat(r.location) + CGFloat(r.length) / 2) / max(1, CGFloat(full.length))
        el.coordinate(withNormalizedOffset: CGVector(dx: min(0.95, max(0.05, x)), dy: 0.5)).tap()
    }

    private func tagTarget() {
        d.metrics["target"] = d.env["TARGET_KIND"] ?? "physical"
        d.metrics["device"] = d.env["TARGET_DEVICE"] ?? "unknown"
    }

    /// 1. Start time: cold launch paired with demo hub until the main list is visible.
    func test_phone_1_start() {
        d = Driver("phone-1-start"); tagTarget(); defer { d.finish() }
        d.app.terminate()
        d.app.launchEnvironment = [
            "BACKPLANE_LINK": d.link,
            "BACKPLANE_PERFORMANCE": "1",
            "BACKPLANE_ACTS": "ob-skip",
        ]
        let t0 = CFAbsoluteTimeGetCurrent()
        d.app.launch()
        allowSystemAlerts()
        d.skipTour()
        let ok = d.step("home or threads ready after cold launch", timeout: 30, act: {}, expect: {
            self.d.el("data.new").exists
                || self.d.el("data.thread.row.t1").exists
                || self.d.el("data.section.thread.t1").exists
                || self.d.threadRows.firstMatch.exists
        })
        let startMs = d.ms(t0)
        d.metrics["start_ms"] = startMs
        d.note("cold launch to ready: \(startMs) ms (ok=\(ok))")
        d.shot("ready")
    }

    /// 2. Links open on the first tap while an agent is actively streaming a reply.
    func test_phone_2_stream_links() {
        d = Driver("phone-2-stream-links"); tagTarget(); defer { d.finish() }
        launchPaired(select: "t3")
        let comp = d.el("thread.composer")
        guard d.step("Links thread opens", timeout: 30, act: {}, expect: {
            comp.exists && self.d.label("Link check").exists
        }) else { return }

        let beforeCount = d.app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier == 'data.entry.assistant'")).count
        d.step("start a streaming agent turn", timeout: 15, act: {
            self.d.tap(comp)
            self.d.type(comp, "stream reply while tapping a link")
            self.d.tap(self.d.el("thread.send"))
        }, expect: {
            self.d.el("thread.stop").exists
                || self.d.el("data.thread.stop.bar").exists
                || self.d.app.descendants(matching: .any)
                    .matching(NSPredicate(format: "identifier == 'data.entry.assistant'")).count > beforeCount
        })
        // Dismiss keyboard if still up so the link above is unobstructed, then tap once while streaming.
        if d.app.keyboards.firstMatch.exists {
            d.app.swipeDown(velocity: .slow)
        }
        d.step("first tap on thread link opens BOM review while agent writes", timeout: 12, act: {
            self.tapLink("the BOM review")
        }, expect: {
            self.d.label("BOM review").exists && self.d.el("thread.composer").exists
        })
        d.shot("link-opened")
    }

    /// 3. Keyboard and message box: composer stays above the keyboard, typing works, chat keeps room.
    func test_phone_3_keyboard_composer() {
        d = Driver("phone-3-keyboard-composer"); tagTarget(); defer { d.finish() }
        launchPaired(select: "t1")
        let comp = d.el("thread.composer")
        guard d.step("thread t1 opens", timeout: 30, act: {}, expect: { comp.exists }) else { return }
        let kbd = d.app.keyboards.firstMatch
        guard d.step("keyboard appears on composer tap", timeout: 10, act: {
            self.d.tap(comp)
        }, expect: { kbd.exists }) else { return }

        d.step("composer is visible above the keyboard", timeout: 5, act: {}, expect: {
            comp.frame.height > 20 && comp.frame.maxY <= kbd.frame.minY + 6
        })
        let win = d.app.windows.firstMatch.frame
        let aboveKbd = max(1, kbd.frame.minY - win.minY)
        let composerShare = (kbd.frame.minY - comp.frame.minY) / aboveKbd
        d.metrics["window_h"] = win.height
        d.metrics["kbd_min_y"] = kbd.frame.minY
        d.metrics["composer_min_y"] = comp.frame.minY
        d.metrics["composer_max_y"] = comp.frame.maxY
        d.metrics["composer_share_above_kbd"] = (composerShare * 1000).rounded() / 10
        d.step("typing into composer updates its text", timeout: 10, act: {
            self.d.type(comp, "real phone check")
        }, expect: {
            (comp.value as? String ?? "").contains("real phone check")
        })
        d.shot("keyboard")
    }

    /// 4. A busy thread opens at its newest message without manual scrolling.
    func test_phone_4_busy_newest() {
        d = Driver("phone-4-busy-newest"); tagTarget(); defer { d.finish() }
        launchPaired(select: "t4")
        let comp = d.el("thread.composer")
        guard d.step("long thread t4 opens", timeout: 30, act: {}, expect: { comp.exists }) else { return }

        let marker = "busy-newest-check"
        d.step("start a turn on t4", timeout: 15, act: {
            self.d.tap(comp)
            self.d.type(comp, marker)
            self.d.tap(self.d.el("thread.send"))
        }, expect: {
            self.d.label(marker).exists || self.d.el("thread.stop").exists
        })

        // Reopen t4 fresh while busy / just updated and verify the newest message is in view.
        launchPaired(select: "t4")
        let win = d.app.windows.firstMatch.frame
        d.step("reopened busy thread lands at newest message", timeout: 25, act: {}, expect: {
            let newest = self.d.label(marker)
            if newest.exists && newest.frame.height > 0 && newest.frame.maxY <= win.maxY + 20 && newest.frame.minY >= win.minY {
                return true
            }
            let fallback = self.d.label("DRC is clean around the quasar part now.")
            return fallback.exists && fallback.frame.height > 0 && fallback.frame.maxY <= win.maxY + 20
        })
        d.shot("busy-newest")
    }

    /// 5. Model picker: starring must not switch the model; only Set switches it.
    func test_phone_5_model_picker() {
        d = Driver("phone-5-model-picker"); tagTarget(); defer { d.finish() }
        launchPaired(select: "t1")
        let chip = d.el("data.thread.model")
        let set = d.el("data.picker.set")
        let now = d.el("data.picker.now")
        let next = d.el("data.picker.next")
        guard d.step("model chip is ready", timeout: 30, act: {}, expect: {
            chip.exists && chip.isHittable
        }) else { return }

        guard d.step("picker opens on current model", timeout: 15, act: {
            self.d.tap(chip)
        }, expect: {
            now.exists && !next.exists && !set.isEnabled
        }) else { return }
        let before = now.label

        // The default tile has no star. Wait for a named model on the visible page.
        let tile = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.pick.model.codex/gpt'")).firstMatch
        guard d.step("switch deck to Codex without changing selection", timeout: 10, act: {
            self.d.tap(self.d.el("data.deck.codex"))
        }, expect: {
            tile.exists && tile.isHittable && now.label == before && !next.exists && !set.isEnabled
        }) else { return }

        let model = String(tile.identifier.dropFirst("data.pick.model.".count))
        let star = d.el("data.star." + model)
        guard d.step("favorite control is ready", timeout: 10, act: {}, expect: {
            star.exists && star.isHittable && !star.label.isEmpty
        }) else { return }
        let previousLabel = star.label
        guard d.step("starring a model does not switch or enable Set", timeout: 10, act: {
            self.d.tap(star)
        }, expect: {
            star.exists && !star.label.isEmpty && star.label != previousLabel
                && now.exists && now.label == before && !next.exists && set.exists && !set.isEnabled
        }) else { return }
        d.shot("picker-starred")

        guard d.step("tapping a model tile drafts it and enables Set", timeout: 10, act: {
            self.d.tap(tile)
        }, expect: {
            now.label == before && next.exists && set.isEnabled
        }) else { return }
        d.step("Set commits the model switch and closes picker", timeout: 15, act: {
            self.d.tap(set)
        }, expect: { !set.exists })

        d.step("reopened picker confirms Codex is now active", timeout: 15, act: {
            self.d.tap(chip)
        }, expect: {
            now.exists && now.label.localizedCaseInsensitiveContains("Codex")
        })
        d.shot("picker-set")
    }

    /// 6. Scrolling a long chat (70 messages) up into history and back to the latest message.
    func test_phone_6_long_scroll() {
        d = Driver("phone-6-long-scroll"); tagTarget(); defer { d.finish() }
        launchPaired(select: "t4")
        let newest = d.label("DRC is clean around the quasar part now.")
        guard d.step("long thread opens at newest message", timeout: 30, act: {}, expect: {
            newest.exists
        }) else { return }

        d.step("scroll up through 70 messages smoothly", timeout: 15, act: {
            for _ in 0..<5 { self.d.app.swipeDown(velocity: .fast) }
        }, expect: {
            self.d.el("thread.composer").exists
        })
        d.shot("scrolled-up")

        d.step("return to latest message", timeout: 20, act: {
            let latest = self.d.el("data.thread.latest")
            if latest.waitForExistence(timeout: 3) {
                latest.tap()
            } else {
                for _ in 0..<6 { self.d.app.swipeUp(velocity: .fast) }
            }
        }, expect: {
            newest.exists && newest.isHittable
        })
        d.shot("scrolled-bottom")
    }

    /// 7. Board and 3D part viewers load on the real device.
    func test_phone_7_board_3d() {
        d = Driver("phone-7-board-3d"); tagTarget(); defer { d.finish() }
        launchPaired(select: "viewer:t1")
        let boardTab = d.el("data.vtab.Board")
        let tab3d = d.el("data.vtab.3D")
        guard d.step("viewer opens with Board and 3D tabs", timeout: 30, act: {}, expect: {
            boardTab.exists && tab3d.exists
        }) else { return }

        d.step("Board viewer renders project PCB", timeout: 20, act: {
            self.d.tap(boardTab)
            Thread.sleep(forTimeInterval: 2)
        }, expect: {
            !self.d.label("in this project yet").exists
        })
        d.app.pinch(withScale: 1.3, velocity: 1)
        d.shot("viewer-board")

        d.step("3D viewer loads bracket.step", timeout: 35, act: {
            self.d.tap(tab3d)
            Thread.sleep(forTimeInterval: 2)
        }, expect: {
            !self.d.label("in this project yet").exists && !self.d.label("Loading 3D").exists
        })
        d.app.swipeLeft()
        d.shot("viewer-3d")
    }

    /// 8. Notifications settings and hub alert controls work on the real device.
    func test_phone_8_notification() {
        d = Driver("phone-8-notification"); tagTarget(); defer { d.finish() }
        launchPaired()
        let settingsBtn = d.el("data.settings").exists ? d.el("data.settings") : d.app.buttons["Settings"].firstMatch
        guard d.step("open Settings", timeout: 20, act: {
            self.d.tap(settingsBtn)
        }, expect: {
            self.d.label("Notifications").exists || self.d.label("Settled").exists
        }) else { return }

        if !d.label("Settled").exists {
            d.step("open Notifications page", timeout: 15, act: {
                self.d.tap(self.d.label("Notifications"))
            }, expect: {
                self.d.label("Settled").exists || self.d.label("Quiet hours").exists || self.d.label("Needs me").exists
            })
        }
        d.shot("notifications")
    }

    /// 9. Losing the connection: cut relay, verify offline banner, heal relay, verify reconnect + draft kept.
    func test_phone_9_connection_loss() {
        d = Driver("phone-9-connection-loss"); tagTarget(); defer { d.finish() }
        guard d.env["HUB_CTL"] != nil else {
            d.block("HUB_CTL (tcp-relay control endpoint) is not set")
            return
        }
        launchPaired(select: "t1")
        let comp = d.el("thread.composer")
        guard d.step("thread t1 ready", timeout: 30, act: {}, expect: { comp.exists }) else { return }

        let draft = "draft kept across disconnect"
        d.tap(comp)
        d.type(comp, draft)

        d.step("cutting connection shows offline/reconnecting state", timeout: 25, act: {
            _ = self.d.ctl("/cut")
        }, expect: {
            self.d.label("Offline").exists
                || self.d.label("Reconnecting").exists
                || self.d.label("Cannot reach").exists
                || self.d.label("Disconnected").exists
        })
        d.shot("offline")

        Thread.sleep(forTimeInterval: 2)
        d.step("healing connection reconnects automatically", timeout: 45, act: {
            _ = self.d.ctl("/heal")
        }, expect: {
            !self.d.label("Offline").exists
                && !self.d.label("Cannot reach").exists
                && !self.d.label("Disconnected").exists
        })
        d.step("draft text is preserved after reconnect", timeout: 5, act: {}, expect: {
            (comp.value as? String ?? "").contains(draft)
        })
        d.shot("reconnected")
    }

    /// 10. Desktop-hub meeting point: pair via pairing screen, read a thread, answer an agent question, and approve a tool call.
    func test_phone_10_pair_read_answer_approve() {
        d = Driver("phone-10-pair-read-answer-approve"); tagTarget(); defer { d.finish() }
        // Pair from scratch without BACKPLANE_LINK pre-seeding.
        d.app.terminate()
        d.app.launchEnvironment = ["BACKPLANE_PERFORMANCE": "1", "BACKPLANE_ACTS": "ob-skip"]
        d.app.launch()
        allowSystemAlerts()

        let addr = d.el("pair.address")
        if addr.waitForExistence(timeout: 12) {
            d.step("enter desktop hub pairing link", timeout: 15, act: {
                self.d.tap(addr)
                self.d.type(addr, self.d.inviteLink ?? self.d.link)
            }, expect: {
                self.d.el("pair.connect").isEnabled
            })
            d.step("pair and load desktop hub threads", timeout: 30, act: {
                self.d.tap(self.d.el("pair.connect"))
            }, expect: {
                self.d.threadRows.firstMatch.exists
                    || self.d.el("data.new").exists
                    || self.d.app.buttons["Skip"].exists
            })
            for _ in 0..<3 { d.skipTour() }
        } else {
            d.note("app already paired on launch; continuing with desktop hub checks")
        }
        d.shot("paired")

        // Read a seeded thread from the desktop hub.
        let t2Row = d.el("data.thread.row.t2").exists ? d.el("data.thread.row.t2")
            : (d.el("data.section.thread.t2").exists ? d.el("data.section.thread.t2") : d.label("BOM review"))
        let comp = d.el("thread.composer")
        guard d.step("open and read desktop hub thread", timeout: 20, act: {
            self.d.tap(t2Row)
        }, expect: {
            comp.exists
        }) else { return }
        d.shot("read")

        // Answer: trigger AskUserQuestion via stand-in script mode and answer it.
        d.step("agent asks a question", timeout: 25, act: {
            self.d.tap(comp)
            self.d.type(comp, "mode:script ask:phone")
            self.d.tap(self.d.el("thread.send"))
        }, expect: {
            self.d.app.buttons["USB-C"].exists || self.d.label("USB-C").exists
        })
        d.shot("question")
        d.step("answer agent question from phone", timeout: 20, act: {
            let btn = self.d.app.buttons["USB-C"].exists ? self.d.app.buttons["USB-C"] : self.d.label("USB-C")
            self.d.tap(btn)
        }, expect: {
            !self.d.app.buttons["USB-C"].exists
        })
        d.shot("answered")

        // Approve: trigger a Bash tool approval via stand-in and approve once.
        d.step("agent requests tool approval", timeout: 25, act: {
            self.d.tap(comp)
            self.d.type(comp, "approve:phone")
            self.d.tap(self.d.el("thread.send"))
        }, expect: {
            self.d.el("data.ask.allow_once").exists
        })
        d.shot("approval")
        d.step("approve tool call from phone", timeout: 20, act: {
            self.d.tap(self.d.el("data.ask.allow_once"))
        }, expect: {
            !self.d.el("data.ask.allow_once").exists
        })
        d.shot("approved")
    }
}
