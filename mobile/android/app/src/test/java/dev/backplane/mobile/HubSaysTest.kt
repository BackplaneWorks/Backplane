package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Locale
import java.util.TimeZone

/** What the hub hands a client to say (docs/PHONE-DATA.md): the second-machine prompt and the Cloud VM's price, said from the catalog with
 *  money and dates written the phone's way; a key with no words here, or a line with a value that did not come, draws nothing. */
class HubSaysTest {
    @After fun reset() { Tr.fixed = null }
    private val utc = TimeZone.getTimeZone("UTC")

    // what the hub sends (its hello and its Machines page), as it sends it: the hourly rate as a number in a string
    private val prompt = """{"label_key":"prompt.second.machine","settings_hint_key":"prompt.second.machine.settings.hint","args":[{"k":"bot","v":"Bub"},{"k":"home","v":"hub-a"},{"k":"machine","v":"hub-b"}],
        "target_mid":"p6f37d9d9b9d635e7","allowed_actions":[{"id":"allow_tools","label_key":"prompt.second.machine.allow"},{"id":"not_now","label_key":"prompt.second.machine.skip"}],"revision":"0b25a5c63f20472c"}"""
    private val cost = """{"plan_id":"small","plan_name":"Small","label_key":"onboard.cloud.cost.summary","args":[{"k":"plan","v":"Small"},{"k":"hourly","v":"1.8","as":"money","currency":"USD"},
        {"k":"monthly","v":1314,"as":"money","currency":"USD"},{"k":"cpu","v":"2"},{"k":"memory","v":"4"}],"hourly_cents":"1.8","monthly_estimate_cents":1314,"currency":"USD","requires_confirm":true,
        "allowed_actions":[{"id":"confirm_create","label_key":"onboard.cloud.cost.confirm"},{"id":"cancel","label_key":"onboard.cloud.cost.cancel"}],"revision":"e8bfe709cc416a27"}"""

    @Test fun thePromptIsSaidInTwoSentencesWithItsButtonsAndHint() {
        Tr.fixed = "en"
        val p = parseSecondMachinePrompt(JSONObject(prompt))!!
        assertEquals("Bub already lives on hub-a.\nAllow Bub to run builds and tools on hub-b?", p.text())
        assertEquals(listOf(Triple("allow_tools", "Allow", true), Triple("not_now", "Not now", false)), p.buttons())
        assertEquals("You can change this later in Settings, Machines.", p.hint())
        assertEquals("p6f37d9d9b9d635e7", p.targetMid)
        assertTrue(p.shown)
        Tr.fixed = "ja"
        assertEquals("Bub はすでに hub-a にいます。\nhub-b で Bub がビルドやツールを実行することを許可しますか？", p.text())
        assertEquals(listOf("許可", "今はしない"), p.buttons().map { it.second })
        assertEquals("あとで設定のマシンから変更できます。", p.hint())
        Tr.fixed = "es"
        assertEquals("Bub ya vive en hub-a.\n¿Permitir que Bub ejecute compilaciones y herramientas en hub-b?", p.text())
        assertEquals(listOf("Permitir", "Ahora no"), p.buttons().map { it.second })
    }

    @Test fun nothingOfThePromptIsEverAnIdAKeyOrABrace() {
        for (lang in listOf("en", "ja", "es")) {
            Tr.fixed = lang
            val p = parseSecondMachinePrompt(JSONObject(prompt))!!
            for (t in listOf(p.text()!!, p.hint()!!) + p.buttons().map { it.second }) {
                assertFalse("$lang: $t", t.contains("{") || t.contains("prompt.") || t.contains(p.targetMid) || t.contains(p.revision))
            }
        }
    }

    @Test fun aPromptThatCannotBeSaidWholeIsNotShown() {
        Tr.fixed = "en"
        // a value that did not come
        val hole = JSONObject(prompt).put("args", JSONArray("""[{"k":"bot","v":"Bub"},{"k":"home","v":"hub-a"}]"""))
        assertNull(parseSecondMachinePrompt(hole)!!.text()); assertFalse(parseSecondMachinePrompt(hole)!!.shown)
        // a key this build has no words for
        val later = JSONObject(prompt).put("label_key", "prompt.second.machine.some.later.wording")
        assertNull(parseSecondMachinePrompt(later)!!.text()); assertFalse(parseSecondMachinePrompt(later)!!.shown)
        // a button with no words is left out; with none left there is nothing to press and the prompt is not drawn
        val oneKnown = JSONObject(prompt).put("allowed_actions", JSONArray("""[{"id":"allow_tools","label_key":"prompt.second.machine.allow"},{"id":"later","label_key":"prompt.second.machine.later"}]"""))
        assertEquals(listOf("Allow"), parseSecondMachinePrompt(oneKnown)!!.buttons().map { it.second })
        assertFalse(parseSecondMachinePrompt(JSONObject(prompt).put("allowed_actions", JSONArray()))!!.shown)
        // a hint with no words is just not drawn
        assertNull(parseSecondMachinePrompt(JSONObject(prompt).put("settings_hint_key", "prompt.hint.unknown"))!!.hint())
        assertNull(parseSecondMachinePrompt(null)); assertNull(parseSecondMachinePrompt(JSONObject()))
    }

    @Test fun moneyKeepsWhatIsUnderACent() {
        assertEquals("$0.018", HubSays.money(1.8, "USD", Locale.US))
        assertEquals("$0.018", HubSays.money("1.8", "USD", Locale.US))      // the hub's hourly rate comes as a string
        assertEquals("$13.14", HubSays.money(1314, "USD", Locale.US))
        assertEquals("$13.00", HubSays.money(1300, "USD", Locale.US))
        assertEquals("$0.02", HubSays.money(2, "USD", Locale.US))
        assertEquals("$0.0185", HubSays.money(1.85, "USD", Locale.US))
        assertEquals("$1,234.56", HubSays.money(123456, "USD", Locale.US))
        assertEquals("$0.00", HubSays.money(0, "USD", Locale.US))
        assertEquals("$13.14", HubSays.money(1314, "", Locale.US))          // no currency named: the hub's prices are in dollars
    }

    @Test fun moneyIsWrittenAsThePhonesLocaleWritesIt() {
        // Japanese: the dollar sign and a point
        assertEquals("$0.018", HubSays.money(1.8, "USD", Locale.JAPAN))
        assertEquals("$13.14", HubSays.money(1314, "USD", Locale.JAPAN))
        assertEquals("$0.018", HubSays.money(1.8, "USD", Locale("ja")))
        // Spanish (Spain): a comma, the sign after the number
        val h = HubSays.money(1.8, "USD", Locale("es", "ES"))!!; val m = HubSays.money(1314, "USD", Locale("es", "ES"))!!
        assertTrue(h, h.startsWith("0,018") && h.contains("$")); assertTrue(m, m.startsWith("13,14") && m.contains("$"))
        // German: the euro after the number; the yen has no minor unit (1314 is 1,314 yen)
        assertEquals("13,14 €", HubSays.money(1314, "EUR", Locale.GERMANY))
        assertTrue(HubSays.money(1314, "JPY", Locale.JAPAN)!!.endsWith("1,314"))
    }

    @Test fun moneyThatIsNoNumberOrNoCurrencyIsNotSaid() {
        assertNull(HubSays.money(null, "USD", Locale.US)); assertNull(HubSays.money("cheap", "USD", Locale.US)); assertNull(HubSays.money(1314, "NOPE", Locale.US))
    }

    @Test fun aMomentDaysAwayIsADayAndATime() {
        val ms = 1798812120000L   // 2027-01-01 14:02 UTC
        val en = HubSays.dateTime(ms, Locale.US, utc); val ja = HubSays.dateTime(ms, Locale.JAPAN, utc); val es = HubSays.dateTime(ms, Locale("es", "ES"), utc)
        assertTrue(en, en.contains("Jan 1, 2027") && en.contains("2:02") && en.contains("PM"))
        assertTrue(ja, ja.contains("2027/01/01") && ja.contains("14:02"))
        assertTrue(es, es.contains("1 ene 2027") && es.contains("14:02"))
        assertEquals("14:02", HubSays.time(ms, Locale.US, utc))
        assertEquals(en, HubSays.arg(JSONObject().put("k", "until").put("v", ms).put("as", "datetime"), Locale.US, utc))
        assertEquals("14:02", HubSays.arg(JSONObject().put("k", "until").put("v", ms).put("as", "time"), Locale.US, utc))
        assertNull(HubSays.arg(JSONObject().put("k", "until").put("v", "soon").put("as", "datetime"), Locale.US, utc))
    }

    @Test fun theCostCardIsTwoLinesPriceThenWhoBills() {
        Tr.fixed = "en"
        val en = DCostCard("onboard.cloud.cost.summary", HubSays.args(JSONObject(cost).getJSONArray("args"), Locale.US)).lines()!!
        assertEquals("Small · 2 CPU · 4 GB · $0.018 an hour, about $13.14 a month", en.first)
        assertEquals("Billed by your hosting provider, not Backplane", en.second)
        Tr.fixed = "ja"
        val ja = DCostCard("onboard.cloud.cost.summary", HubSays.args(JSONObject(cost).getJSONArray("args"), Locale.JAPAN)).lines()!!
        assertEquals("Small · 2 CPU · 4 GB · 1 時間 $0.018、月額約 $13.14", ja.first)
        assertEquals("請求は Backplane ではなくホスティング事業者から届きます", ja.second)
        Tr.fixed = "es"
        val es = DCostCard("onboard.cloud.cost.summary", HubSays.args(JSONObject(cost).getJSONArray("args"), Locale("es", "ES"))).lines()!!
        assertTrue(es.first, es.first.startsWith("Small · 2 CPU · 4 GB · 0,018") && es.first.contains("por hora, unos 13,14") && es.first.endsWith("al mes"))
        assertEquals("Lo factura tu proveedor de alojamiento, no Backplane", es.second)
        for (l in listOf(en, ja, es)) assertFalse(l.toString(), l.toString().contains("{") || l.toString().contains("onboard.") || l.first.contains("\n"))
        // the app's own locale (what the screen uses): parsed whole
        Tr.fixed = "en"
        assertNotNull(parseCostCard(JSONObject(cost))!!.lines())
    }

    @Test fun aCardLineWithAMissingValueDrawsNothing() {
        Tr.fixed = "en"
        fun without(k: String) = JSONObject(cost).also { o -> val a = o.getJSONArray("args"); o.put("args", JSONArray((0 until a.length()).map { a.getJSONObject(it) }.filter { it.getString("k") != k })) }
        for (k in listOf("plan", "hourly", "monthly", "cpu", "memory")) assertNull(k, parseCostCard(without(k))!!.lines())
        // a price that is no number is a missing value, never a zero
        val words = JSONObject(cost).also { o -> o.getJSONArray("args").getJSONObject(1).put("v", "a little") }
        assertNull(parseCostCard(words)!!.lines())
        val nothing = JSONObject(cost).also { o -> o.getJSONArray("args").getJSONObject(2).put("v", JSONObject.NULL) }
        assertNull(parseCostCard(nothing)!!.lines())
        // a key this build does not know, and no card at all
        assertNull(parseCostCard(JSONObject(cost).put("label_key", "onboard.cloud.cost.some.later.line"))!!.lines())
        assertNull(parseCostCard(null)); assertNull(parseCostCard(JSONObject()))
    }

    @Test fun needsYouCountsThePromptAndIsNeverAllClearWithIt() {
        val none = partitionSections(emptyList())
        assertTrue(none.inboxEmpty); assertEquals(0, none.focusBadge(null)); assertEquals(0, none.focusBadge(0))
        val asked = partitionSections(emptyList(), asked = 1)
        assertFalse(asked.inboxEmpty); assertEquals(1, asked.needsCount)
        assertEquals(1, asked.focusBadge(null)); assertEquals(1, asked.focusBadge(0)); assertEquals(3, asked.focusBadge(2))
    }

    @Test fun theMoveIsOfferedOnceWhenTheMachinesRowsOfferIt() {
        val rows = listOf(JSONObject("""{"label":"Uberbot","buttons":[{"label":"Move Uberbot back to this computer","action":"machine-home","value":"back","on":false}]}"""), JSONObject("""{"label":"hub-b","buttons":[]}"""))
        assertTrue(PageRow.offers(rows, "machine-home"))
        assertFalse(PageRow.offers(rows.drop(1), "machine-home")); assertFalse(PageRow.offers(emptyList(), "machine-home"))
        assertFalse(PageRow.offers(listOf(JSONObject("""{"label":"x","buttons":[{"action":"machine-pair"}]}""")), "machine-home"))
    }

    // Settings > Machines, under a paired machine on the hub the bot lives on (`machines.page`'s `sub` row): the hub's English sentences with
    // the bot's and the machine's names in them, read back through the catalog (android.hub.tools.*; "Allow" is approval.allow)
    @Test fun theToolsRowUnderAMachineIsSaidInThePersonsLanguageWithTheNamesFilledIn() {
        val allowed = JSONObject("""{"label":"Bub can run builds and tools on hub-b","note":"Allowed. You can stop this at any time.","sub":true,"buttons":[{"label":"Stop allowing","action":"machine-tools-stop","value":"p6f37d9d9b9d635e7","on":false}]}""")
        val refused = JSONObject("""{"label":"Bub cannot run builds and tools on hub-b","note":"Not allowed: what Bub tries to run on hub-b is refused.","sub":true,"buttons":[{"label":"Allow","action":"machine-tools-allow","value":"p6f37d9d9b9d635e7","on":false}]}""")
        // what PlainRow draws of a row: its label, its note (line by line), its buttons' words
        fun said(r: JSONObject) = listOf(Tr.t(r.getString("label")), Tr.lines(r.getString("note"))) + (0 until r.getJSONArray("buttons").length()).map { Tr.t(r.getJSONArray("buttons").getJSONObject(it).getString("label")) }
        Tr.fixed = "en"
        assertEquals(listOf("Bub can run builds and tools on hub-b", "Allowed. You can stop this at any time.", "Stop allowing"), said(allowed))
        assertEquals(listOf("Bub cannot run builds and tools on hub-b", "Not allowed: what Bub tries to run on hub-b is refused.", "Allow"), said(refused))
        Tr.fixed = "ja"
        assertEquals(listOf("Bub は hub-b でビルドやツールを実行できます", "許可されています。いつでもやめられます。", "許可をやめる"), said(allowed))
        assertEquals(listOf("Bub は hub-b でビルドやツールを実行できません", "許可されていません：Bub が hub-b で実行しようとするものは拒否されます。", "許可"), said(refused))
        Tr.fixed = "es"
        assertEquals(listOf("Bub puede ejecutar compilaciones y herramientas en hub-b", "Permitido. Puedes dejar de permitirlo cuando quieras.", "Dejar de permitir"), said(allowed))
        assertEquals(listOf("Bub no puede ejecutar compilaciones y herramientas en hub-b", "No permitido: lo que Bub intente ejecutar en hub-b se rechaza.", "Permitir"), said(refused))
        // other names go through whole, also ones with spaces and ones that are not Latin; nothing said is a key, a brace or the link's id
        for (lang in listOf("ja", "es")) {
            Tr.fixed = lang
            for ((bot, name) in listOf("Bub" to "hub-b", "Ada" to "Helmut's MacBook Pro", "ボブ" to "cloud-vm 2")) {
                val rows = listOf(JSONObject(allowed.toString().replace("Bub", bot).replace("hub-b", name)), JSONObject(refused.toString().replace("Bub", bot).replace("hub-b", name)))
                for (r in rows) for ((i, t) in said(r).withIndex()) {
                    assertFalse("$lang: $t", t.contains("{") || t.contains("android.hub") || t.contains("p6f37d9d9b9d635e7"))
                    assertFalse("$lang: left in English: $t", t.contains("builds and tools") || t.contains("Allowed") || t.contains("Not allowed") || t == "Allow" || t == "Stop allowing")
                    if (i == 0 || (i == 1 && r === rows[1])) assertTrue("$lang: the names in: $t", t.contains(bot) && t.contains(name))
                }
            }
        }
        // the row is a sub row with one press, which sends the link's id (never drawn)
        assertTrue(allowed.optBoolean("sub") && refused.optBoolean("sub"))
        assertTrue(PageRow.offers(listOf(allowed), "machine-tools-stop") && PageRow.offers(listOf(refused), "machine-tools-allow"))
        assertFalse(PageRow.offers(listOf(allowed), "machine-tools-allow"))
    }
}
