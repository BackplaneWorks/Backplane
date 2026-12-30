package dev.backplane.mobile

import androidx.compose.ui.draw.clip
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

// Settings, Accounts (feature "accounts"; docs/PHONE-DATA.md): the hub's Claude and Codex accounts, and their sign-in from this phone. The hub runs the provider's own sign-in and
// decides every word and button here (native/host/src/settings/accounts_phone.rs); the phone opens the sign-in page in the browser and, for Claude, sends back the code that page
// shows. No password is ever typed here. The same screens as the iOS app's DataAccounts.swift.

private fun JSONArray?.objects(): List<JSONObject> = if (this == null) emptyList() else (0 until length()).map { getJSONObject(it) }

@Composable
private fun tone(t: String): Color = when (t) { "ok" -> dok; "bad" -> dcs.error; "warn" -> dwarn; else -> dfaint }

@Composable
internal fun AccountsScreen(back: () -> Unit, open: (String) -> Unit) {
    var page by remember { mutableStateOf<JSONObject?>(null) }
    var failure by remember { mutableStateOf("") }
    var adding by remember { mutableStateOf<JSONObject?>(null) }
    var name by remember { mutableStateOf("") }
    val scope = rememberCoroutineScope()
    suspend fun load() { try { page = DataClient.call("accounts.page"); failure = "" } catch (e: Exception) { failure = e.message ?: "" } }
    LaunchedEffect(DataClient.conn) { load() }
    val usage = rememberUsage()
    Column(Modifier.fillMaxSize()) {
        DBar(Tr.t(SettingsSectionId.ACCOUNTS.pageHeader), back)
        Column(Modifier.padding(16.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            val p = page
            if (p == null) DMono(if (failure.isEmpty()) Msg.android_rescue_asking else Tr.t(failure), if (failure.isEmpty()) dfaint else dcs.error, 12)
            else if (p.has("people")) {
                UsageChartCard(usage)
                // the accounts by person (host settings/accounts_people.rs): one card per email, each login with a bar a limit window
                p.optJSONArray("people").objects().forEach { e -> PersonCard(e, usage, open) }
                val providers = p.optJSONArray("providers").objects()
                val addable = providers.filter { it.optString("provider") != "google" && it.optString("add").isNotEmpty() }
                if (addable.isNotEmpty()) {
                    SettingsCard {
                        addable.forEachIndexed { idx, pv ->
                            val pid = pv.optString("provider")
                            Row(
                                Modifier
                                    .fillMaxWidth()
                                    .clickable { name = ""; adding = pv }
                                    .padding(horizontal = 14.dp, vertical = 12.dp)
                                    .testTag("accounts.add.$pid"),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                if (ProviderMarks.spec(pid) != null) ProviderMark(pid, 18.dp)
                                Text(streamed(Tr.t(pv.optString("add"))), Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                                Icon(Icons.Default.ChevronRight, null, tint = dfaint, modifier = Modifier.size(18.dp))
                            }
                            if (idx < addable.lastIndex) DLine()
                        }
                    }
                }
                providers.filter { it.optString("provider") == "google" }.forEach { pv ->
                    val gAccounts = pv.optJSONArray("accounts").objects()
                    val gAdd = pv.optString("add")
                    if (gAccounts.isNotEmpty() || gAdd.isNotEmpty()) {
                        SettingsCard(Tr.t(pv.optString("title"))) {
                            gAccounts.forEachIndexed { idx, a ->
                                Box(Modifier.padding(horizontal = 14.dp, vertical = 10.dp)) { AccountRow(a) { open(a.optString("id")) } }
                                if (idx < gAccounts.lastIndex || gAdd.isNotEmpty()) DLine()
                            }
                            if (gAdd.isNotEmpty()) {
                                Row(
                                    Modifier
                                        .fillMaxWidth()
                                        .clickable { scope.launch { addAccount(pv, "", open) { failure = it } } }
                                        .padding(horizontal = 14.dp, vertical = 12.dp)
                                        .testTag("accounts.add.google"),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    Text(streamed(Tr.t(gAdd)), Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                                    Icon(Icons.Default.ChevronRight, null, tint = dfaint, modifier = Modifier.size(18.dp))
                                }
                            }
                        }
                    }
                }
                if (p.optString("error").isNotEmpty()) DMono(Tr.t(p.optString("error")), dcs.error, 11, lines = 4)
                if (failure.isNotEmpty()) DMono(Tr.t(failure), dcs.error, 11, lines = 4)
                val noteStr = p.optString("note")
                if (noteStr.isNotEmpty()) DText(Tr.t(noteStr), dcs.onSurfaceVariant, 13, lines = 3)
            } else {
                p.optJSONArray("providers").objects().forEach { pv ->
                    val pid = pv.optString("provider")
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        if (ProviderMarks.spec(pid) != null) ProviderMark(pid, 13.dp)
                        DMono(Tr.t(pv.optString("title")).uppercase(), dfaint)
                    }
                    val accounts = pv.optJSONArray("accounts").objects()
                    if (accounts.isEmpty()) DText(Msg.android_accounts_none, dfaint, 13)
                    accounts.forEach { a -> AccountRow(a) { open(a.optString("id")) } }
                    DBtn(Tr.t(pv.optString("add")), false, modifier = Modifier.testTag("accounts.add.${pv.optString("provider")}")) {
                        // Google asks no name: the sign-in starts at once, its own listener first (GoogleLoop)
                        if (pv.optString("provider") == "google") scope.launch { addAccount(pv, "", open) { failure = it } } else { name = ""; adding = pv }
                    }
                    DLine()
                }
                if (p.optString("error").isNotEmpty()) DMono(Tr.t(p.optString("error")), dcs.error, 11, lines = 4)
                if (failure.isNotEmpty()) DMono(Tr.t(failure), dcs.error, 11, lines = 4)
                DText(Tr.t(p.optString("note")), dcs.onSurfaceVariant, 13, lines = 3)
            }
        }
    }
    adding?.let { pv ->
        AlertDialog(shape = dShapeDialog, onDismissRequest = { adding = null }, title = { Text(streamed(Tr.t(pv.optString("add"))), fontFamily = BpUi, fontSize = 16.sp, fontWeight = FontWeight.SemiBold) },
            text = { DField(name, { name = it }, Msg.android_account_name_hint, Modifier.testTag("accounts.add.name")) },
            confirmButton = { TextButton(onClick = {
                adding = null
                scope.launch { addAccount(pv, name, open) { failure = it } }
            }) { Text(Msg.android_account_add, fontFamily = BpUi) } },
            dismissButton = { TextButton(onClick = { adding = null }) { Text(Msg.common_cancel, fontFamily = BpUi) } })
    }
}

/** An account added: Google's with its loopback listener up first and its address sent as `redirect` (no listener: none sent, the paste path works as is). */
private suspend fun addAccount(pv: JSONObject, label: String, open: (String) -> Unit, fail: (String) -> Unit) {
    val google = pv.optString("provider") == "google"
    val port = if (google) GoogleLoop.listen() else null
    try {
        val p = JSONObject().put("action", "add").put("provider", pv.optString("provider")).put("label", label)
        if (port != null) p.put("redirect", GoogleLoop.redirect(port))
        val id = DataClient.call("account.act", p).optJSONObject("account")?.optString("id") ?: run { GoogleLoop.stop(); return }
        if (port != null) GoogleLoop.profile = id
        open(id)
    } catch (e: Exception) { GoogleLoop.stop(); fail(e.message ?: "") }
}

/** A limit window as the hub draws it: its name and words over its line in the usage charts, or with none (an older hub) over a bar filled to its share, in its tone (ok, warn from 75%, bad from 90% or held, dim a last reading). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun UsageBar(b: JSONObject, line: Pair<UGroup, USeries>? = null) {
    val c = tone(b.optString("tone"))
    val used = (b.optDouble("used", 0.0) / 100.0).coerceIn(0.0, 1.0).toFloat()
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(3.dp)) {
        // side by side, or the words under the name at a text size where they do not fit
        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            DMono(Tr.t(b.optString("name")), dcs.onSurfaceVariant, 11, modifier = Modifier.padding(end = 8.dp))
            DMono(Tr.t(b.optString("text")), if (b.optString("tone") == "ok") dfaint else c, 11, lines = 2)
        }
        if (line != null && line.second.segs.isNotEmpty()) UsageSpark(line.first, line.second)
        else Box(Modifier.fillMaxWidth().height(6.dp).border(BorderStroke(1.dp, dcs.outlineVariant)).background(dcs.surface)) {
            Box(Modifier.fillMaxHeight().fillMaxWidth(used).background(c))
        }
    }
}

/** One person: their email, then each login (Claude, Codex, a sync token) with what it is, whether new threads use it, its state or hold and its bars; a login with an account page opens it. */
@Composable
private fun PersonCard(e: JSONObject, usage: UsageState, open: (String) -> Unit) {
    Column(Modifier.fillMaxWidth().clip(dShapeCard).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).background(dcs.surfaceVariant).padding(10.dp).testTag("accounts.person.${e.optString("key")}"),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(streamed(e.optString("title")), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
        e.optJSONArray("logins").objects().forEachIndexed { i, l ->
            if (i > 0) DLine()
            val profile = l.optString("profile")
            val what = listOf(Tr.t(l.optString("title")), l.optString("plan"), if (l.optString("kind") == "cli") Tr.t("CLI login") else "",
                l.optString("label").takeUnless { it.equals(e.optString("title"), ignoreCase = true) } ?: "").filter { it.isNotEmpty() }.joinToString(" · ")
            val out = l.optBoolean("out")
            val lineText = Tr.t(l.optString("line"))
            val longLine = lineText.length > 24
            Column(Modifier.fillMaxWidth().then(if (profile.isNotEmpty()) Modifier.clickable { open(profile) }.testTag("accounts.login.$profile") else Modifier),
                verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    val pv = l.optString("provider")
                    if (ProviderMarks.spec(pv) != null) ProviderMark(pv, 13.dp)
                    DMono(what, dcs.onSurfaceVariant, 11, lines = 2, modifier = Modifier.weight(1f))
                    if (!out && !longLine && lineText.isNotEmpty()) DMono(lineText, tone(l.optString("tone")), 11)
                }
                if (!out && longLine) DMono(lineText, tone(l.optString("tone")), 11, lines = Int.MAX_VALUE)
                if (l.optBoolean("default")) DText(Tr.t("Used for new threads"), dcs.onSurfaceVariant, 11, modifier = Modifier.background(dcs.surface, androidx.compose.foundation.shape.CircleShape).padding(horizontal = 9.dp, vertical = 1.dp), bold = true, lines = 1)
                // out: the hold on a line of its own (its end time is the point), the state word beside it
                if (out) DMono(Tr.t(l.optString("hold")) + " · " + lineText, dcs.error, 11, lines = 2)
                l.optJSONArray("bars").objects().forEach { UsageBar(it, usage.line("${l.optString("hist")}/${it.optString("window")}")) }
                if (l.optString("note").isNotEmpty()) DMono(Tr.t(l.optString("note")), dfaint, 11)
                val also = l.optJSONArray("also").strictStrings()
                if (also.isNotEmpty()) DMono(Msg.ios_acct_also(also.joinToString(", ")), dfaint, 11, lines = 2)
            }
        }
    }
}

@Composable
private fun AccountRow(a: JSONObject, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clip(dShapeCard).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).background(dcs.surfaceVariant).clickable(onClick = onClick).padding(10.dp).testTag("accounts.row.${a.optString("id")}"),
        horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Box(Modifier.padding(top = 5.dp)) { DDot(tone(a.optString("tone")), 8) }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(streamed(a.optString("label")), Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
                DMono(Tr.t(a.optString("line")), tone(a.optString("tone")), 11)
            }
            if (a.optString("email").isNotEmpty()) DMono(a.optString("email"), dcs.onSurfaceVariant, 11)
            val bars = a.optJSONArray("bars").objects()
            if (bars.isNotEmpty()) bars.forEach { UsageBar(it) } else if (a.optString("limits").isNotEmpty()) DMono(Tr.t(a.optString("limits")), dfaint, 11, lines = 2)
            if (a.optString("hold").isNotEmpty()) DMono(Tr.t(a.optString("hold")), dwarn, 11)
        }
    }
}

/** One account. `start`: an alert's tap opened it, so its sign-in starts at once (unless one is under way or it works again). */
@Composable
internal fun AccountScreen(id: String, start: Boolean, back: () -> Unit, moved: (String) -> Unit = {}) {
    var a by remember(id) { mutableStateOf<JSONObject?>(null) }
    var failure by remember(id) { mutableStateOf("") }
    var actionError by remember(id) { mutableStateOf("") }
    var code by remember(id) { mutableStateOf("") }
    var confirm by remember(id) { mutableStateOf(false) }
    var started by remember(id) { mutableStateOf(false) }
    val scope = rememberCoroutineScope(); val ctx = LocalContext.current
    suspend fun load() { try { a = DataClient.call("account.view", JSONObject().put("profile", id)).optJSONObject("account"); failure = "" } catch (e: Exception) { failure = e.message ?: "" } }
    suspend fun act(action: String, extra: JSONObject.() -> Unit = {}) {
        val p = JSONObject().put("profile", id).put("action", action).apply(extra)
        val port = if (action == "signin" && GoogleLoop.wants(id, a?.optBoolean("loopback") == true)) GoogleLoop.listen() else null
        if (port != null) p.put("redirect", GoogleLoop.redirect(port))
        try {
            val r = DataClient.call("account.act", p)
            actionError = ""
            if (action == "remove") { GoogleLoop.stop(); back(); return }
            a = r.optJSONObject("account"); failure = ""; if (action == "code") code = ""
            if (port != null) GoogleLoop.profile = a?.optString("id")?.ifEmpty { id } ?: id
        } catch (e: Exception) { if (port != null) GoogleLoop.stop(); actionError = e.message ?: Msg.android_failed_generic; load() }
    }
    LaunchedEffect(id, DataClient.conn) {
        load()
        val x = a
        if (start && !started && x != null && x.optJSONObject("signin")?.optBoolean("busy") != true && x.optString("state") != "connected") { started = true; act("signin") }
    }
    // Google's sign-in comes back here: the browser opens once with the hub's link, and the caught address sent, the view is read again
    val signinUrl = a?.optJSONObject("signin")?.optString("url") ?: ""
    LaunchedEffect(signinUrl) { if (signinUrl.isNotEmpty()) GoogleLoop.open(ctx, signinUrl) }
    // the new account is google:<id> once signed in: its own screen (bot toggles, Remove) replaces google:new
    LaunchedEffect(GoogleLoop.tick) { if (GoogleLoop.tick > 0) { val l = GoogleLoop.landed; if (l.startsWith("google:") && l != id) moved(l) else load() } }
    // a sign-in under way: the hub is asked again until it is over (the only polling here, and only then)
    val busy = a?.optJSONObject("signin")?.optBoolean("busy") == true || a?.optString("state") == "connecting"
    LaunchedEffect(id, busy) { while (busy) { delay(1500); DataClient.awaitVisibleSettings(); load(); if (a?.optJSONObject("signin")?.optBoolean("busy") != true && a?.optString("state") != "connecting") break } }
    Column(Modifier.fillMaxSize()) {
        DBar(a?.let { "${it.optString("title")} · ${it.optString("label")}" } ?: Msg.android_account, back)
        Column(Modifier.padding(16.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            val x = a
            if (x == null) DMono(if (failure.isEmpty()) Msg.android_rescue_asking else Tr.t(failure), if (failure.isEmpty()) dfaint else dcs.error, 12)
            else {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.testTag("account.state")) { DDot(tone(x.optString("tone")), 8); Spacer(Modifier.width(8.dp)); DMono(Tr.t(x.optString("line")), tone(x.optString("tone")), 13, bold = true) }
                if (x.optString("email").isNotEmpty()) DMono(if (x.optString("plan").isEmpty()) x.optString("email") else "${x.optString("email")} · ${x.optString("plan")}", dcs.onSurfaceVariant, 12)
                if (x.optString("message").isNotEmpty()) DMono(Tr.t(x.optString("message")), dcs.onSurfaceVariant, 12, lines = 4)
                x.optJSONArray("limits").strictStrings().forEach { DMono(Tr.t(it), dfaint, 12) }
                if (x.optString("hold").isNotEmpty()) DMono(Tr.t(x.optString("hold")), dwarn, 12)
                x.optJSONObject("signin")?.let { s ->
                    DLine()
                    Text(streamed(Tr.t(s.optString("text"))), color = if (s.optBoolean("done")) dok else dcs.onSurface, fontFamily = BpMono, fontSize = 13.sp, modifier = Modifier.testTag("account.signin.text"))
                    val url = s.optString("url")
                    // a device code goes to the clipboard with the press that opens the provider's page, ready to paste there
                    val deviceCode = s.optString("code")
                    if (url.isNotEmpty()) Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        DBtn(if (deviceCode.isEmpty()) Msg.android_signin_open else Msg.signin_opencopy, true, modifier = Modifier.testTag("account.signin.open")) { if (deviceCode.isNotEmpty()) copyToClipboard(ctx, deviceCode); ctx.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
                        CopyChip(Msg.menu_copylink, url, Modifier.testTag("account.signin.copylink"))
                    }
                    val c = s.optString("code")
                    if (c.isNotEmpty()) {
                        StreamerCover(code = true) { Text(c, color = dcs.onSurface, fontFamily = BpMono, fontSize = 28.sp, fontWeight = FontWeight.Bold, modifier = Modifier.testTag("account.signin.code")) }
                        CopyChip(Msg.android_copy_code, c, Modifier.testTag("account.signin.copycode"))
                    }
                    if (s.optBoolean("paste")) {
                        DField(code, { code = it }, Msg.android_code_paste, Modifier.testTag("account.signin.field"), mono = true)
                        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            DBtn(Msg.android_paste, false) { (ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).primaryClip?.getItemAt(0)?.coerceToText(ctx)?.toString()?.let { code = it } }
                            DBtn(Msg.android_code_send, true, code.isNotBlank(), Modifier.testTag("account.signin.send")) { scope.launch { act("code") { put("code", code.trim()) } } }
                        }
                    }
                    if (s.optString("error").isNotEmpty()) DMono(Tr.t(s.optString("error")), dcs.error, 12, lines = 4)
                }
                DLine()
                x.optJSONArray("actions").objects().forEach { b ->
                    val action = b.optString("action")
                    DBtn(Tr.t(b.optString("label")), action == "signin" && x.optString("state") == "expired", modifier = Modifier.testTag("account.act.$action"), danger = b.optBoolean("danger")) {
                        if (action == "remove") confirm = true else scope.launch { act(action) }
                    }
                }
                val problem = actionError.ifEmpty { failure }
                if (problem.isNotEmpty()) DMono(Tr.t(problem), dcs.error, 12, Modifier.testTag("account.error"), lines = 4)
            }
        }
    }
    if (confirm) AlertDialog(shape = dShapeDialog, onDismissRequest = { confirm = false }, text = { Text(streamed(Tr.t(a?.optString("remove") ?: "")), fontFamily = BpUi, fontSize = 14.sp) },
        confirmButton = { TextButton(onClick = { confirm = false; scope.launch { act("remove") } }) { Text(Msg.common_remove, color = dcs.error, fontFamily = BpUi) } },
        dismissButton = { TextButton(onClick = { confirm = false }) { Text(Msg.android_keep, fontFamily = BpUi) } })
}
