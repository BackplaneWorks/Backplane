package dev.backplane.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Backplane Enterprise sign-in (OIDC PKCE via Custom Tabs + token fallback) and Cloud Hubs (discover, wake, 1-tap connect). */
@Composable
internal fun EnterpriseCard(inSettings: Boolean, onConnected: () -> Unit) {
    val ctx = LocalContext.current
    var expanded by remember { mutableStateOf(inSettings || EnterpriseAuth.signedIn || EnterpriseAuth.signingIn || EnterpriseAuth.error.isNotEmpty()) }
    LaunchedEffect(EnterpriseAuth.signedIn, EnterpriseAuth.signingIn, EnterpriseAuth.error) {
        if (EnterpriseAuth.signedIn || EnterpriseAuth.signingIn || EnterpriseAuth.error.isNotEmpty()) expanded = true
    }

    Column(
        Modifier
            .fillMaxWidth()
            .clip(Kit.cardShape)
            .background(Kit.card)
            .padding(if (inSettings) 14.dp else 12.dp)
            .testTag("enterprise.card"),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        DText(Msg.mobile_enterprise_title, Kit.text, 17, bold = true)
        if (EnterpriseAuth.signedIn) {
            SignedInBody(onConnected)
        } else if (!expanded) {
            DText(Msg.mobile_enterprise_blurb, Kit.dim, 13, lines = 3)
            KitButton(Msg.mobile_enterprise_signin, KitKey.Fill, Modifier.fillMaxWidth().testTag("enterprise.open")) {
                expanded = true
            }
        } else {
            SignedOutBody(ctx, inSettings)
        }
        // The connected hub's identity can differ from the phone's Cloud Hub account.
        if (inSettings && DataClient.conn == DataClient.Conn.ONLINE && DataClient.has("enterprise") && !DataClient.streamer) {
            key(DataClient.usingKey, EnterpriseAuth.signedIn) { HubTeam() }
        }
    }
}

@Composable
private fun SignedOutBody(ctx: android.content.Context, inSettings: Boolean) {
    var urlText by remember { mutableStateOf(EnterpriseAuth.baseUrl.ifEmpty { EnterpriseLogic.DEFAULT_URL }) }
    var urlFocused by remember { mutableStateOf(false) }
    var orgText by remember { mutableStateOf(EnterpriseAuth.orgSlug) }
    var showToken by remember { mutableStateOf(false) }
    var tokenText by remember { mutableStateOf("") }
    var tokenFocused by remember { mutableStateOf(false) }

    DText(Msg.mobile_enterprise_blurb, Kit.dim, 13, lines = 3)
    if (!inSettings) DText(Msg.mobile_enterprise_server, Kit.dim, 11)
    // Include the insets in the editor's own target, even when the URL is a single short line.
    BasicTextField(
        value = urlText,
        onValueChange = { urlText = it; EnterpriseAuth.clearError() },
        modifier = Modifier.fillMaxWidth().clip(dShape).background(Kit.well).border(dFieldLine(Color.Unspecified, urlFocused), dShape)
            .onFocusChanged { urlFocused = it.isFocused }.testTag("enterprise.url"),
        textStyle = TextStyle(color = Kit.text, fontFamily = BpMono, fontSize = 13.sp),
        cursorBrush = SolidColor(Kit.accent),
        singleLine = true,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next, keyboardType = KeyboardType.Uri, autoCorrectEnabled = false),
        decorationBox = { inner ->
            Box(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(10.dp), contentAlignment = Alignment.CenterStart) {
                if (urlText.isEmpty()) DText(Msg.mobile_enterprise_server, Kit.dim, 13)
                inner()
            }
        },
    )
    if (!inSettings) DText(Msg.mobile_enterprise_org, Kit.dim, 11)
    DField(
        orgText,
        { orgText = it; EnterpriseAuth.resetProviders(); EnterpriseAuth.clearError() },
        Msg.mobile_enterprise_org,
        Modifier.testTag("enterprise.org"),
        single = true,
        keyboard = KeyboardOptions(imeAction = ImeAction.Done, autoCorrectEnabled = false),
        actions = KeyboardActions(onDone = {
            if (orgText.trim().isNotEmpty()) EnterpriseAuth.startSso(ctx, urlText, orgText)
        }),
        mono = true,
    )
    DText(Msg.mobile_enterprise_org_hint, Kit.dim, 12, lines = 2)

    if (EnterpriseAuth.signingIn) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DText(Msg.mobile_enterprise_signing, Kit.text, 13, Modifier.weight(1f).testTag("enterprise.signing"), lines = 2)
            KitButton(Msg.common_cancel, KitKey.Quiet, Modifier.testTag("enterprise.cancel")) {
                EnterpriseAuth.cancelSignIn()
            }
        }
    } else if (orgText.trim().isNotEmpty()) {
        KitButton(Msg.mobile_enterprise_sso, KitKey.Fill, Modifier.fillMaxWidth().testTag("enterprise.sso"), enabled = !EnterpriseAuth.busy) {
            EnterpriseAuth.startSso(ctx, urlText, orgText)
        }
        if (EnterpriseAuth.providers.size > 1) {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                EnterpriseAuth.providers.forEach { p ->
                    KitButton(p.displayName, KitKey.Plain, Modifier.fillMaxWidth().testTag("enterprise.provider.${p.id}"), enabled = !EnterpriseAuth.busy) {
                        EnterpriseAuth.startProvider(ctx, urlText, orgText, p.id)
                    }
                }
            }
        }
    } else {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            KitButton(Msg.mobile_enterprise_google, KitKey.Fill, Modifier.fillMaxWidth().testTag("enterprise.google"), enabled = !EnterpriseAuth.busy) {
                EnterpriseAuth.startSocial(ctx, urlText, orgText, "google")
            }
            KitButton(Msg.mobile_enterprise_github, KitKey.Plain, Modifier.fillMaxWidth().testTag("enterprise.github"), enabled = !EnterpriseAuth.busy) {
                EnterpriseAuth.startSocial(ctx, urlText, orgText, "github")
            }
        }
    }

    KitButton(
        if (showToken) Msg.mobile_enterprise_token_hide else Msg.mobile_enterprise_token_use,
        KitKey.Quiet,
        Modifier.testTag("enterprise.token.toggle"),
    ) { showToken = !showToken }

    if (showToken) {
        BasicTextField(
            value = tokenText,
            onValueChange = { tokenText = it; EnterpriseAuth.clearError() },
            textStyle = TextStyle(color = Kit.text, fontFamily = BpMono, fontSize = 13.sp),
            cursorBrush = SolidColor(Kit.accent),
            singleLine = true,
            visualTransformation = PasswordVisualTransformation(),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false, imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = {
                if (tokenText.isNotBlank() && !EnterpriseAuth.busy) EnterpriseAuth.signInWithToken(urlText, tokenText)
            }),
            modifier = Modifier.fillMaxWidth().clip(Kit.inner).background(Kit.well)
                .border(dFieldLine(Color.Unspecified, tokenFocused), Kit.inner)
                .onFocusChanged { tokenFocused = it.isFocused }.testTag("enterprise.token.field"),
            decorationBox = { inner ->
                Box(Modifier.fillMaxWidth().heightIn(min = Kit.touch).padding(10.dp), contentAlignment = Alignment.CenterStart) {
                    if (tokenText.isEmpty()) DText(Msg.enterprise_token_placeholder, Kit.dim, 13, lines = 1)
                    inner()
                }
            },
        )
        KitButton(Msg.mobile_enterprise_token_signin, KitKey.Plain, Modifier.fillMaxWidth().testTag("enterprise.token.go"), enabled = tokenText.isNotBlank() && !EnterpriseAuth.busy) {
            EnterpriseAuth.signInWithToken(urlText, tokenText)
        }
    }

    if (EnterpriseAuth.error.isNotEmpty()) {
        DText(Tr.t(EnterpriseAuth.error), Kit.bad, 13, Modifier.testTag("enterprise.error"))
    }
}

@Composable
private fun SignedInBody(onConnected: () -> Unit) {
    var confirmSignOut by remember { mutableStateOf(false) }

    LaunchedEffect(EnterpriseAuth.signedIn) {
        if (EnterpriseAuth.signedIn) EnterpriseAuth.refreshHubs()
    }
    LaunchedEffect(EnterpriseAuth.hubs, EnterpriseAuth.autoConnectHubId) {
        val target = EnterpriseAuth.autoConnectHubId ?: return@LaunchedEffect
        val ready = EnterpriseAuth.hubs.firstOrNull { it.id == target && it.canConnect } ?: return@LaunchedEffect
        EnterpriseAuth.clearAutoConnect()
        if (EnterpriseAuth.connectHub(ready)) onConnected()
    }

    if (confirmSignOut) {
        AlertDialog(
            shape = dShapeDialog,
            onDismissRequest = { confirmSignOut = false },
            title = { Text(Msg.mobile_enterprise_signout, fontFamily = BpUi, fontSize = 16.sp, fontWeight = FontWeight.SemiBold) },
            text = { Text(Msg.enterprise_signout_confirm, fontFamily = BpUi, fontSize = 14.sp) },
            confirmButton = {
                KitButton(Msg.mobile_enterprise_signout, KitKey.Danger, Modifier.testTag("enterprise.signout.confirm")) {
                    confirmSignOut = false
                    EnterpriseAuth.signOut()
                }
            },
            dismissButton = {
                KitButton(Msg.common_cancel, KitKey.Quiet, Modifier.testTag("enterprise.signout.cancel")) {
                    confirmSignOut = false
                }
            },
        )
    }

    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(Kit.tight)) {
        val who = EnterpriseAuth.email.ifEmpty { EnterpriseAuth.displayName }.ifEmpty { EnterpriseAuth.orgName }
        if (who.isNotEmpty()) DText(who, Kit.text, 15, bold = true, lines = 2)
        val org = EnterpriseAuth.orgName.ifEmpty { EnterpriseAuth.orgSlug }
        if (org.isNotEmpty() && org != who) DText(org, Kit.dim, 14)
        DMono(EnterpriseAuth.baseUrl, Kit.dim, 12)
    }
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(Kit.small)) {
        KitButton(Msg.mobile_enterprise_refresh, KitKey.Quiet, Modifier.weight(1f).testTag("enterprise.refresh"), enabled = !EnterpriseAuth.loadingHubs) {
            EnterpriseAuth.refreshHubs()
        }
        KitButton(Msg.mobile_enterprise_signout, KitKey.Danger, Modifier.weight(1f).testTag("enterprise.signout"), enabled = !EnterpriseAuth.busy) {
            confirmSignOut = true
        }
    }

    if (EnterpriseAuth.error.isNotEmpty()) {
        DText(Tr.t(EnterpriseAuth.error), Kit.bad, 13, Modifier.testTag("enterprise.error"))
    }

    DLine()
    DText(Msg.mobile_enterprise_hubs, Kit.text, 16, bold = true)

    if (EnterpriseAuth.hubs.isEmpty() && (!EnterpriseAuth.hubsLoaded || EnterpriseAuth.loadingHubs)) {
        if (EnterpriseAuth.loadingHubs || EnterpriseAuth.error.isEmpty()) {
            DText(Msg.viewer_loading, Kit.dim, 13, Modifier.testTag("enterprise.hubs.loading"))
        }
    } else if (EnterpriseAuth.hubs.isEmpty()) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            DText(Msg.mobile_enterprise_hubs_none, Kit.dim, 13, Modifier.testTag("enterprise.hubs.empty"))
            if (EnterpriseAuth.mayCreate) {
                KitButton(if (EnterpriseAuth.creatingHub) Msg.cloud_onboard_creating else Msg.cloud_onboard_create, KitKey.Fill, Modifier.fillMaxWidth().testTag("enterprise.hubs.create"), enabled = !EnterpriseAuth.creatingHub) {
                    EnterpriseAuth.createHub()
                }
            } else {
                DText(Msg.cloud_onboard_err_admin, Kit.dim, 12, Modifier.testTag("enterprise.hubs.adminonly"))
            }
        }
    } else {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            EnterpriseAuth.hubs.forEach { hub ->
                CloudHubRow(hub, onConnected)
            }
        }
    }
}

@Composable
private fun CloudHubRow(hub: EnterpriseLogic.CloudHub, onConnected: () -> Unit) {
    val expectedKey = EnterpriseAuth.hubKeyFor(hub.id)
    val inUse = expectedKey != null && DataClient.usingKey == expectedKey && DataClient.link != null && !DataClient.needsRepair
    val pill = when (hub.status) {
        EnterpriseLogic.CloudHubStatus.ONLINE -> StatusPillModel(PillKind.DONE, Msg.mobile_enterprise_hub_online, PillTone.OK)
        EnterpriseLogic.CloudHubStatus.STARTING -> StatusPillModel(PillKind.WAITING, Msg.mobile_enterprise_hub_starting, PillTone.WAIT)
        EnterpriseLogic.CloudHubStatus.STOPPING -> StatusPillModel(PillKind.WAITING, Msg.mobile_enterprise_hub_stopping, PillTone.WAIT)
        EnterpriseLogic.CloudHubStatus.STOPPED -> StatusPillModel(PillKind.FAILED, Msg.cloud_onboard_sleeping, PillTone.BAD_OUTLINE)
    }

    Row(
        Modifier
            .fillMaxWidth()
            .padding(vertical = Kit.tight)
            .testTag("enterprise.hub.${hub.id}"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            DText(hub.label.ifEmpty { Msg.mobile_enterprise_cloud }, Kit.text, 14, bold = true, lines = 1)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                StatusPill(pill, Modifier.testTag("enterprise.hub.state.${hub.id}"))
                if (hub.region.isNotEmpty()) DText(hub.region, Kit.dim, 11)
            }
        }
        if (inUse) {
            DText(Msg.mobile_enterprise_hub_inuse, Kit.ok, 12, Modifier.testTag("enterprise.hub.inuse.${hub.id}"), bold = true)
        } else if (hub.canConnect) {
            KitButton(Msg.mobile_enterprise_hub_connect, KitKey.Plain, Modifier.testTag("enterprise.hub.connect.${hub.id}")) {
                if (EnterpriseAuth.connectHub(hub)) onConnected()
            }
        } else if (hub.canWake) {
            KitButton(Msg.cloud_onboard_wake_open, KitKey.Plain, Modifier.testTag("enterprise.hub.wake.${hub.id}"), enabled = hub.id !in EnterpriseAuth.wakingIds) {
                EnterpriseAuth.wakeAndOpen(hub.id)
            }
        }
    }
}

@Composable
private fun HubTeam() {
    var selected by remember { mutableStateOf("") }
    DLine()
    DText(DataClient.hubName, Kit.text, 14, bold = true, lines = 1)
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(Kit.small)) {
        val members = selected == "teams.overview"
        KitButton(if (members) Msg.common_close else Msg.native_room_members, KitKey.Plain,
            Modifier.weight(1f).testTag("enterprise.team")) {
            selected = if (members) "" else "teams.overview"
        }
        if (EnterpriseOrder.requiredKeys.all { Tr.has(it) }) {
            val orders = selected == "orders.list"
            KitButton(if (orders) Msg.common_close else Tr.key(EnterpriseOrder.TAB), KitKey.Plain,
                Modifier.weight(1f).testTag("enterprise.orders")) {
                selected = if (orders) "" else "orders.list"
            }
        }
    }
    if (selected.isEmpty()) return
    val op = selected
    var attempt by remember(op) { mutableIntStateOf(0) }
    var result by remember(op, attempt) { mutableStateOf<org.json.JSONObject?>(null) }
    LaunchedEffect(op, attempt) {
        result = try {
            DataClient.call("enterprise", org.json.JSONObject().put("op", op))
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (_: Exception) {
            org.json.JSONObject().put("state", "error").put("message", Msg.mobile_enterprise_err_unreachable)
        }
    }
    val reply = result
    if (reply == null) {
        DText(Msg.viewer_loading, Kit.dim, 13)
        return
    }
    if (op == "orders.list") {
        HubOrders(reply) { attempt++ }
        return
    }
    val team = remember(reply) { EnterpriseLogic.teamOverview(reply) }
    if (team.organization.isNotBlank()) DText(team.organization, Kit.text, 15, bold = true)
    if (team.identity.isNotBlank()) DText(team.identity, Kit.dim, 13)
    if (team.state == "offline" || (team.state == "error" && team.fetchedAt > 0)) {
        val date = if (team.fetchedAt > 0) java.text.DateFormat.getDateTimeInstance().format(java.util.Date(team.fetchedAt)) else ""
        val label = if (team.state == "offline") Msg.android_offline_cap else ""
        DText(listOf(label, date).filter { it.isNotBlank() }.joinToString(" · "), Kit.dim, 12)
    }
    if (team.message.isNotBlank()) DText(team.message, Kit.dim, 13)
    else if (team.state !in setOf("ok", "offline")) {
        DText(if (team.state == "signed_out") Msg.gpui_acct_signed_out else Msg.android_hub_refused, Kit.bad, 13)
    }
    var limit by remember(reply) { mutableIntStateOf(12) }
    if (team.state == "ok" || team.members.isNotEmpty()) {
        DText(Msg.native_room_members + " · " + team.members.size, Kit.dim, 12)
        team.members.take(limit).forEach { (name, detail) ->
            Column {
                DText(name, Kit.text, 14)
                if (detail.isNotEmpty()) DText(detail, Kit.dim, 12)
            }
        }
        if (limit < team.members.size) KitButton(Msg.common_more, KitKey.Quiet) { limit += 12 }
    }
    if (team.canRefresh) {
        KitButton(Msg.mobile_enterprise_refresh, KitKey.Quiet, Modifier.testTag("enterprise.team.refresh")) { attempt++ }
    }
}

@Composable
private fun HubOrders(reply: org.json.JSONObject, refresh: () -> Unit) {
    val state = reply.optString("state", "error")
    val message = reply.optString("message")
    val rows = remember(reply) { EnterpriseOrder.list(reply) }
    if (message.isNotEmpty()) DText(message, Kit.dim, 13)
    else if (state != "ok") {
        DText(when (state) {
            "offline" -> Msg.android_offline_cap
            "signed_out" -> Msg.gpui_acct_signed_out
            else -> Msg.android_hub_refused
        }, Kit.dim, 13)
    }
    val fetched = reply.optLong("fetched_at")
    if (fetched > 0 && state in setOf("offline", "error")) {
        DText(java.text.DateFormat.getDateTimeInstance().format(java.util.Date(fetched)), Kit.dim, 12)
    }
    if (state == "ok" && rows.isEmpty()) DText(Tr.key(EnterpriseOrder.EMPTY), Kit.dim, 13)
    var limit by remember(reply) { mutableIntStateOf(12) }
    rows.take(limit).forEach { row ->
        Column(verticalArrangement = Arrangement.spacedBy(Kit.tight)) {
            DText(row.title, Kit.text, 14, bold = true)
            DText(if (Tr.has(row.labelKey)) Tr.key(row.labelKey) else row.fallback,
                if (row.waiting) Kit.warn else Kit.text, 14)
            if (row.detail.isNotBlank()) DText(row.detail, Kit.dim, 12)
        }
    }
    if (limit < rows.size) KitButton(Msg.common_more, KitKey.Quiet) { limit += 12 }
    if (state in setOf("ok", "offline", "error")) {
        KitButton(Msg.mobile_enterprise_refresh, KitKey.Quiet, Modifier.testTag("enterprise.orders.refresh"), onClick = refresh)
    }
}
