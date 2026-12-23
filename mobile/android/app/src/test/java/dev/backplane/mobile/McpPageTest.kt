package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

// Settings > MCP servers on the phone (native/host/src/mcpx/page.rs draws it): which rows it draws by kind, the buttons a card keeps,
// the page state it keeps from the hub, and what is typed (sent, held back, emptied).
class McpPageTest {
    private fun o(s: String) = JSONObject(s)

    @Test fun typedFieldsAreSentButAVaultFieldNever() {
        val f = McpForm()
        assertEquals("the hub's value until it is typed over", "uvx x", f.shown("mcmd", "uvx x"))
        f.type("mpaste", "{\"mcpServers\":{}}"); f.typeVault("GitHub\u001fmsec", "ghp_secret_value")
        assertEquals("{\"mcpServers\":{}}", f.shown("mpaste", ""))
        assertEquals(setOf("mpaste"), f.sent().keySet())
        assertFalse(f.sent().toString().contains("ghp_secret_value"))
        assertEquals("ghp_secret_value", f.vault("GitHub\u001fmsec")); assertEquals("", f.vault("Other\u001fmsec"))
        // a view change empties the form fields typed, not the paste; an Add empties everything, the vault's text too
        f.type("mname", "docs"); assertTrue(f.after("mcp-view", "add")); assertFalse(f.has("mname")); assertTrue(f.has("mpaste"))
        assertFalse(f.after("mcp-view", "open:x"))
        assertTrue(f.after("mcp-add", "")); assertFalse(f.has("mpaste")); assertEquals("", f.vault("GitHub\u001fmsec"))
        assertFalse("nothing left to empty", f.after("mcp-add", ""))
    }

    @Test fun onlyTheFormsFieldsParseAsTheyAreTyped() {
        for (n in listOf("mpaste", "mcmd", "menv", "mcwd", "murl", "mhdr", "mname")) assertTrue(n, McpPage.live(n))
        assertFalse(McpPage.live("msec")); assertFalse(McpPage.live("mgarg"))
        assertTrue(McpPage.LIVE_MS in 150L..400L); assertTrue(McpPage.REFRESH_MS in 3000L..6000L)
    }

    @Test fun vaultSaveTilesAndColours() {
        assertEquals("mcp-github-authorization" to "MCP server github: Authorization", McpPage.unpack("mcp-github-authorization\u001fMCP server github: Authorization\u001f"))
        assertEquals("" to "", McpPage.unpack(""))
        assertEquals("GitHub\u001fmsec", McpPage.vaultKey(o("""{"label":"GitHub"}"""), "msec"))
        assertTrue(McpPage.isVault(o("""{"name":"msec","vault":true}"""))); assertFalse(McpPage.isVault(o("""{"name":"mname"}""")))
        assertEquals(0xFF24292FL, McpPage.hex("#24292f")); assertNull(McpPage.hex("24292f")); assertNull(McpPage.hex("#zz0000")); assertNull(McpPage.hex(""))
        assertTrue(McpPage.tileScale("GH") < McpPage.tileScale("B"))
    }
}
