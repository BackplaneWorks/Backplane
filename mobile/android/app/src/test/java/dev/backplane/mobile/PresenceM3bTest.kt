package dev.backplane.mobile

import java.util.Locale
import java.util.TimeZone
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.*
import org.junit.Test

class PresenceM3bTest {
    @After fun resetLanguage() { Tr.fixed = null }

    @Test fun helloNamesAreKeptByAddress() {
        val address = "10.0.2.2:3991"
        assertEquals(address, HubNames.title(address, null, emptyMap()))
        val names = HubNames.heard(emptyMap(), address, " hub-a\n")
        assertEquals("hub-a", HubNames.title(address, null, HubNames.decode(HubNames.encode(names))))
        assertEquals("Organization Hub", HubNames.title(address, "Organization Hub", names))
        assertEquals(names, HubNames.heard(names, address, " "))
        assertTrue(HubNames.kept(names, listOf("other:3991")).isEmpty())
    }

    @Test fun deliveryUsesOneSetOfButtonsAndLocalizesTheStatus() {
        val row = QRow.parse(JSONObject("""{
            "msg":"opaque","tag":"Refused","text":"Review the board (opaque reason)",
            "buttons":[{"label":"Edit","action":"o-edit","value":"opaque\u001fReview the board"},{"label":"Remove","action":"o-remove","value":"opaque"}],
            "delivery":{"state":"failed_to_send","tone":"attention","label_key":"delivery.failed.too.large",
            "args":[{"k":"bot","v":"Bub"}],"allowed_actions":[{"id":"edit","label_key":"delivery.action.edit"},
            {"id":"remove","label_key":"delivery.action.remove"},{"id":"cancel","label_key":"delivery.action.cancel"},
            {"id":"wait","label_key":"delivery.action.wait"},{"id":"choose_machine","label_key":"delivery.action.choose.machine"}]}
        }"""))
        val status = requireNotNull(row.delivery)
        assertTrue(status.failed)
        assertEquals("Review the board", row.shownText())
        val translations = listOf("en", "ja", "es").map { lang ->
            Tr.fixed = lang
            assertEquals(listOf("o-edit", "o-remove"), row.buttons.map { it.action })
            assertEquals("choose_machine", status.extra().single().first)
            assertNull(status.copy(args = emptyMap()).line())
            assertNull(status.copy(labelKey = "delivery.future").line())
            requireNotNull(status.line()).also {
                assertTrue(it.contains("Bub"))
                assertFalse(it.contains('{'))
            }
        }
        assertEquals("Not sent to Bub: it is over the 256 KB limit. Shorten it or remove an attachment.", translations.first())
        assertEquals(3, translations.distinct().size)
        Tr.fixed = "en"
        assertEquals(translations.first(), status.copy(args = mapOf("bot" to "hub-b")).line("Bub"))
        assertNull(status.copy(args = emptyMap()).line("Bub"))
    }

    @Test fun deliveryFormatsClockValues() {
        Tr.fixed = "en"
        val at = 1700000000000L
        val time = HubSays.time(at, Locale.US, TimeZone.getTimeZone("UTC"))
        assertEquals("Received by Bub at $time",
            HubSays.line("delivery.received", mapOf("bot" to "Bub", "at" to time)))
        assertNull(HubSays.line("delivery.received", mapOf("bot" to "Bub")))
    }

    @Test fun onlyCompleteConflictCardsCountInFocusAndNeedsYou() {
        val card = DMemConflict("PCB", "memory.conflict.prompt",
            mapOf("key" to "PCB", "first" to "hub-a", "second" to "hub-b"),
            listOf("hub-a", "hub-b").map {
                DMemConflict.Choice(it, it, 0, "0.12 mm", "memory.conflict.keep", mapOf("machine" to it))
            })
        val translations = listOf("en", "ja", "es").map { lang ->
            Tr.fixed = lang
            val asks = FocusAsks(null, listOf(card, card.copy(args = emptyMap()), card.copy(choices = card.choices.take(1))))
            assertEquals(listOf(card), asks.conflicts)
            val focus = partitionSections(emptyList(), asks.count)
            assertFalse(focus.inboxEmpty)
            assertEquals(1, focus.needsCount)
            assertEquals(1, focus.focusBadge(null))
            assertEquals(4, focus.focusBadge(3))
            assertTrue(partitionSections(emptyList(), FocusAsks(null, emptyList()).count).inboxEmpty)
            assertEquals(2, card.shownChoices().mapNotNull { it.keep() }.distinct().size)
            requireNotNull(card.text())
        }
        assertEquals(3, translations.distinct().size)
    }
}
