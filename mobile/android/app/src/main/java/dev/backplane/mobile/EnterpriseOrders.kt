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
        // The standalone Android build can precede the Enterprise catalog on the integration branch.
        const val TAB = "team.tab.orders"
        const val EMPTY = "team.orders.none"
        private const val APPROVER = "team.orders.approval"
        private const val REQUESTER = "team.order.confirm"
        private const val PAYMENT = "team.order.unpaid"
        private const val REFUND = "team.order.refunded"
        val requiredKeys = listOf(TAB, EMPTY, APPROVER, REQUESTER, PAYMENT, REFUND)

        fun list(reply: JSONObject): List<EnterpriseOrder> {
            if (reply.optString("state") !in setOf("ok", "offline", "error")) return emptyList()
            val orders = reply.optJSONObject("data")?.optJSONArray("orders") ?: return emptyList()
            return (0 until orders.length()).mapNotNull { i ->
                val order = orders.optJSONObject(i) ?: return@mapNotNull null
                fun field(key: String) = (order.opt(key) as? String).orEmpty().trim()
                val state = field("state")
                val waiting = when (field("waitingOn")) {
                    "request" -> "team.order.ask"
                    "approver" -> APPROVER
                    "requester" -> REQUESTER
                    "payment" -> PAYMENT
                    else -> null
                }
                val key = waiting ?: when {
                    state == "cancelled" && field("buyItStatus") == "refunded" -> REFUND
                    else -> "team.order." + state.replace('_', '.')
                }
                val number = field("orderNumber")
                val title = field("title").ifEmpty { number }.ifEmpty { field("id") }
                if (title.isEmpty()) return@mapNotNull null
                EnterpriseOrder(
                    title,
                    listOf(number, field("boardName"), field("vendorName"))
                        .filter { it.isNotEmpty() && it != title }.joinToString(" · "),
                    key,
                    field("waitingLabel").ifEmpty { field("stateLabel") }.ifEmpty { state },
                    waiting != null,
                )
            }
        }
    }
}
