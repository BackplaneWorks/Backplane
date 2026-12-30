package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Unit tests for the mobile-native Crew/Inbox/Bench sections contract: status pills, snooze/wake/settle fields, hardware PCB badges, and tab partitioning. */
class MobileSectionsTest {
    private fun row(j: String) = DSecRow.of(JSONObject(j))

    @Test fun parsesNewHubFields() {
        val r = row(
            """{
                "id":"t1","title":"Route USB-C diff pair","word":"running","label":"Working","tone":"run",
                "ago":"2m","project":"Mainboard","nav":"t1","settle":"",
                "snooze":[{"label":"1 hour","value":"t1|1h"},{"label":"Tomorrow","value":"t1|tomorrow"},{"label":"1 week","value":"t1|1w"}]
            }"""
        )
        assertEquals("Working", r.label)
        assertEquals("run", r.tone)
        assertEquals(3, r.snooze.size)
        assertEquals("t1|1h", r.snooze[0].value)
        assertEquals("Tomorrow", r.snooze[1].label)
        assertEquals("", r.wake)
        assertEquals("", r.settle)
    }

    @Test fun aProjectsRoomsAreUnderItAndFoldWithItAndTheRestAreInCrew() {
        val rooms = """"rooms":[{"id":"hub1|r1","kind":"room","name":"Layout","project":"Amp","delete":true,"mark":{"short":"mini"}}]"""
        val p = row("""{"id":"p1","key":"k1","kind":"project","title":"Amp",$rooms}""")
        assertEquals(listOf(DataClient.Room("r1", "Layout", "mini", true, "Amp")), p.shownRooms)
        assertTrue(p.copy(folded = true).shownRooms.isEmpty())
        // bots.list says each room's project; an older hub says none and every room stays in Crew
        val all = DataClient.Room.list(JSONArray("""[{"id":"r1","name":"Layout","project":"p1"},{"id":"r2","name":"Bots","project":""},{"id":"r3","name":"Old hub"}]"""))
        assertEquals(listOf("r2", "r3"), DataClient.Room.crew(all).map { it.id })
    }

    @Test fun partitionsInboxAndBenchAndComputesQuickJump() {
        val raw = JSONArray(
            """[
                {"id":"bub","kind":"bub","title":"","rows":[]},
                {"id":"needs","kind":"threads","title":"Needs you","count":2,"rows":[{"id":"t1","title":"A"},{"id":"t2","title":"B"}]},
                {"id":"running","kind":"threads","title":"Running","count":1,"rows":[{"id":"t3","title":"C"}]},
                {"id":"snoozed","kind":"threads","title":"Snoozed","count":3,"fold":true,"open":false,"toggle":"sec:snoozed","rows":[]},
                {"id":"pinned","kind":"projects","title":"Pinned","count":1,"rows":[{"id":"p1","key":"k1","title":"SensorBoard","hasBoard":true}]},
                {"id":"active","kind":"projects","title":"Recent","count":3,"rows":[
                    {"id":"p1","key":"k1","title":"SensorBoard","hasBoard":true},
                    {"id":"p2","key":"k2","title":"Firmware"},
                    {"id":"p3","key":"k3","title":"PowerSupply","hasBoard":true},
                    {"id":"p4","key":"k4","title":"Enclosure"}
                ]},
                {"id":"all","kind":"projects","title":"All projects","count":30,"fold":true,"open":false,"toggle":"sec:all","rows":[]},
                {"id":"quiet","kind":"projects","title":"Quiet","count":9,"fold":true,"open":false,"toggle":"sec:quiet","hint":"Nothing for two weeks, or made quiet","rows":[]}
            ]"""
        )
        val sections = DSection.list(raw)
        val p = partitionSections(sections)

        assertEquals(listOf("needs", "running", "snoozed"), p.inbox.map { it.id })
        assertEquals(listOf("pinned", "active", "all", "quiet"), p.bench.map { it.id })
        assertEquals(2, p.needsCount)
        assertEquals(1, p.runningCount)
        assertEquals(3, p.snoozedCount)
        assertFalse(p.inboxEmpty)
        assertEquals("Nothing for two weeks, or made quiet", p.bench.last().hint)

        val quick = p.quickJumpProjects(3)
        assertEquals(listOf("k1", "k2", "k3"), quick.map { it.key })
    }

    @Test fun foldedRecentStaysInBenchWhileTrulyEmptyRecentStaysHidden() {
        val foldedRecent = DSection.list(JSONArray(
            """[
                {"id":"active","kind":"projects","tab":"projects","title":"Recent","count":5,"fold":true,"open":false,"toggle":"sec:active.shut","rows":[]}
            ]"""
        ))
        val pFolded = partitionSections(foldedRecent)
        assertEquals(listOf("active"), pFolded.bench.map { it.id })
        assertTrue("folded Recent with projects must still draw its expandable header", benchShows(pFolded.bench))

        val emptyRecent = DSection.list(JSONArray(
            """[
                {"id":"active","kind":"projects","tab":"projects","title":"Recent","count":0,"fold":false,"open":true,"rows":[]}
            ]"""
        ))
        val pEmpty = partitionSections(emptyRecent)
        assertTrue("truly empty Recent stays hidden", pEmpty.bench.isEmpty())
        assertFalse(benchShows(pEmpty.bench))

        val staleFoldedRecent = DSection.list(JSONArray(
            """[
                {"id":"active","kind":"projects","tab":"projects","title":"Recent","count":0,"fold":true,"open":false,"toggle":"sec:active.shut","rows":[]}
            ]"""
        ))
        val pStale = partitionSections(staleFoldedRecent)
        assertTrue("folded Recent with count 0 stays hidden", pStale.bench.isEmpty())
        assertFalse(benchShows(pStale.bench))
    }

    @Test fun parsesHubTabsExplicitSectionTabAndIdleStaleNote() {
        val tabs = DSideTab.list(JSONArray(
            """[
                {"id":"focus","title":"Focus","count":5,"tone":"bad"},
                {"id":"projects","title":"Projects","count":41,"tone":""},
                {"id":"crew","title":"Crew","count":1,"tone":"bad"}
            ]"""
        ))
        assertEquals(3, tabs.size)
        assertEquals("Focus", tabs[0].title)
        assertEquals(5, tabs[0].count)
        assertEquals("bad", tabs[0].tone)
        assertEquals(41, tabs[1].count)

        val sections = DSection.list(JSONArray(
            """[
                {"id":"stale","kind":"note","tab":"focus","title":"Idle","count":4,"summary":"board-a, board-b, +2",
                 "headAction":{"label":"Settle 4","action":"projects-settle","value":"k1\u001fk2"},"rows":[]},
                {"id":"chats","kind":"threads","tab":"projects","title":"Chats","count":1,"rows":[{"id":"c1","title":"hi"}]}
            ]"""
        ))
        val p = partitionSections(sections)
        assertEquals(listOf("stale"), p.inbox.map { it.id })
        assertEquals(listOf("chats"), p.bench.map { it.id })
        assertTrue("Idle stale note alone keeps All clear", p.inboxEmpty)
        assertEquals(listOf("stale"), quietInbox(p.inbox).map { it.id })
        assertEquals("Settle 4", p.inbox[0].headAction?.label)
    }

    @Test fun moveToFolderListsTheFoldersAndNewFolderAsksItsName() {
        val menu = DMenuItem.thread(DMenuItem.list(JSONArray("""[{"id":"pin","label":"Pin","action":"row-pin","value":"h|t1"},
            {"id":"file","label":"Move to folder…","sub":[{"id":"folder","label":"Bring-up","action":"thread-file","value":"h|t1\u001ff1"},{"id":"new-folder","label":"New folder…","action":"folder-new-start","value":"k1\u001ft1"}]},
            {"id":"unfile","label":"Remove from folder","action":"thread-file","value":"h|t1\u001f"}]""")))
        assertEquals(listOf("pin", "file", "unfile"), menu.map { it.id })
        assertTrue(DMenuItem.isMove(menu[1]))
        assertEquals("h|t1\u001ff1", menu[1].sub[0].value)
        assertTrue(DMenuItem.isUnfile(menu[2]) && menu[2].value == "h|t1\u001f")
        assertFalse(DMenuItem.isUnfile(menu[0]) || DMenuItem.isMove(menu[0]))
        val new = menu[1].sub[1]
        assertEquals(DMenuItem.NEW_FOLDER, new.id)
        assertEquals("k1\u001fRev B\u001ft1", DMenuItem.folderNamed(new.value, "  Rev B "))
        assertEquals("a project's New folder… has no thread, and a name cannot add one", "k1\u001fRevB", DMenuItem.folderNamed("k1", "Rev\u001fB"))
        assertEquals(null, DMenuItem.folderNamed(new.value, "  "))
        assertTrue("no folder list: no item", DMenuItem.thread(DMenuItem.list(JSONArray("""[{"id":"file","label":"Move to folder…"}]"""))).isEmpty())
    }

    @Test fun aFiledThreadIsUnderItsFolder() {
        val p = DSecRow.of(JSONObject("""{"id":"p1","key":"k1","title":"amp","threads":[{"id":"t2","title":"Loose"}],
            "folders":[{"id":"f1","title":"Bring-up","count":1,"open":true,"threads":[{"id":"t1","title":"Filed"},{"id":"t3","title":"Settled","faded":true}]},{"id":"f2","title":"Later","count":2,"open":false,"threads":[]}]}"""))
        assertEquals(listOf("t2"), p.threads.map { it.id })
        assertEquals(listOf("Bring-up", "Later"), p.folders.map { it.title })
        assertEquals(listOf("t1" to false, "t3" to true), p.folders[0].threads.map { it.id to it.faded })
        assertEquals(p.folders, p.shownFolders)
        assertTrue("a folded project shows no folder", p.copy(folded = true).shownFolders.isEmpty())
        assertTrue(p.folders[0].open && !p.folders[1].open && p.folders[1].count == 2)
        assertTrue("an older hub sends none", DSecRow.of(JSONObject("""{"id":"p1"}""")).folders.isEmpty())
    }
}
