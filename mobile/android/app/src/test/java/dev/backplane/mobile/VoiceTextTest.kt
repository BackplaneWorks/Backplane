package dev.backplane.mobile

import kotlinx.coroutines.launch
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test
import java.io.File

// the same cases as the desktop's screens/voice.rs and the hub's place::apply: positions are characters, not UTF-16 units
class VoiceTextTest {
    @Test fun charactersAreCodePoints() {
        val t = "a😀b"
        assertEquals(3, VoiceText.length(t))
        assertEquals(VoiceText.Applied("a😀Xb", 3, 3), VoiceText.edit(t, 2, 0, "X", 1, 1))
        assertEquals(3, VoiceText.index(t, 2))
    }

    @Test fun aSaveSendsItsOwnBoxAndNeverOneNobodyTouched() {
        for ((action, box) in listOf("voice-jev-model" to "vjevmodel", "voice-always-ignore" to "valwign", "voice-phrases" to "vphrase", "voice-term" to "vterm")) {
            assertEquals("typed", VoiceText.sends(action, "", mapOf(box to "typed", "tskey" to "other")))
            assertEquals(null, VoiceText.sends(action, "", mapOf("tskey" to "other")))
        }
        // emptied by hand
        assertEquals("", VoiceText.sends("voice-jev-model", "", mapOf("vjevmodel" to "")))
        assertEquals("", VoiceText.sends("voice-always-ignore", "", mapOf("valwign" to "")))
        assertEquals(null, VoiceText.sends("voice-phrases", "", mapOf("vphrase" to " ")))
        // the two keys: each Save its own box, an empty one nothing
        val open = "@apikey\u001f@voice"; val jev = "typesafe-api-key\u001fTypeSafe Jev API key"; val both = mapOf("kval" to "one", "tskey" to "two")
        assertEquals("one" to "two", VoiceText.sends("secret-save", open, both) to VoiceText.sends("secret-save", jev, both))
        assertEquals(null, VoiceText.sends("secret-save", jev, mapOf("kval" to "one", "tskey" to " ")))
        assertEquals(null, VoiceText.sends("secret-save", open, mapOf("tskey" to "two")))
        // a button with a value of its own
        assertEquals("voice.x=on", VoiceText.sends("setting", "voice.x=on", emptyMap()))
    }

    // test/fixtures/voice-edits.json: the hub's own edits, applied the way the phone does, must reach its `want` (GPUI and iOS check the same file)
    private fun fixture(): JSONObject {
        var f = File("").absoluteFile
        while (!File(f, "test/fixtures/voice-edits.json").exists()) f = f.parentFile
        return JSONObject(File(f, "test/fixtures/voice-edits.json").readText())
    }
    @Test fun theSharedEdits() {
        val cases = fixture().getJSONArray("edits")
        for (i in 0 until cases.length()) {
            val c = cases.getJSONObject(i); val want = c.getJSONObject("want"); val edits = want.getJSONArray("edits")
            var text = c.getString("draft"); var mark = c.getInt("caret"); var caret = mark
            for (k in 0 until edits.length()) {
                val e = edits.getJSONObject(k)
                val r = VoiceText.edit(text, mark, e.getInt("del"), e.getString("ins"), e.getInt("adv"), e.getInt("to"))
                text = r.text; mark = r.mark; caret = r.caret
            }
            val name = c.getString("name")
            assertEquals(name, want.getString("text"), text); assertEquals(name, want.getInt("mark"), mark); assertEquals(name, want.getInt("caret"), caret)
        }
    }
    @Test fun theSharedApplyAndShift() {
        val f = fixture()
        val apply = f.getJSONArray("apply")
        for (i in 0 until apply.length()) {
            val c = apply.getJSONObject(i); val e = c.getJSONObject("edit"); val want = c.getJSONObject("want")
            val r = VoiceText.edit(c.getString("text"), c.getInt("mark"), e.getInt("del"), e.getString("ins"), e.getInt("adv"), e.getInt("to"), e.optInt("back"))
            val name = c.getString("name")
            assertEquals(name, want.getString("text"), r.text); assertEquals(name, want.getInt("mark"), r.mark); assertEquals(name, want.getInt("caret"), r.caret)
        }
        val shift = f.getJSONArray("shift")
        for (i in 0 until shift.length()) {
            val c = shift.getJSONObject(i)
            assertEquals(c.getString("name"), c.getInt("want"), VoiceText.shift(c.getString("old"), c.getString("new"), c.getInt("mark")))
        }
    }
    @Test fun voiceMarkWithAttachmentsRequiresHubSupport() {
        assertEquals(true, VoiceText.shouldMarkVoice("look at this", hasAttachments = false, hubSupportsVoiceAttachments = false))
        assertEquals(false, VoiceText.shouldMarkVoice("look at this", hasAttachments = true, hubSupportsVoiceAttachments = false))
        assertEquals(true, VoiceText.shouldMarkVoice("look at this", hasAttachments = true, hubSupportsVoiceAttachments = true))
        assertEquals(false, VoiceText.shouldMarkVoice("   ", hasAttachments = true, hubSupportsVoiceAttachments = true))
    }
    @Test fun holdToTalkRespectsAutoSendViewFlag() {
        assertEquals(true, VoiceText.shouldSendHeld(null))
        assertEquals(true, VoiceText.shouldSendHeld(JSONObject()))
        assertEquals(true, VoiceText.shouldSendHeld(JSONObject().put("auto_send", true)))
        assertEquals(false, VoiceText.shouldSendHeld(JSONObject().put("auto_send", false)))
    }
    @Test fun aHoldIsLetGoOnceWhenReleasedAndWhenItsGestureIsCancelled() = kotlinx.coroutines.runBlocking {
        val said = mutableListOf<Boolean>()
        letGo({ said.add(it) }) {}
        assertEquals(listOf(false), said)
        said.clear()
        val gesture = launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { letGo({ said.add(it) }) { kotlinx.coroutines.awaitCancellation() } }
        assertEquals(emptyList<Boolean>(), said)
        gesture.cancel(); gesture.join()
        assertEquals(listOf(false), said)
    }
    @Test fun pendingAttachmentsTakeRestoreAndAwaitUploadsPerThread() {
        val store = PendingAttachmentStore()
        val tid = "voice-att-test"
        assertEquals(false, store.hasPendingAttachments(tid))
        val img = byteArrayOf(1, 2, 3)
        val file = DAttachedFile("spec.pdf", "/tmp/spec.pdf")
        store.pendingImages(tid).add(img)
        store.pendingFiles(tid).add(file)
        assertEquals(true, store.hasPendingAttachments(tid))
        assertEquals(false, store.hasPendingAttachments("other-thread"))
        val (imgs, files) = store.takePendingAttachments(tid)
        assertEquals(1, imgs.size)
        assertEquals(listOf(file), files)
        assertEquals(false, store.hasPendingAttachments(tid))
        store.restorePendingAttachments(tid, imgs, files)
        assertEquals(true, store.hasPendingAttachments(tid))
        assertEquals(1, store.pendingImages(tid).size)
        assertEquals(listOf(file), store.pendingFiles(tid).toList())
        store.takePendingAttachments(tid)
        kotlinx.coroutines.runBlocking {
            val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
            val job = kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.Default).launch {
                gate.await()
                store.pendingFiles(tid).add(file)
            }
            store.trackUpload(tid, job)
            assertEquals(true, store.hasActiveUploads(tid))
            assertEquals(true, store.hasPendingAttachments(tid))
            gate.complete(Unit)
            store.awaitUploads(tid)
            assertEquals(false, store.hasActiveUploads(tid))
            assertEquals(listOf(file), store.takePendingAttachments(tid).second)
        }
    }
}
