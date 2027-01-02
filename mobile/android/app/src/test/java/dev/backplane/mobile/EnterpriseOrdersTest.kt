package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class EnterpriseOrdersTest {
    @Test fun waitingOnTakesPriorityAndRefusalsHideCachedOrders() {
        val reply = JSONObject("""{"state":"ok","data":{"orders":[
            {"id":"1","state":"ordered","waitingOn":"payment"},
            {"id":"2","state":"pending_approval","waitingOn":"requester"},
            {"id":"3","state":"pending_approval","waitingOn":"approver"},
            {"id":"4","state":"cancelled","buyItStatus":"refunded"},
            {"id":"5","state":"in_fabrication"},
            {"id":"6","state":"pending_approval","waitingOn":"request","waitingLabel":"Not sent for approval yet"},null,{}
        ]}}""")
        val rows = EnterpriseOrder.list(reply)
        assertEquals(listOf("team.order.unpaid", "team.order.confirm", "team.orders.approval",
            "team.order.refunded", "team.order.in.fabrication", "team.order.ask"), rows.map { it.labelKey })
        assertEquals(listOf(true, true, true, false, false, true), rows.map { it.waiting })
        assertEquals("Not sent for approval yet", rows.last().fallback)
        assertEquals(rows, EnterpriseOrder.list(reply.put("state", "offline")))
        for (state in listOf("not_allowed", "not_offered", "signed_out")) {
            assertTrue(EnterpriseOrder.list(reply.put("state", state)).isEmpty())
        }
    }
}
