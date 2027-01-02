package dev.backplane.mobile

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.ui.text.style.TextOverflow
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
            .clip(dShapeCard)
            .background(if (inSettings) dcs.surface else dcs.surfaceContainerHigh)
            .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
            .padding(if (inSettings) 14.dp else 12.dp)
            .testTag("enterprise.card"),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (inSettings) {
            DMono(Msg.mobile_enterprise_title.uppercase(), dfaint, 11)
        } else {
            DText(Msg.mobile_enterprise_title, dcs.onSurface, 16, bold = true, lines = 1)
        }
        if (EnterpriseAuth.signedIn) {
            SignedInBody(onConnected)
        } else if (!expanded) {
            DText(Msg.mobile_enterprise_blurb, dcs.onSurfaceVariant, 13, lines = 3)
            DBtn(Msg.mobile_enterprise_signin, true, true, Modifier.fillMaxWidth().testTag("enterprise.open")) {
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

    DText(Msg.mobile_enterprise_blurb, dcs.onSurfaceVariant, 13, lines = 3)
    if (!inSettings) DMono(Msg.mobile_enterprise_server, dcs.onSurfaceVariant, 11)
    // Include the insets in the editor's own target, even when the URL is a single short line.
    BasicTextField(
        value = urlText,
        onValueChange = { urlText = it; EnterpriseAuth.clearError() },
        modifier = Modifier.fillMaxWidth().clip(dShape).background(dview).border(dFieldLine(Color.Unspecified, urlFocused), dShape)
            .onFocusChanged { urlFocused = it.isFocused }.testTag("enterprise.url"),
        textStyle = TextStyle(color = dcs.onSurface, fontFamily = BpMono, fontSize = 13.sp),
        cursorBrush = SolidColor(dcs.primary),
        singleLine = true,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next, keyboardType = KeyboardType.Uri, autoCorrectEnabled = false),
        decorationBox = { inner ->
            Box(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(10.dp), contentAlignment = Alignment.CenterStart) {
                if (urlText.isEmpty()) DMono(Msg.mobile_enterprise_server, dfaint, 13)
                inner()
            }
        },
    )
    if (!inSettings) DMono(Msg.mobile_enterprise_org, dcs.onSurfaceVariant, 11)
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
    DText(Msg.mobile_enterprise_org_hint, dcs.onSurfaceVariant, 12, lines = 2)

    if (EnterpriseAuth.signingIn) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DText(Msg.mobile_enterprise_signing, dcs.onSurface, 13, Modifier.weight(1f).testTag("enterprise.signing"), lines = 2)
            DBtn(Msg.common_cancel, false, true, Modifier.testTag("enterprise.cancel"), small = true) {
                EnterpriseAuth.cancelSignIn()
            }
        }
    } else if (orgText.trim().isNotEmpty()) {
        DBtn(Msg.mobile_enterprise_sso, true, !EnterpriseAuth.busy, Modifier.fillMaxWidth().testTag("enterprise.sso")) {
            EnterpriseAuth.startSso(ctx, urlText, orgText)
        }
        if (EnterpriseAuth.providers.size > 1) {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                EnterpriseAuth.providers.forEach { p ->
                    DBtn(p.displayName, false, !EnterpriseAuth.busy, Modifier.fillMaxWidth().testTag("enterprise.provider.${p.id}")) {
                        EnterpriseAuth.startProvider(ctx, urlText, orgText, p.id)
                    }
                }
            }
        }
    } else {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            DBtn(Msg.mobile_enterprise_google, true, !EnterpriseAuth.busy, Modifier.fillMaxWidth().testTag("enterprise.google")) {
                EnterpriseAuth.startSocial(ctx, urlText, orgText, "google")
            }
            DBtn(Msg.mobile_enterprise_github, false, !EnterpriseAuth.busy, Modifier.fillMaxWidth().testTag("enterprise.github")) {
                EnterpriseAuth.startSocial(ctx, urlText, orgText, "github")
            }
        }
    }

    DText(
        if (showToken) Msg.mobile_enterprise_token_hide else Msg.mobile_enterprise_token_use,
        dcs.primary,
        13,
        Modifier
            .clickable { showToken = !showToken }
            .padding(vertical = 4.dp)
            .testTag("enterprise.token.toggle"),
        bold = true,
        lines = 1,
    )

    if (showToken) {
        Box(
            Modifier
                .fillMaxWidth()
                .clip(dShape)
                .background(dview)
                .border(BorderStroke(if (tokenFocused) 1.5.dp else 1.dp, if (tokenFocused) dcs.primary else dcs.outlineVariant), dShape)
                .padding(horizontal = 10.dp, vertical = 10.dp),
        ) {
            if (tokenText.isEmpty()) {
                Text(Msg.enterprise_token_placeholder, color = dfaint, fontFamily = BpMono, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            BasicTextField(
                value = tokenText,
                onValueChange = { tokenText = it; EnterpriseAuth.clearError() },
                textStyle = TextStyle(color = dcs.onSurface, fontFamily = BpMono, fontSize = 13.sp),
                cursorBrush = SolidColor(dcs.primary),
                singleLine = true,
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false, imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = {
                    if (tokenText.isNotBlank() && !EnterpriseAuth.busy) EnterpriseAuth.signInWithToken(urlText, tokenText)
                }),
                modifier = Modifier
                    .fillMaxWidth()
                    .onFocusChanged { tokenFocused = it.isFocused }
                    .testTag("enterprise.token.field"),
            )
        }
        DBtn(
            Msg.mobile_enterprise_token_signin,
            false,
            tokenText.isNotBlank() && !EnterpriseAuth.busy,
            Modifier.fillMaxWidth().testTag("enterprise.token.go"),
        ) {
            EnterpriseAuth.signInWithToken(urlText, tokenText)
        }
    }

    if (EnterpriseAuth.error.isNotEmpty()) {
        DText(Tr.t(EnterpriseAuth.error), dcs.error, 13, Modifier.testTag("enterprise.error"))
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
                DBtn(Msg.mobile_enterprise_signout, true, modifier = Modifier.testTag("enterprise.signout.confirm"), danger = true) {
                    confirmSignOut = false
                    EnterpriseAuth.signOut()
                }
            },
            dismissButton = {
                DBtn(Msg.common_cancel, false, modifier = Modifier.testTag("enterprise.signout.cancel")) {
                    confirmSignOut = false
                }
            },
        )
    }

    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            val who = EnterpriseAuth.email.ifEmpty { EnterpriseAuth.displayName }.ifEmpty { EnterpriseAuth.orgName }.ifEmpty { EnterpriseAuth.baseUrl }
            DText(who, dcs.onSurface, 14, bold = true, lines = 1)
            if (EnterpriseAuth.orgName.isNotEmpty() || EnterpriseAuth.orgSlug.isNotEmpty()) {
                DMono(EnterpriseAuth.orgName.ifEmpty { EnterpriseAuth.orgSlug }, dcs.onSurfaceVariant, 12)
            }
            DMono(EnterpriseAuth.baseUrl, dfaint, 11)
        }
        DBtn(Msg.mobile_enterprise_refresh, false, !EnterpriseAuth.loadingHubs, Modifier.testTag("enterprise.refresh"), small = true) {
            EnterpriseAuth.refreshHubs()
        }
        DBtn(Msg.mobile_enterprise_signout, false, !EnterpriseAuth.busy, Modifier.testTag("enterprise.signout"), danger = true, small = true) {
            confirmSignOut = true
        }
    }

    if (EnterpriseAuth.error.isNotEmpty()) {
        DText(Tr.t(EnterpriseAuth.error), dcs.error, 13, Modifier.testTag("enterprise.error"))
    }

    DLine()
    DMono(Msg.mobile_enterprise_hubs.uppercase(), dfaint, 11, bold = true)

    if (EnterpriseAuth.hubs.isEmpty() && (!EnterpriseAuth.hubsLoaded || EnterpriseAuth.loadingHubs)) {
        if (EnterpriseAuth.loadingHubs || EnterpriseAuth.error.isEmpty()) {
            DText(Msg.viewer_loading, dcs.onSurfaceVariant, 13, Modifier.testTag("enterprise.hubs.loading"))
        }
    } else if (EnterpriseAuth.hubs.isEmpty()) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            DText(Msg.mobile_enterprise_hubs_none, dcs.onSurfaceVariant, 13, Modifier.testTag("enterprise.hubs.empty"))
            if (EnterpriseAuth.mayCreate) {
                DBtn(
                    if (EnterpriseAuth.creatingHub) Msg.cloud_onboard_creating else Msg.cloud_onboard_create,
                    true,
                    !EnterpriseAuth.creatingHub,
                    Modifier.fillMaxWidth().testTag("enterprise.hubs.create"),
                ) {
                    EnterpriseAuth.createHub()
                }
            } else {
                DText(Msg.cloud_onboard_err_admin, dfaint, 12, Modifier.testTag("enterprise.hubs.adminonly"))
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
            .clip(dShape)
            .background(dview)
            .border(BorderStroke(1.dp, dcs.outlineVariant), dShape)
            .padding(horizontal = 10.dp, vertical = 8.dp)
            .testTag("enterprise.hub.${hub.id}"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            DText(hub.label.ifEmpty { Msg.mobile_enterprise_cloud }, dcs.onSurface, 14, bold = true, lines = 1)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                StatusPill(pill, Modifier.testTag("enterprise.hub.state.${hub.id}"))
                if (hub.region.isNotEmpty()) DMono(hub.region, dfaint, 11)
            }
        }
        if (inUse) {
            DMono(Msg.mobile_enterprise_hub_inuse, dok, 12, Modifier.testTag("enterprise.hub.inuse.${hub.id}"), bold = true)
        } else if (hub.canConnect) {
            DBtn(Msg.mobile_enterprise_hub_connect, true, true, Modifier.testTag("enterprise.hub.connect.${hub.id}"), small = true) {
                if (EnterpriseAuth.connectHub(hub)) onConnected()
            }
        } else if (hub.canWake) {
            DBtn(Msg.cloud_onboard_wake_open, false, hub.id !in EnterpriseAuth.wakingIds, Modifier.testTag("enterprise.hub.wake.${hub.id}"), small = true) {
                EnterpriseAuth.wakeAndOpen(hub.id)
            }
        }
    }
}

@Composable
private fun HubTeam() {
    var expanded by remember { mutableStateOf(false) }
    DLine()
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        DText(DataClient.hubName, dcs.onSurface, 14, Modifier.weight(1f), bold = true, lines = 1)
        DBtn(if (expanded) Msg.common_close else Msg.native_room_members, false,
            modifier = Modifier.testTag("enterprise.team"), small = true) { expanded = !expanded }
    }
    if (!expanded) return
    var attempt by remember { mutableIntStateOf(0) }
    var result by remember(attempt) { mutableStateOf<EnterpriseLogic.TeamOverview?>(null) }
    LaunchedEffect(attempt) {
        val reply = try {
            DataClient.call("enterprise", org.json.JSONObject().put("op", "teams.overview"))
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (_: Exception) {
            org.json.JSONObject().put("state", "error").put("message", Msg.mobile_enterprise_err_unreachable)
        }
        result = EnterpriseLogic.teamOverview(reply)
    }
    val team = result
    if (team == null) {
        DText(Msg.viewer_loading, dfaint, 13)
        return
    }
    if (team.organization.isNotBlank()) DText(team.organization, dcs.onSurface, 15, bold = true)
    if (team.identity.isNotBlank()) DText(team.identity, dcs.onSurfaceVariant, 13)
    if (team.state == "offline") {
        val date = if (team.fetchedAt > 0) java.text.DateFormat.getDateTimeInstance().format(java.util.Date(team.fetchedAt)) else ""
        DText(listOf(Msg.android_offline_cap, date).filter { it.isNotBlank() }.joinToString(" · "), dfaint, 12)
    }
    if (team.message.isNotBlank()) DText(team.message, dcs.onSurfaceVariant, 13)
    else if (team.state !in setOf("ok", "offline")) {
        DText(if (team.state == "signed_out") Msg.gpui_acct_signed_out else Msg.android_hub_refused, dcs.error, 13)
    }
    var limit by remember(attempt) { mutableIntStateOf(12) }
    if (team.state == "ok" || team.members.isNotEmpty()) {
        DText(Msg.native_room_members + " · " + team.members.size, dfaint, 12)
        team.members.take(limit).forEach { (name, detail) ->
            Column {
                DText(name, dcs.onSurface, 14)
                if (detail.isNotEmpty()) DText(detail, dcs.onSurfaceVariant, 12)
            }
        }
        if (limit < team.members.size) DBtn(Msg.common_more, false, small = true) { limit += 12 }
    }
    DBtn(Msg.mobile_enterprise_refresh, false, modifier = Modifier.testTag("enterprise.team.refresh"), small = true) { attempt++ }
}
