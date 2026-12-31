package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The System tab's list from the hub's `viewer.files` reply (`systems`), and its tab from `viewer.rail`. */
class ViewerSystemTest {
    private val systems = ViewerSystem.parse(JSONArray(
        """[{"title":"Stack","sch":"sys.kicad_mbsch","asm":"3d/sys.kicad_mbasm","asm_missing":true,"asm_rel":"3d/sys.kicad_mbasm",
              "unread":[{"file":"a.kicad_mbsch","why":"cut"},{"file":"b.kicad_mbasm","why":"other"},{"file":"c.kicad_mbasm","why":"closed"}],
              "boards":[{"title":"Main","path":"main/main.kicad_pcb","rel":"main/main.kicad_pcb","placed":2},
                {"title":"Gone","path":"gone/gone.kicad_pcb","rel":"","missing":true},
                {"title":"Far","path":"../far/far.kicad_pcb","rel":"","outside":true},
                {"title":"Odd","path":"odd.kicad_pcb"}]},
              {"title":"Bare","sch":"bare.kicad_mbsch"}]""",
    ))

    @Test fun boards_say_what_they_are_and_only_one_that_is_there_opens() {
        val b = systems[0].boards
        assertEquals(listOf(true, false, false, false), b.map { it.opens })
        assertEquals(listOf("Main ×2", "Gone", "Far", "Odd"), b.map { it.name })
        assertEquals(listOf("", "Missing", "Outside this project's folder", ""), b.map { ViewerSystem.note(it) })
        assertEquals("a missing board keeps its path", "gone/gone.kicad_pcb", b[1].path)
    }

    @Test fun two_systems_with_the_same_boards_each_keep_them() {
        val same = """[{"title":"Main","path":"m/m.kicad_pcb","rel":"m/m.kicad_pcb"},{"title":"IMU","path":"i/i.kicad_pcb","rel":"i/i.kicad_pcb"},{"title":"Power","path":"p/p.kicad_pcb","rel":"p/p.kicad_pcb"}]"""
        val two = ViewerSystem.parse(JSONArray("""[{"title":"S","sch":"a.kicad_mbsch","boards":$same},{"title":"S","sch":"b.kicad_mbsch","boards":$same}]"""))
        assertEquals(listOf(3, 3), two.map { it.boards.size })
        val tags = two.flatMapIndexed { i, s -> s.boards.map { it.rowTag(i) } }
        assertEquals("a row's tag is its own in both systems", 6, tags.toSet().size)
    }

    @Test fun each_file_that_cannot_be_read_says_why() {
        assertEquals("sys.kicad_mbsch · 3d/sys.kicad_mbasm", systems[0].paths)
        assertEquals("the assembly opens by its path, and not from a hub that sends none", listOf("3d/sys.kicad_mbasm", ""), systems.map { it.asmRel })
        assertEquals(
            listOf(
                "a.kicad_mbsch could not be read: the file is not complete",
                "b.kicad_mbasm could not be read: it is not a multi-board file KiCad can read",
                "c.kicad_mbasm could not be read: it cannot be opened",
                "The 3D assembly is missing: 3d/sys.kicad_mbasm",
            ),
            ViewerSystem.troubles(systems[0]),
        )
        assertEquals(emptyList<String>(), ViewerSystem.troubles(systems[1]))
        assertEquals("bare.kicad_mbsch", systems[1].paths)
        assertEquals("a hub from before them", emptyList<BoardSystem>(), ViewerSystem.parse(null))
    }

    @Test fun the_tab_is_there_when_the_hub_lists_it() {
        val r = ViewerRail.parseReply(JSONObject("""{"rail":[{"id":"mech","label":"Mech","group":"design","state":"off"},{"id":"system","label":"System","group":"design","state":"off"}],"has":{"system":true}}"""))
        assertEquals(listOf("Mech", "System"), ViewerRail.phoneTabs(r.entries, gerbersSupported = false).map { it.tab })
        assertTrue(r.has!!.available("System"))
        assertFalse(ViewerRail.parseReply(JSONObject("""{"rail":[],"has":{"board":true}}""")).has!!.available("System"))
        assertFalse("a list has no plot to watch", ViewerRail.watchesPlot("System"))
        assertFalse(ViewerRail.fallbackTabs.any { it.tab == "System" })
    }
}
