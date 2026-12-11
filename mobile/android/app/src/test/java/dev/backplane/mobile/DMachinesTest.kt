package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

/** The marks, switcher chips and "new on" choices of docs/PHONE-DATA.md (Your machines), as the hub sends them. */
class DMachinesTest {
    private val mark = """{"name":"desktop.tail.ts.net","short":"desktop","away":true,"label":"on desktop","runs":"runs on desktop"}"""
    @Test fun a_thread_of_another_machine_carries_its_mark() {
        val t = parseThread(JSONObject("""{"id":"L~t1","project":"p1","title":"x","state":"idle","updatedAt":5,"mark":$mark}"""))
        assertEquals("desktop", t.mark?.short); assertTrue(t.mark!!.away); assertEquals("runs on desktop", t.mark!!.runs); assertEquals("desktop.tail.ts.net", t.mark!!.name)
        assertNull(parseThread(JSONObject("""{"id":"t1","project":"p1","title":"x"}""")).mark)
        assertNull(parseThread(JSONObject("""{"id":"t1","project":"p1","title":"x","mark":null}""")).mark)
    }
    @Test fun a_project_says_where_it_is_and_where_a_new_thread_can_start() {
        val p = parseProject(JSONObject("""{"id":"p1","title":"R","also":"also on desktop","newOn":[{"value":"p1","label":"New thread on laptop","away":false},{"value":"L~p1","label":"New thread on desktop (away)","away":true}]}"""))
        assertEquals("also on desktop", p.also); assertEquals(listOf("p1", "L~p1"), p.newOn.map { it.value }); assertTrue(p.newOn[1].away); assertNull(p.mark)
        assertEquals("on desktop", parseProject(JSONObject("""{"id":"L~p2","title":"S","mark":$mark}""")).mark?.label)
    }
    @Test fun the_switcher_chips_are_the_hubs() {
        val c = parseChips(org.json.JSONArray("""[{"value":"","label":"All","on":true,"away":false,"hint":"Every machine"},{"value":"desk","label":"desk","on":false,"away":true,"hint":"desk · away"}]"""))
        assertEquals(listOf("", "desk"), c.map { it.value }); assertTrue(c[0].on); assertTrue(c[1].away); assertEquals("desk · away", c[1].hint)
        assertTrue(parseChips(null).isEmpty())
    }
    @Test fun machines_act_open_url_accepts_only_http_or_https() {
        assertEquals("https://enterprise.example.com/v1/auth/oauth/start?x=1", machinesActOpenUrl(JSONObject("""{"url":"https://enterprise.example.com/v1/auth/oauth/start?x=1"}""")))
        assertNull(machinesActOpenUrl(JSONObject("""{"url":"javascript:alert(1)"}""")))
        assertNull(machinesActOpenUrl(JSONObject("""{"url":""}""")))
        assertNull(machinesActOpenUrl(JSONObject("""{}""")))
    }
    @Test fun machines_secret_save_trims_codes_and_clears_only_on_success() {
        assertEquals(mapOf("sikeys" to "CODE#STATE", "other" to " keep "), machinesActFields("secret-save", mapOf("sikeys" to "  CODE#STATE\r\n", "other" to " keep ")))
        assertEquals(mapOf("sicode" to "SYNC#1"), machinesActFields("secret-save", mapOf("sicode" to "\nSYNC#1 \n")))
        assertEquals(mapOf("sikeys" to " raw\n"), machinesActFields("machine-signin", mapOf("sikeys" to " raw\n")))
        assertEquals("sikeys", machinesClearField("secret-save", "@signin\u001fp1\u001fclaude", true))
        assertEquals("sicode", machinesClearField("secret-save", "@signin-sync", true))
        assertNull(machinesClearField("secret-save", "@signin\u001fp1\u001fclaude", false))
        assertNull(machinesClearField("machine-signin-stop", "p1\u001fclaude", true))
    }
    @Test fun machines_pending_feedback_guards_double_submit_and_clears() {
        assertEquals("Moving…", machinesPendingLabel("machine-home", "p1"))
        assertEquals("Moving…", machinesPendingLabel("machine-home-replace", "p1"))
        assertEquals("Reclaiming…", machinesPendingLabel("machine-home-reclaim", "reclaim"))
        assertEquals("Checking…", machinesPendingLabel("machine-home-preflight", "p1"))
        assertEquals("Updating…", machinesPendingLabel("fleet-update-start", "p1"))
        assertEquals("Retrying…", machinesPendingLabel("fleet-update-retry", "p1"))
        assertEquals("Cancelling…", machinesPendingLabel("fleet-update-cancel", ""))
        assertEquals("Moving…", machinesPendingLabel("alwayson-move", "p1"))
        assertEquals("Moving…", machinesPendingLabel("alwayson-move-replace", "p1"))
        assertEquals("Sending…", machinesPendingLabel("secret-save", "@signin\u001fp1\u001fclaude"))
        assertEquals("Sending…", machinesPendingLabel("secret-save", "@signin-sync"))
        assertNull(machinesPendingLabel("secret-save", "mcp-gh\u001ftoken"))
        assertEquals("Starting…", machinesPendingLabel("machine-signin", "p1\u001fclaude"))
        assertEquals("Installing…", machinesPendingLabel("machine-signin-install", "p1\u001fgrok"))
        assertEquals("Checking…", machinesPendingLabel("machine-signin-open", "p1"))
        assertEquals("Connecting…", machinesPendingLabel("enterprise-connect", "vm1"))
        assertEquals("Connecting…", machinesPendingLabel("enterprise-vm-connect", "vm1"))
        assertNull(machinesPendingLabel("copy", "abc"))

        val pending = PageActionPending()
        assertTrue(pending.start("alwayson-move", "p1"))
        assertEquals("Moving…", pending.labelFor("alwayson-move", "p1"))
        assertFalse("double-submit must be blocked while in flight", pending.start("alwayson-move", "p1"))
        pending.finish("alwayson-move", "p1")
        assertFalse(pending.isPending("alwayson-move", "p1"))
        assertTrue(pending.start("alwayson-move", "p1"))

        assertTrue(pending.start("secret-save", "@signin\u001fp1\u001fclaude"))
        assertEquals("Sending…", pending.labelFor("secret-save", "@signin\u001fp1\u001fclaude"))
        assertFalse(pending.start("secret-save", "@signin\u001fp1\u001fclaude"))
        pending.finish("secret-save", "@signin\u001fp1\u001fclaude")
        assertNull(pending.labelFor("secret-save", "@signin\u001fp1\u001fclaude"))
    }
}
