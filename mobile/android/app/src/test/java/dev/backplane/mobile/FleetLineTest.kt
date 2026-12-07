package dev.backplane.mobile

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The fleet bar's lines (docs/PHONE-DATA.md, Fleet): every key the hub can send has words here in each language, with every value in
 *  place; a line whose value did not come, or a key this build does not know, draws nothing. */
class FleetLineTest {
    @After fun reset() { Tr.fixed = null }
    private val args: Map<String, Any> = mapOf("current" to "2", "total" to "3", "version" to "0.18.2", "next" to "Laptop", "machine" to "Laptop", "until" to "14:02", "this" to "0.18.1", "min" to "0.18.3")
    private val keys = listOf("fleet.current", "fleet.rolling", "fleet.draining", "fleet.away.behind", "fleet.probation", "fleet.soak", "fleet.standby.lagging", "fleet.refused.log.too.new", "fleet.refused.log.too.new.generic", "fleet.machine.current", "fleet.machine.older", "fleet.machine.draining", "fleet.machine.away", "fleet.local.behind", "fleet.machine.unknown")

    @Test fun everyFleetKeyIsSaidWholeInEachLanguage() {
        for (lang in listOf("en", "es", "ja")) {
            Tr.fixed = lang
            for (k in keys) {
                val line = DFleet(k, args, "neutral").line()
                assertNotNull("$lang $k", line)
                assertTrue("$lang $k: ${line!!.first}", !line.first.contains("{") && !line.first.contains("fleet."))
            }
        }
    }

    @Test fun aLineWithAMissingValueOrAnUnknownKeyDrawsNothing() {
        Tr.fixed = "en"
        assertEquals("2 of 3 machines on 0.18.2 \u00b7 Laptop is on an older version", DFleet("fleet.rolling", args, "neutral").line()!!.first)
        assertNull(DFleet("fleet.away.behind", mapOf("machine" to "Laptop"), "neutral").line())
        assertNull(DFleet("fleet.some.later.state", args, "neutral").line())
        assertTrue(DFleet("fleet.refused.log.too.new.generic", args, "attention").line()!!.second)
    }

    @Test fun theCalmCountIsMarkedByTheHub() {
        val o = org.json.JSONObject("""{"label_key":"fleet.current","tone":"neutral","calm":true,"args":[{"k":"current","v":2},{"k":"total","v":2},{"k":"version","v":"0.18.2"}]}""")
        val f = parseFleet(o)!!
        Tr.fixed = "en"
        assertTrue(f.calm); assertEquals("2 of 2 machines on 0.18.2", f.line()!!.first)
        assertNull(f.bannerLine())

        val legacy = parseFleet(org.json.JSONObject("""{"label_key":"fleet.current","tone":"neutral","args":[{"k":"current","v":2},{"k":"total","v":2},{"k":"version","v":"0.18.2"}]}"""))!!
        assertTrue(legacy.calm)
        assertNull(legacy.bannerLine())

        val rolling = parseFleet(org.json.JSONObject("""{"label_key":"fleet.rolling","tone":"neutral","calm":false,"args":[{"k":"current","v":1},{"k":"total","v":2},{"k":"version","v":"0.18.2"},{"k":"next","v":"Laptop"}]}"""))!!
        assertEquals("1 of 2 machines on 0.18.2 \u00b7 Laptop is on an older version", rolling.bannerLine()!!.first)
    }
}
