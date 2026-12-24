package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

/** The marks, switcher chips and "new on" choices of docs/PHONE-DATA.md (Your machines), as the hub sends them. */
class DMachinesTest {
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
