package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UsageSheetTest {
    @Test
    fun sparkBarHeightEnforcesMinVisibleForNonZero() {
        assertEquals(1f, usageSparkBarHeightDp(0f, 28f), 0.01f)
        assertEquals(2f, usageSparkBarHeightDp(0.01f, 28f), 0.01f)
        assertEquals(14f, usageSparkBarHeightDp(0.5f, 28f), 0.01f)
        assertEquals(28f, usageSparkBarHeightDp(1.5f, 28f), 0.01f)
    }

    @Test
    fun compactUnpricedNoteCollapsesLegacyArray() {
        val explicit = JSONObject().put("unpricedNote", "2 models have no published rate: a, b")
        assertEquals("2 models have no published rate: a, b", compactUnpricedNoteFromJson(explicit))

        val legacy = JSONObject().put(
            "unpriced",
            JSONArray(listOf("No cost data for gpt-6.1-terra", "No cost data for custom-x")),
        )
        assertEquals("2 models have no published rate: gpt-6.1-terra, custom-x", compactUnpricedNoteFromJson(legacy))

        val empty = JSONObject()
        assertEquals("", compactUnpricedNoteFromJson(empty))
    }

    @Test
    fun parseUsagePayloadExtractsModelRolesAndSparkBars() {
        val json = JSONObject(
            """
            {
              "kind": "bot",
              "botName": "Bub",
              "model": "gemini-4-neon",
              "window": "1M context",
              "ctx": {"big": "6%", "line": "65.2k of 1M", "room": "935k left", "frac": 0.065, "tone": ""},
              "totals": [{
                "title": "This chat",
                "tokens": "18.4M",
                "cost": "~$14.28",
                "sub": "142 turns · 91% cache hits",
                "taskDelta": "+209k in 1 task · $0.0176",
                "sparkBars": [
                  {"frac": 0.25, "tokens": "31k", "model": "gemini-4-neon", "age": "5m ago", "colorIdx": 0},
                  {"frac": 1.0, "tokens": "124k", "model": "claude-fable-5-2[1m]", "age": "1m ago", "colorIdx": 1}
                ]
              }],
              "modelRoles": [
                {
                  "model": "gemini-4-neon",
                  "provider": "Antigravity",
                  "roles": ["Main chat", "Mailroom triage"],
                  "turns": 42,
                  "turnsLabel": "42 turns",
                  "tokens": "1.84M",
                  "cacheHitLabel": "89% cache",
                  "cost": "~$1.42",
                  "priced": true,
                  "share": 0.64,
                  "colorIdx": 0
                },
                {
                  "model": "custom-unpriced",
                  "provider": "Codex",
                  "roles": ["Routines"],
                  "turns": 3,
                  "turnsLabel": "3 turns",
                  "tokens": "48k",
                  "cost": "",
                  "priced": false,
                  "share": 0.08,
                  "colorIdx": 1
                }
              ],
              "unpricedNote": "1 model has no published rate: custom-unpriced"
            }
            """.trimIndent(),
        )
        val parsed = parseUsagePayload(json)
        assertEquals("Bub", parsed.botName)
        assertNotNull(parsed.ctx)
        assertEquals("6%", parsed.ctx?.big)
        assertEquals(1, parsed.totals.size)
        assertEquals("+209k in 1 task · $0.0176", parsed.totals[0].taskDelta)
        assertEquals(2, parsed.totals[0].sparkBars.size)
        assertEquals(2, parsed.modelRoles.size)
        assertTrue(parsed.modelRoles[0].priced)
        assertEquals("~$1.42", parsed.modelRoles[0].cost)
        assertFalse(parsed.modelRoles[1].priced)
        assertEquals("—", parsed.modelRoles[1].cost)
        assertEquals("1 model has no published rate: custom-unpriced", parsed.unpricedNote)
    }

    @Test
    fun parseUsageModelBreakdownHandlesStructuredAndTipFallback() {
        val structured = UsageModelRoleData(
            model = "gemini-4-neon",
            provider = "Antigravity",
            roles = listOf("Main chat"),
            turnsLabel = "973 turns",
            tokens = "1.53B",
            cacheHitLabel = "94% cache",
            cost = "~$471.80",
            priced = true,
            share = 0.5f,
            colorIdx = 0,
            input = "82.1M",
            cacheRead = "1.44B",
            output = "6.2M",
            tip = "",
        )
        val cells1 = parseUsageModelBreakdown(structured)
        assertEquals(3, cells1.size)
        assertEquals("82.1M", cells1[0].value)
        assertEquals("1.44B", cells1[1].value)
        assertEquals("6.2M", cells1[2].value)

        val fromTip = structured.copy(
            input = "",
            cacheRead = "",
            output = "",
            tip = "39 turns · 931,342,581 tokens (62,137,228 in · 867,172,143 cache · 2,033,210 out) · ~$346.99",
        )
        val cells2 = parseUsageModelBreakdown(fromTip)
        assertEquals(3, cells2.size)
        assertEquals("62.1M", cells2[0].value)
        assertEquals("867M", cells2[1].value)
        assertEquals("2.0M", cells2[2].value)
    }

    @Test
    fun threadInspectActionsIncludesUsageBeforeContextAndWorksWithoutContextFeature() {
        Tr.fixed = "en"
        try {
            var usageOpened = false
            var contextOpened = false
            val both = threadInspectActions(
                onUsage = { usageOpened = true },
                hasThreadContext = true,
                onContext = { contextOpened = true },
            )
            assertEquals(listOf("Usage & Models", "Context & Prompt"), both.map { it.first })
            both[0].second()
            both[1].second()
            assertTrue(usageOpened)
            assertTrue(contextOpened)

            val usageOnly = threadInspectActions(
                onUsage = {},
                hasThreadContext = false,
            )
            assertEquals(listOf("Usage & Models"), usageOnly.map { it.first })

            val contextOnly = threadInspectActions(
                onUsage = null,
                hasThreadContext = true,
            )
            assertEquals(listOf("Context & Prompt"), contextOnly.map { it.first })
        } finally {
            Tr.fixed = null
        }
    }
}
