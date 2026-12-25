package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The usage charts' answer (native/host/src/settings/usage_history.rs `view`) as the phone reads it; the browser's tests read the same one (web/test/usage-chart.test.ts). */
class UsageChartTest {
    private val wire = JSONObject("""{"now":18000,"frame":"5h","frames":["5h","24h","7d"],"tz":[[0,-18000]],"hint":"","groups":[
        {"id":"300","label":"5-hour","unit":"%","max":100,"yticks":[[0,"0%"],[100,"100%"]],"from":0,"to":20000,"xticks":[[3600,"20:00"]],"series":[
          {"id":"a/300","ids":["a/300","b/300"],"provider":"claude","name":"Claude","who":"a@example.com","slot":1,"main":true,"text":"40%","tone":"ok","reset":19000,"resets":"resets in 17m","pace":"","note":"","out_at":0,
           "segs":[{"reset":7200,"pts":[[0,10,0,0],[3600,30,20,20],[7200,50,20,40]]},{"reset":19000,"pts":[[9000,40,0,40]]}],"resets_at":[7200],"proj":[[9000,40],[19000,60]]}]},
        {"id":"tokens","label":"Tokens","unit":"tokens","step":900,"max":4000,"from":0,"to":18500,"series":[
          {"id":"claude:/tokens","ids":["claude:/tokens"],"provider":"claude","name":"Claude","slot":1,"main":true,"segs":[{"reset":0,"pts":[[15750,1000,0,2],[16650,3000,0,4]]}],"proj":[[16650,3000],[18000,500]]}]}]}""")
    private val c = Usage.parse(wire)!!
    private val five = c.groups[0]
    private val a = five.series[0]

    @Test fun aHubFromBeforeTheChartsHasNone() { assertNull(Usage.parse(JSONObject("""{"people":[]}"""))); assertTrue(Usage.parse(JSONObject("""{"now":1,"groups":[]}"""))!!.groups.isEmpty()) }

    @Test fun aLineIsReadBetweenItsReadingsAtALoneOneAndAheadButNotInAGap() {
        assertEquals(USaid(30.0, 20.0, 7200, false), Usage.at(a, 3600.0, 1.0))
        assertEquals(40.0, Usage.at(a, 5400.0, 1.0)!!.y, 1e-6)
        assertTrue(Usage.at(a, 1800.0, 1.0)!!.y in 10.0..20.0)
        assertNull(Usage.at(a, 8100.0, 60.0))
        assertEquals(40.0, Usage.at(a, 8950.0, 60.0)!!.y, 0.0)
        assertEquals(USaid(50.0, 0.0, 19000, true), Usage.at(a, 14000.0, 60.0))
        assertNull(Usage.at(a, 19500.0, 60.0))
    }

    @Test fun theMiddleOfAGapReadsNothingOnALongChartTooAndTheRangeLitIsTheChartsOwn() {
        val week = Usage.parse(JSONObject("""{"now":604800,"frame":"7d","groups":[{"id":"300","from":0,"to":604800,"series":[{"ids":["a"],"segs":[{"reset":0,"pts":[[0,1,0,0],[7200,2,0,0]]},{"reset":0,"pts":[[14400,3,0,0],[21600,3,0,0]]}]}]}]}"""))!!.groups[0]
        assertEquals(600.0, five.near, 0.0); assertEquals(3024.0, week.near, 0.0)
        assertNull(Usage.at(week.series[0], 10_800.0, week.near)); assertNotNull(Usage.at(week.series[0], 8000.0, week.near))
        val u = UsageState().apply { chart = c; frame = "7d" }; u.stay(); assertEquals("5h", u.frame)
    }
    @Test fun tokensAreReadAWholeStepAtATimeInTheHubsZone() {
        val g = c.groups[1]
        assertEquals(15750.0, Usage.moment(g, 16000.0, c.now), 0.0); assertEquals(18000.0, Usage.moment(g, 17900.0, c.now), 0.0); assertEquals(123.0, Usage.moment(five, 123.0, c.now), 0.0)
        assertEquals("Dec 31 23:15 – 23:30", Usage.head(c, g, 15750.0, "now")); assertEquals("Jan 1 00:00 – now", Usage.head(c, g, 18000.0, "now")); assertEquals("Dec 31 20:30", Usage.head(c, five, 5400.0, "now"))
    }
    @Test fun theStepAClockChangeFallsInIsNamedByItsOwnEnds() {
        // New York, 6 hours by the clock: seven of them from midnight on the first of November
        val six = c.groups[1].copy(step = 21_600.0); val tz = listOf(0.0 to -14_400L, 1_793_512_800.0 to -18_000L)
        assertEquals("Nov 1 00:00 – 06:00", Usage.head(c.copy(now = 1_793_600_000.0, tz = tz), six, 1_793_518_200.0, "now")); assertEquals("Nov 1 00:00 – now", Usage.head(c.copy(now = 1_793_527_200.0, tz = tz), six, 1_793_527_200.0, "now"))
    }

    @Test fun wordsAndNumbersAreTheHubs() {
        assertEquals(listOf("+20% in an hour", "resets in 1h 0m"), Usage.facts(five, Usage.at(a, 3600.0, 1.0)!!, 3600.0))
        assertEquals(listOf("4 turns"), Usage.facts(c.groups[1], USaid(3000.0, 4.0, 0, false), 16650.0))
        assertEquals(listOf("7.3%", "62%", "100%", "1.2M", "940", "2d 7h"), listOf(Usage.percent(7.25), Usage.percent(62.4), Usage.percent(100.0), Usage.human(1_234_567.0), Usage.human(940.0), Usage.span(200_000.0)))
    }

    @Test fun aCardFindsItsLineByEitherLogin() { val u = UsageState().apply { chart = c }; assertEquals("a/300", u.line("b/300")!!.second.ids[0]); assertNull(u.line("c/300")) }
}
