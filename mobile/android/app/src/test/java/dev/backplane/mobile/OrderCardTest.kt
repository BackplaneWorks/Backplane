package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class OrderCardTest {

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
