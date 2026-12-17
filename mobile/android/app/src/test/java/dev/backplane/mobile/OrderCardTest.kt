package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class OrderCardTest {
    @Test
    fun orderCardParsesLeadDaysAndEstimateWarnings() {
        val o = DataClient.Order.of(
            JSONObject()
                .put("name", "Main board")
                .put("line", "Quoted. Buy now to place the order.")
                .put("total", "$27.20")
                .put("lead_days", 9)
                .put("estimate_warnings", "thin board; fragile")
        )
        assertEquals(9, o.leadDays)
        assertEquals("thin board; fragile", o.estimateWarnings)
    }

    @Test
    fun orderCardFallsBackCleanlyWhenAbsentOrNegative() {
        val plain = DataClient.Order.of(JSONObject().put("name", "b").put("lead_days", -3))
        assertEquals(0, plain.leadDays)
        assertEquals("", plain.estimateWarnings)

        val fallback = DataClient.Order.of(
            JSONObject()
                .put("name", "b")
                .put("warnings", JSONArray(listOf(" w1 ", "w1", "w2")))
        )
        assertEquals("w1; w2", fallback.estimateWarnings)
    }

    @Test
    fun orderCardParsesTheBoardsSpecs() {
        val o = DataClient.Order.of(JSONObject().put("name", "b").put("specs", JSONArray().put(JSONObject().put("name", "Main board")
            .put("rows", JSONArray().put(JSONObject().put("label", "Surface finish").put("value", "Lead-free HASL"))))))
        assertEquals(listOf(DataClient.OrderSpec("Main board", listOf("Surface finish" to "Lead-free HASL"))), o.specs)
        assertEquals(emptyList<DataClient.OrderSpec>(), DataClient.Order.of(JSONObject().put("name", "b")).specs)
    }

    @Test
    fun orderCardPlacesRequoteAheadOfBuyWhenStaleAndTracksCancelFlags() {
        val stale = DataClient.Order.of(
            JSONObject()
                .put("name", "Main")
                .put("line", "This quote is for files before the latest changes.")
                .put("pay", "https://example.com/q/q_1?t=x")
                .put("label", "Buy now · $27.20")
                .put("stale", true)
                .put("requote", true)
                .put("cancellable", true)
        )
        assertEquals(true, stale.stale)
        assertEquals(true, stale.requote)
        assertEquals(true, stale.cancellable)
        assertEquals(false, stale.dismissable)
        assertEquals(true, stale.cancelNeedsConfirm)
        assertEquals(listOf("requote" to true, "pay" to false), stale.actions())
        assertEquals(DataClient.Order.REQUOTE_STALE_TEXT, stale.requotePrompt())

        val withHubText = DataClient.Order.of(
            JSONObject().put("name", "Main").put("requote", true).put("requote_text", "Hub custom")
        )
        assertEquals("Hub custom", withHubText.requotePrompt())

        val fresh = DataClient.Order.of(
            JSONObject().put("name", "Main").put("pay", "https://example.com/q/q_1?t=x").put("dismissable", true)
        )
        assertEquals(listOf("pay" to true), fresh.actions())
        assertEquals(false, fresh.cancelNeedsConfirm)
        assertEquals(true, fresh.canCancelOrDismiss)
    }
}
