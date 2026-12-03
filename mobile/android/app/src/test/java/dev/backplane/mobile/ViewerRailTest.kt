package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ViewerRailTest {
    @Test fun filters_tools_and_unsupported_ids_preserving_hub_order() {
        val json = JSONArray(
            """
            [
              {"id":"files","label":"Files","group":"work","state":"off"},
              {"id":"board","label":"Board","group":"design","state":"disabled","why":"No board in this project"},
              {"id":"schematic","label":"Schematic","group":"design","state":"on"},
              {"id":"gerbers","label":"Gerbers","group":"design","state":"off"},
              {"id":"simulation","label":"Simulation","group":"design","state":"off"},
              {"id":"terminal","label":"Terminal","group":"tools","state":"off"},
              {"id":"commands","label":"Commands","group":"tools","state":"off"},
              {"id":"unknown","label":"Unknown","group":"work","state":"off"}
            ]
            """
        )
        val entries = ViewerRail.parse(json)

        val noGerb = ViewerRail.phoneTabs(entries, gerbersSupported = false)
        assertEquals(listOf("Files", "Board", "Schematic"), noGerb.map { it.tab })
        assertEquals(listOf("Files", "Board", "Schematic"), noGerb.map { it.label })
        assertTrue(noGerb[1].disabled)
        assertEquals("No board in this project", noGerb[1].why)
        assertTrue(noGerb[2].on)
        assertFalse(noGerb[2].disabled)

        val withGerb = ViewerRail.phoneTabs(entries, gerbersSupported = true)
        assertEquals(listOf("Files", "Board", "Schematic", "Gerbers"), withGerb.map { it.tab })
    }

    @Test fun authoritative_empty_reply_stays_empty_and_distinguishes_loading_failure_and_no_feature() {
        assertTrue(ViewerRail.phoneTabs(emptyList(), gerbersSupported = false).isEmpty())
        assertTrue(
            ViewerRail.phoneTabs(
                listOf(
                    ViewerRailEntry("terminal", "Terminal", "tools", "off"),
                    ViewerRailEntry("simulation", "Simulation", "design", "off"),
                ),
                gerbersSupported = false,
            ).isEmpty(),
        )

        val staticTabs = listOf("Board", "Schematic", "3D", "Mech", "Files", "Diff", "Review", "Browser")

        val noFeat = ViewerRailState(threadId = "t1")
        assertEquals(staticTabs, noFeat.strip(hasRail = false, gerbersSupported = false).map { it.tab })

        val (loading, req1) = noFeat.beginRequest("t1", hasRail = true)
        assertTrue(loading.strip(hasRail = true, gerbersSupported = false).isEmpty())

        val failedNoGood = loading.onFailure(req1, hasRail = true)
        assertEquals(staticTabs, failedNoGood.strip(hasRail = true, gerbersSupported = false).map { it.tab })

        val (loading2, req2) = failedNoGood.beginRequest("t1", hasRail = true)
        val emptyOut = loading2.onReply(req2, emptyList(), hasRail = true, gerbersSupported = false, currentTab = "Board", hasFileLink = false)
        assertTrue(emptyOut.accepted)
        assertEquals("", emptyOut.tab)
        assertTrue(emptyOut.stopWatch)
        assertTrue(emptyOut.state.strip(hasRail = true, gerbersSupported = false).isEmpty())

        val good = listOf(
            ViewerRailEntry("files", "Files", "work", "on"),
            ViewerRailEntry("diff", "Diff", "work", "off"),
        )
        val (loading3, req3) = emptyOut.state.beginRequest("t1", hasRail = true)
        val goodOut = loading3.onReply(req3, good, hasRail = true, gerbersSupported = false, currentTab = "", hasFileLink = false)
        assertEquals(listOf("Files", "Diff"), goodOut.state.strip(hasRail = true, gerbersSupported = false).map { it.tab })
        assertEquals("Files", goodOut.tab)

        val (loading4, req4) = goodOut.state.beginRequest("t1", hasRail = true)
        val failedAfterGood = loading4.onFailure(req4, hasRail = true)
        assertEquals(listOf("Files", "Diff"), failedAfterGood.strip(hasRail = true, gerbersSupported = false).map { it.tab })
    }

    @Test fun reconciles_against_has_even_when_removed_gerbers_entry_is_marked_on() {
        val reply = ViewerRail.parseReply(
            JSONObject(
                """
                {
                  "rail": [
                    {"id":"gerbers","label":"Gerbers","group":"design","state":"on"},
                    {"id":"files","label":"Files","group":"work","state":"off"}
                  ],
                  "has": {"board": false, "schematic": false, "mech": false, "gerbers": false}
                }
                """
            )
        )
        val (s1, req1) = ViewerRailState(threadId = "t1").beginRequest("t1", hasRail = true)
        val out = s1.onReply(req1, reply.entries, has = reply.has, hasRail = true, gerbersSupported = true, currentTab = "Gerbers", hasFileLink = false)
        assertTrue(out.accepted)
        assertEquals("Files", out.tab)
        assertTrue(out.stopWatch)
    }

    @Test fun drops_reply_with_older_local_selection_seq_and_requests_refetch() {
        val entries = listOf(
            ViewerRailEntry("board", "Board", "design", "disabled", "No board"),
            ViewerRailEntry("schematic", "Schematic", "design", "on"),
            ViewerRailEntry("files", "Files", "work", "off"),
        )
        val (s1, req1) = ViewerRailState(threadId = "t1").beginRequest("t1", hasRail = true)
        val afterLocal = s1.onLocalSelect()
        // Even if current tab is "Board" (disabled in the stale reply), an older localSelectionSeq reply is dropped and triggers refetch
        val staleLocal = afterLocal.onReply(req1, entries, hasRail = true, gerbersSupported = false, currentTab = "Board", hasFileLink = false)
        assertFalse(staleLocal.accepted)
        assertTrue(staleLocal.refetch)
        assertFalse(staleLocal.stopWatch)
        assertEquals("Board", staleLocal.tab)

        // Fresh request with matching localSelectionSeq reconciles normally
        val (s2, req2) = afterLocal.beginRequest("t1", hasRail = true)
        val fresh = s2.onReply(req2, entries, hasRail = true, gerbersSupported = false, currentTab = "Board", hasFileLink = false)
        assertTrue(fresh.accepted)
        assertFalse(fresh.refetch)
        assertEquals("Schematic", fresh.tab)
        // Moving watch-owning Board -> watch-owning Schematic does NOT fire a separate stopWatch
        assertFalse(fresh.stopWatch)

        // Older request id, another thread, and feature loss are dropped with refetch = false
        val (s3, req3) = fresh.state.beginRequest("t1", hasRail = true)
        val (s4, req4) = s3.beginRequest("t1", hasRail = true)
        assertFalse(s4.onReply(req3, emptyList(), hasRail = true, gerbersSupported = false, currentTab = "Schematic", hasFileLink = false).accepted)
        val (otherThread, _) = s4.beginRequest("t2", hasRail = true)
        assertFalse(otherThread.onReply(req4, entries, hasRail = true, gerbersSupported = false, currentTab = "Schematic", hasFileLink = false).accepted)
        val lost = s4.onFeatureChanged(hasRail = false)
        assertEquals(ViewerRail.fallbackTabs, lost.strip(hasRail = false, gerbersSupported = false))
        assertFalse(lost.onReply(req4, entries, hasRail = false, gerbersSupported = false, currentTab = "Schematic", hasFileLink = false).accepted)
    }

    @Test fun disabled_tab_tap_issues_zero_watches_and_records_why() {
        val tabs = ViewerRail.phoneTabs(
            listOf(
                ViewerRailEntry("board", "Board", "design", "disabled", "No board in this project"),
                ViewerRailEntry("files", "Files", "work", "on"),
            ),
            gerbersSupported = false,
        )
        val s0 = ViewerRailState(threadId = "t1", status = ViewerRailStatus.LOADED, hasGood = true)
        val tapDisabled = s0.tap(tabs[0], currentTab = "Files")
        assertEquals("Files", tapDisabled.tab)
        assertFalse(tapDisabled.tabChanged)
        assertFalse(tapDisabled.shouldWatch)
        assertFalse(tapDisabled.stopWatch)
        assertEquals("No board in this project", tapDisabled.state.disabledWhy)
        assertEquals(0, tapDisabled.state.localSelectionSeq)

        val tapEnabled = tapDisabled.state.tap(tabs[1], currentTab = "Board")
        assertEquals("Files", tapEnabled.tab)
        assertTrue(tapEnabled.tabChanged)
        assertFalse(tapEnabled.shouldWatch)
        assertTrue(tapEnabled.stopWatch)
        assertEquals("", tapEnabled.state.disabledWhy)
        assertEquals(1, tapEnabled.state.localSelectionSeq)
    }

    @Test fun controller_orders_watch_replacement_and_refetches_stale_local_selection_over_fake_transport() {
        val log = mutableListOf<String>()
        var nextFetchReply: ViewerRailReply? = null
        val transport = object : ViewerRailTransport {
            override fun fetchRail(threadId: String, page: String, diff: Boolean): ViewerRailReply? {
                log += "fetch:$threadId:$page"
                return nextFetchReply
            }
            override fun watch(threadId: String, kind: String) {
                log += "watch:$threadId:$kind"
            }
            override fun stopWatch(threadId: String) {
                log += "stop:$threadId"
            }
        }
        val ctrl = ViewerRailController(transport, ViewerRailState(threadId = "t1"), tab = "Board")

        // 1. Reconcile Board -> Schematic when has.board becomes false: destination replaces watch directly, ZERO stopWatch calls
        val (s1, req1) = ctrl.state.beginRequest("t1", hasRail = true)
        ctrl.state = s1
        val r1 = ViewerRailReply(
            entries = listOf(
                ViewerRailEntry("board", "Board", "design", "on"),
                ViewerRailEntry("schematic", "Schematic", "design", "off"),
                ViewerRailEntry("files", "Files", "work", "off"),
            ),
            has = ViewerRailHas(board = false, schematic = true, mech = false, gerbers = false),
        )
        ctrl.applyReply(req1, r1, hasRail = true, gerbersSupported = true)
        assertEquals("Schematic", ctrl.tab)
        assertEquals(listOf("watch:t1:schematic"), log)

        // 2. Local tap moves to Gerbers while a request is in flight; stale reply is dropped and triggers refetch;
        //    fresh reply reports has.gerbers == false -> awaits stopWatch before landing on Files (non-watch tab)
        log.clear()
        val (s2, req2) = ctrl.state.beginRequest("t1", hasRail = true)
        ctrl.state = s2
        ctrl.selectLocal("Gerbers")
        assertEquals(listOf("watch:t1:gerbers"), log)
        log.clear()

        nextFetchReply = ViewerRailReply(
            entries = listOf(
                ViewerRailEntry("gerbers", "Gerbers", "design", "on"),
                ViewerRailEntry("files", "Files", "work", "off"),
            ),
            has = ViewerRailHas(board = false, schematic = false, mech = false, gerbers = false),
        )
        ctrl.applyReply(req2, r1, hasRail = true, gerbersSupported = true)
        assertEquals("Files", ctrl.tab)
        assertEquals(listOf("fetch:t1:gerbers", "stop:t1"), log)
    }

    @Test fun split_requires_both_board_and_schematic_matching_hub() {
        assertFalse(ViewerRailHas(board = true, schematic = false, mech = false, gerbers = false).available("Split"))
        assertFalse(ViewerRailHas(board = false, schematic = true, mech = false, gerbers = false).available("Split"))
        assertTrue(ViewerRailHas(board = true, schematic = true, mech = false, gerbers = false).available("Split"))

        val entries = listOf(
            ViewerRailEntry("board", "Board", "design", "off"),
            ViewerRailEntry("schematic", "Schematic", "design", "disabled", "No schematic in this project"),
            ViewerRailEntry("split", "Split", "layout", "on"),
        )
        val (s1, req1) = ViewerRailState(threadId = "t1").beginRequest("t1", hasRail = true)
        val out = s1.onReply(
            req1,
            entries,
            has = ViewerRailHas(board = true, schematic = false, mech = false, gerbers = false),
            hasRail = true,
            gerbersSupported = false,
            currentTab = "Split",
            hasFileLink = false,
        )
        assertTrue(out.accepted)
        assertEquals("Board", out.tab)
        assertFalse(out.stopWatch)
    }

    @Test fun layout_split_omitted_from_strip_mech_in_design_and_split_toggle_switches_cleanly() {
        val grouped = listOf(
            ViewerRailEntry("board", "Board", "design", "off"),
            ViewerRailEntry("schematic", "Schematic", "design", "off"),
            ViewerRailEntry("3d", "3D", "design", "off"),
            ViewerRailEntry("mech", "Mech", "design", "off"),
            ViewerRailEntry("split", "Split", "layout", "on"),
            ViewerRailEntry("files", "Files", "work", "off"),
        )
        val tabs = ViewerRail.phoneTabs(grouped, gerbersSupported = false)
        assertEquals(listOf("Board", "Schematic", "3D", "Mech", "Files"), tabs.map { it.tab })

        val (s1, req1) = ViewerRailState(threadId = "t1").beginRequest("t1", hasRail = true)
        val both = ViewerRailHas(board = true, schematic = true, mech = true, gerbers = false)
        val keepSplit = s1.onReply(req1, grouped, has = both, hasRail = true, gerbersSupported = false, currentTab = "Split", hasFileLink = false)
        assertTrue(keepSplit.accepted)
        assertEquals("Split", keepSplit.tab)
        assertFalse(keepSplit.stopWatch)

        assertEquals(ViewerSplitToggle(available = true, active = false, visible = true), keepSplit.state.splitToggle(hasRail = true, currentTab = "Board"))
        assertEquals(ViewerSplitToggle(available = true, active = false, visible = false), keepSplit.state.splitToggle(hasRail = true, currentTab = "Files"))
        assertEquals(ViewerSplitToggle(available = true, active = true, visible = true), keepSplit.state.splitToggle(hasRail = true, currentTab = "Split"))

        val enter = keepSplit.state.toggleSplit(currentTab = "Schematic", lastDesignTab = "Schematic")
        assertEquals("Split", enter.tab)
        assertTrue(enter.tabChanged && enter.shouldWatch && !enter.stopWatch)

        val exit = enter.state.toggleSplit(currentTab = "Split", lastDesignTab = "Schematic")
        assertEquals("Schematic", exit.tab)
        assertTrue(exit.tabChanged && exit.shouldWatch && !exit.stopWatch)
    }

    @Test fun fold_omits_disabled_rows_and_badge_parses_pill_and_dot() {
        val raw = org.json.JSONObject(
            """
            {
              "rail": [
                {"id": "board", "label": "Board", "group": "design", "state": "disabled", "why": "No board", "fold": true},
                {"id": "files", "label": "Files", "group": "work", "state": "on"},
                {"id": "diff", "label": "Diff", "group": "work", "state": "off", "badge": {"text": "4", "tone": "accent"}},
                {"id": "review", "label": "Review", "group": "work", "state": "off", "badge": {"text": "99+", "tone": "bad"}},
                {"id": "browser", "label": "Browser", "group": "work", "state": "off", "badge": {"tone": "ok"}}
              ]
            }
            """.trimIndent()
        )
        val parsed = ViewerRail.parseReply(raw)
        val tabs = ViewerRail.phoneTabs(parsed.entries, gerbersSupported = false)
        assertEquals(listOf("Files", "Diff", "Review", "Browser"), tabs.map { it.tab })
        assertEquals(null, tabs[0].badge)
        assertEquals(ViewerRailBadge("4", "accent"), tabs[1].badge)
        assertFalse(tabs[1].badge!!.isDot)
        assertEquals(ViewerRailBadge("99+", "bad"), tabs[2].badge)
        assertEquals(ViewerRailBadge("", "ok"), tabs[3].badge)
        assertTrue(tabs[3].badge!!.isDot)
        assertTrue(tabs.all { it.group == "work" })
    }

    @Test fun gerbers_folded_under_board_exposes_header_toggle_and_keeps_board_lit() {
        val raw = org.json.JSONObject(
            """
            {
              "rail": [
                {"id": "board", "label": "Board", "group": "design", "state": "off"},
                {"id": "gerbers", "label": "Gerbers", "group": "design", "state": "on", "fold": true, "under": "board"},
                {"id": "files", "label": "Files", "group": "work", "state": "off"}
              ],
              "has": {"board": true, "schematic": false, "mech": false, "gerbers": true}
            }
            """.trimIndent()
        )
        val parsed = ViewerRail.parseReply(raw)
        val tabs = ViewerRail.phoneTabs(parsed.entries, gerbersSupported = true)
        assertEquals(listOf("Board", "Files"), tabs.map { it.tab })
        assertTrue(ViewerRail.isTabLit(tabs[0], "Gerbers", parsed.entries))

        val (s1, req1) = ViewerRailState(threadId = "t1").beginRequest("t1", hasRail = true)
        val out = s1.onReply(req1, parsed.entries, has = parsed.has, hasRail = true, gerbersSupported = true, currentTab = "Board", hasFileLink = false)
        assertTrue(out.accepted)
        assertEquals("Gerbers", out.tab)
        assertEquals(ViewerGerbersToggle(available = true, active = true, visible = true), out.state.gerbersToggle(hasRail = true, gerbersSupported = true, currentTab = "Gerbers"))
        assertEquals(ViewerGerbersToggle(available = true, active = false, visible = true), out.state.gerbersToggle(hasRail = true, gerbersSupported = true, currentTab = "Board"))
        assertEquals("Board", out.state.toggleGerbers("Gerbers").tab)
    }

    @Test fun project_rail_decodes_mode_host_preserves_sticky_prefer_and_handles_project_home_ensure() {
        assertEquals("p1", ViewerRail.projectIdFromThreadId("project-home-p1"))
        assertEquals(null, ViewerRail.projectIdFromThreadId("project-home-"))
        assertEquals(null, ViewerRail.projectIdFromThreadId("t1"))
        assertTrue(ViewerRail.canUseProjectRail("p1"))
        assertFalse(ViewerRail.canUseProjectRail("link~p1"))
        assertFalse(ViewerRail.canUseProjectRail("chats"))
        assertFalse(ViewerRail.canUseProjectRail(""))
        assertTrue(ViewerRail.needsEnsuredThread("Diff"))
        assertTrue(ViewerRail.needsEnsuredThread("Browser"))
        assertFalse(ViewerRail.needsEnsuredThread("Files"))
        assertFalse(ViewerRail.needsEnsuredThread("Board"))
        assertFalse(ViewerRail.needsEnsuredThread("Review"))

        val raw = JSONObject(
            """
            {
              "mode": "project",
              "host": "t42",
              "has": {"board": true, "schematic": true, "mech": true, "gerbers": false},
              "rail": [
                {"id": "board", "label": "Board", "group": "design", "state": "off"},
                {"id": "schematic", "label": "Schematic", "group": "design", "state": "off"},
                {"id": "3d", "label": "3D", "group": "design", "state": "off"},
                {"id": "mech", "label": "Mech", "group": "design", "state": "off"},
                {"id": "files", "label": "Files", "group": "work", "state": "off"},
                {"id": "diff", "label": "Diff", "group": "work", "state": "off", "badge": {"text": "3", "tone": "accent"}},
                {"id": "review", "label": "Review", "group": "work", "state": "off", "badge": {"text": "2", "tone": "bad"}},
                {"id": "browser", "label": "Browser", "group": "work", "state": "off", "badge": {"tone": "ok"}},
                {"id": "terminal", "label": "Terminal", "group": "tools", "state": "off"}
              ]
            }
            """.trimIndent()
        )
        val reply = ViewerRail.parseReply(raw)
        assertEquals("project", reply.mode)
        assertEquals("t42", reply.host)

        val (ps1, req1) = ProjectRailState().beginRequest("p1", hasRail = true)
        assertEquals("", req1.prefer)
        val loaded = ps1.onReply(req1, reply, hasRail = true)
        val strip = loaded.strip(hasRail = true, gerbersSupported = false, hasBoards = true)
        assertEquals(listOf("Board", "Schematic", "3D", "Mech", "Files", "Diff", "Review", "Browser"), strip.map { it.tab })
        assertEquals(ViewerRailBadge("3", "accent"), strip[5].badge)
        assertEquals(ViewerRailBadge("2", "bad"), strip[6].badge)
        assertEquals(ViewerRailBadge("", "ok"), strip[7].badge)
        assertEquals(ProjectRailTapTarget("t42", "Diff", needsEnsure = false), loaded.targetForTap(strip[5]))

        val (ps2, req2) = loaded.beginRequest("p1", hasRail = true)
        assertEquals("t42", req2.prefer)

        val threadless = ViewerRailReply(
            entries = listOf(
                ViewerRailEntry("files", "Files", "work", "off"),
                ViewerRailEntry("diff", "Diff", "work", "off"),
                ViewerRailEntry("browser", "Browser", "work", "off"),
            ),
            mode = "project",
            host = "project-home-p2",
        )
        val (pt1, ptReq1) = ps2.beginRequest("p2", hasRail = true)
        assertEquals("", ptReq1.prefer)
        assertEquals(pt1, pt1.onReply(req2, reply, hasRail = true))
        val ptLoaded = pt1.onReply(ptReq1, threadless, hasRail = true)
        val codeStrip = ptLoaded.strip(hasRail = true, gerbersSupported = false, hasBoards = false)
        assertEquals(listOf("Files", "Diff", "Browser"), codeStrip.map { it.tab })
        assertEquals(ProjectRailTapTarget("project-home-p2", "Files", needsEnsure = false), ptLoaded.targetForTap(codeStrip[0]))
        assertEquals(ProjectRailTapTarget("project-home-p2", "Diff", needsEnsure = true), ptLoaded.targetForTap(codeStrip[1]))
        assertEquals(ProjectRailTapTarget("project-home-p2", "Browser", needsEnsure = true), ptLoaded.targetForTap(codeStrip[2]))

        val ptEnsured = ptLoaded.applyEnsuredHost("t99")
        assertEquals(ProjectRailTapTarget("t99", "Diff", needsEnsure = false), ptEnsured.targetForTap(codeStrip[1]))
        val (_, ptReq2) = ptEnsured.beginRequest("p2", hasRail = true)
        assertEquals("t99", ptReq2.prefer)

        val (pf1, _) = ProjectRailState().beginRequest("link~p9", hasRail = true)
        assertEquals(listOf("Board", "Schematic", "3D", "Files"), pf1.strip(hasRail = true, gerbersSupported = false, hasBoards = true).map { it.tab })
        assertEquals(listOf("Files"), pf1.strip(hasRail = true, gerbersSupported = false, hasBoards = false).map { it.tab })
    }

    @Test fun version_skew_without_rail_project_routes_project_home_via_thread_and_falls_back() {
        // Hub advertises `rail` but not `rail.project` -> viewer sends `{thread: "project-home-..."}`
        assertEquals(ViewerRailTarget.Thread("project-home-p1"), ViewerRail.railTarget("project-home-p1", hasProjectRail = false))
        // Hub advertises `rail.project` -> local project-home routes via `{project: pid}`
        assertEquals(ViewerRailTarget.Project("p1"), ViewerRail.railTarget("project-home-p1", hasProjectRail = true))
        // Far project-home and normal threads always route via `{thread: ...}`
        assertEquals(ViewerRailTarget.Thread("project-home-link~p1"), ViewerRail.railTarget("project-home-link~p1", hasProjectRail = true))
        assertEquals(ViewerRailTarget.Thread("t1"), ViewerRail.railTarget("t1", hasProjectRail = true))
        // Project page strip gated on `rail && rail.project` falls back to `card.boards + Files`
        val (skewState, _) = ProjectRailState().beginRequest("p1", hasRail = false)
        assertEquals(ViewerRailStatus.NO_FEATURE, skewState.status)
        assertEquals(listOf("Board", "Schematic", "3D", "Files"), skewState.strip(hasRail = false, gerbersSupported = false, hasBoards = true).map { it.tab })
    }
}
