package dev.backplane.mobile

import org.json.JSONObject

internal data class EnterpriseOrder(
    val title: String,
    val detail: String,
    val labelKey: String,
    val fallback: String,
    val waiting: Boolean,
) {
    companion object {
        fun list(reply: JSONObject): List<EnterpriseOrder> {
            if (reply.optString("state") !in setOf("ok", "offline", "error")) return emptyList()
            val orders = reply.optJSONObject("data")?.optJSONArray("orders") ?: return emptyList()
            return (0 until orders.length()).mapNotNull { i ->
                val order = orders.optJSONObject(i) ?: return@mapNotNull null
                fun field(key: String) = (order.opt(key) as? String).orEmpty().trim()
                val state = field("state")
                val waiting = when (field("waitingOn")) {
                    "approver" -> "team.orders.approval"
                    "requester" -> "team.order.confirm"
                    "payment" -> "team.order.unpaid"
                    else -> null
                }
                val key = waiting ?: when {
                    state == "cancelled" && field("buyItStatus") == "refunded" -> "team.order.refunded"
                    else -> "team.order." + state.replace('_', '.')
                }
                val title = field("title").ifEmpty { field("orderNumber") }.ifEmpty { field("id") }
                if (title.isEmpty()) return@mapNotNull null
                EnterpriseOrder(
                    title,
                    listOf(field("orderNumber"), field("boardName"), field("vendorName"))
                        .filter { it.isNotEmpty() && it != title }.joinToString(" · "),
                    key,
                    field("waitingLabel").ifEmpty { field("stateLabel") }.ifEmpty { state },
                    waiting != null,
                )
            }
        }
    }
}
