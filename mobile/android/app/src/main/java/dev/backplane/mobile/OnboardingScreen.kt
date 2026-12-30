package dev.backplane.mobile

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Cloud
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * Full first-run onboarding flow on Android, 1:1 with iOS OnboardingView.swift and driven by OnboardingLogic:
 * Welcome -> Choice (equal-weight Enterprise vs Local) -> Enterprise Sign-In OR Local Setup -> Ready.
 */
@Composable
internal fun OnboardingScreen(
    repair: Boolean = DataClient.needsRepair,
    adding: Boolean = DataClient.adding,
    onDemo: (() -> Unit)? = null,
    onDone: () -> Unit = {},
    previewPreset: String? = null,
    trackShares: Boolean = false, // Only DataRoot hosts the download strip and provides LocalShares.
) {
    val ctx = LocalContext.current
    val cfg = LocalConfiguration.current
    val isLandscape = cfg.screenWidthDp > cfg.screenHeightDp

    val previewCfg = remember(previewPreset) {
        if (previewPreset.isNullOrEmpty()) null else buildPreviewPreset(previewPreset)
    }

    var state by remember(repair, adding, previewPreset) {
        mutableStateOf(
            previewCfg?.state ?: OnboardingLogic.initial(
                repair = repair,
                adding = adding,
                enterpriseSignedIn = EnterpriseAuth.signedIn,
                orgName = EnterpriseAuth.orgName.ifEmpty { EnterpriseAuth.orgSlug },
                email = EnterpriseAuth.email,
                policyState = EnterpriseAuth.policyState,
                seatTier = EnterpriseAuth.seatTier,
                pricingEnabled = EnterpriseAuth.pricingEnabled,
            ),
        )
    }

    val displayedHubs = previewCfg?.hubs ?: EnterpriseAuth.hubs
    var lastProvider by remember { mutableStateOf("google") }

    // Sync live EnterpriseAuth transitions into OnboardingLogic state (when not in preview mode).
    LaunchedEffect(
        EnterpriseAuth.signedIn,
        EnterpriseAuth.signingIn,
        EnterpriseAuth.error,
        EnterpriseAuth.policyState,
        EnterpriseAuth.seatTier,
        EnterpriseAuth.pricingEnabled,
        previewPreset,
    ) {
        if (previewCfg != null) return@LaunchedEffect
        if (EnterpriseAuth.signedIn && state.step == OnboardingLogic.Step.ENTERPRISE_SIGN_IN) {
            state = OnboardingLogic.reduce(
                state,
                OnboardingLogic.Action.EnterpriseSignedIn(
                    orgName = EnterpriseAuth.orgName.ifEmpty { EnterpriseAuth.orgSlug },
                    email = EnterpriseAuth.email,
                    policyState = EnterpriseAuth.policyState,
                    seatTier = EnterpriseAuth.seatTier,
                    pricingEnabled = EnterpriseAuth.pricingEnabled,
                ),
            )
            EnterpriseAuth.refreshHubs()
        } else if (!EnterpriseAuth.signedIn && state.step == OnboardingLogic.Step.READY && state.mode == OnboardingLogic.Mode.ENTERPRISE) {
            state = OnboardingLogic.reduce(state, OnboardingLogic.Action.EnterpriseSignedOut)
        } else if (EnterpriseAuth.signingIn && state.step == OnboardingLogic.Step.ENTERPRISE_SIGN_IN) {
            state = OnboardingLogic.reduce(state, OnboardingLogic.Action.EnterpriseWaiting)
        } else if (EnterpriseAuth.error.isNotEmpty() && state.step == OnboardingLogic.Step.ENTERPRISE_SIGN_IN) {
            state = if (OnboardingLogic.isExpiredError(EnterpriseAuth.error)) {
                OnboardingLogic.reduce(state, OnboardingLogic.Action.EnterpriseExpired)
            } else {
                OnboardingLogic.reduce(state, OnboardingLogic.Action.EnterpriseError(EnterpriseAuth.error))
            }
        }
    }

    // PairScanner.open is a snapshot. Read the live flag if Back beats the next frame.
    val scannerOpen = remember { mutableStateOf(false) }
    if (trackShares) key(repair, adding, previewPreset) {
        ShareOrigin { state.step to scannerOpen.value }
    }
    val scan = pairScanner(scannerOpen)
    val photo = rememberLauncherForActivityResult(ActivityResultContracts.GetContent()) { uri ->
        if (uri != null) {
            pairingFromImage(ctx, uri)?.let { DataClient.pair(it) }
                ?: run { DataClient.pairingError = Msg.native_pair_scanner_invalid }
        }
    }
    if (scan.open) {
        ScannerView(scan.close, scan.failed) {
            scan.close()
            DataClient.pair(it)
        }
        return
    }

    Column(
        Modifier
            .fillMaxSize()
            .background(dcs.background)
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding(),
    ) {
        if (state.step != OnboardingLogic.Step.WELCOME) {
            OnboardingTopBar(
                canGoBack = state.canGoBack,
                progress = state.stepProgress,
                onBack = {
                    if (EnterpriseAuth.signingIn) EnterpriseAuth.cancelSignIn()
                    EnterpriseAuth.clearError()
                    state = OnboardingLogic.reduce(state, OnboardingLogic.Action.Back)
                },
            )
        }

        if (state.step == OnboardingLogic.Step.WELCOME && !isLandscape) {
            Column(
                Modifier
                    .fillMaxSize()
                    .widthIn(max = 520.dp)
                    .padding(horizontal = 24.dp),
            ) {
                Spacer(Modifier.weight(1f))
                WelcomeHero()
                Spacer(Modifier.weight(1f))
                WelcomeActions(
                    onStart = { state = OnboardingLogic.reduce(state, OnboardingLogic.Action.Start) },
                    onDemo = if (!adding) onDemo else null,
                )
                Spacer(Modifier.height(16.dp))
            }
        } else {
            Box(
                Modifier
                    .fillMaxSize()
                    .verticalScroll(rememberScrollState()),
                contentAlignment = Alignment.TopCenter,
            ) {
                Column(
                    Modifier
                        .widthIn(max = if (isLandscape) 640.dp else 520.dp)
                        .fillMaxWidth()
                        .padding(
                            start = if (isLandscape) 28.dp else 24.dp,
                            end = if (isLandscape) 28.dp else 24.dp,
                            top = if (isLandscape) 12.dp else 20.dp,
                            bottom = if (isLandscape) 36.dp else 28.dp,
                        ),
                    verticalArrangement = Arrangement.spacedBy(if (isLandscape) 16.dp else 20.dp),
                ) {
                    when (state.step) {
                        OnboardingLogic.Step.WELCOME -> {
                            WelcomeHero()
                            WelcomeActions(
                                onStart = { state = OnboardingLogic.reduce(state, OnboardingLogic.Action.Start) },
                                onDemo = if (!adding) onDemo else null,
                            )
                        }
                        OnboardingLogic.Step.CHOICE -> ChoiceStep(
                            isLandscape = isLandscape,
                            onEnterprise = { state = OnboardingLogic.reduce(state, OnboardingLogic.Action.ChooseEnterprise) },
                            onLocal = { state = OnboardingLogic.reduce(state, OnboardingLogic.Action.ChooseLocal) },
                        )
                        OnboardingLogic.Step.ENTERPRISE_SIGN_IN -> EnterpriseSignInStep(
                            state = state,
                            lastProvider = lastProvider,
                            initialTokenShown = previewCfg?.tokenShown == true,
                            initialServerShown = previewCfg?.serverShown == true,
                            onCancelWait = {
                                EnterpriseAuth.cancelSignIn()
                                state = OnboardingLogic.reduce(state, OnboardingLogic.Action.EnterpriseCancelWait)
                            },
                            onStartBrowser = { url, org, provider ->
                                EnterpriseAuth.clearError()
                                lastProvider = if (provider.isEmpty()) "google" else provider
                                state = OnboardingLogic.reduce(state, OnboardingLogic.Action.EnterpriseWaiting)
                                if (org.isNotBlank()) EnterpriseAuth.startSso(ctx, url, org)
                                else EnterpriseAuth.startSocial(ctx, url, "", lastProvider)
                            },
                            onStartToken = { url, tok ->
                                EnterpriseAuth.clearError()
                                state = OnboardingLogic.reduce(state, OnboardingLogic.Action.EnterpriseWaiting)
                                EnterpriseAuth.signInWithToken(url, tok)
                            },
                        )
                        OnboardingLogic.Step.LOCAL_SETUP -> LocalSetupStep(
                            repair = repair,
                            adding = adding,
                            scan = scan,
                            onPickPhoto = { photo.launch("image/*") },
                            onCancelAdd = {
                                DataClient.adding = false
                                DataClient.pairingError = ""
                            },
                        )
                        OnboardingLogic.Step.READY -> ReadyStep(
                            state = state,
                            hubs = displayedHubs,
                            isLandscape = isLandscape,
                            isPreview = previewCfg != null,
                            onConnectHub = { hub ->
                                EnterpriseAuth.clearAutoConnect()
                                if (EnterpriseAuth.connectHub(hub)) onDone()
                            },
                            onWakeHub = { id -> EnterpriseAuth.wakeAndOpen(id) },
                            onCreateHub = { EnterpriseAuth.createHub() },
                            onRefreshHubs = { EnterpriseAuth.refreshHubs() },
                            onSwitchLocal = { state = OnboardingLogic.reduce(state, OnboardingLogic.Action.SwitchToLocal) },
                            onSignOut = {
                                EnterpriseAuth.signOut()
                                state = OnboardingLogic.reduce(state, OnboardingLogic.Action.EnterpriseSignedOut)
                            },
                            onOpenWorkspace = onDone,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun OnboardingTopBar(
    canGoBack: Boolean,
    progress: OnboardingLogic.StepProgress?,
    onBack: () -> Unit,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (canGoBack) {
            Row(
                Modifier
                    .clip(dShape)
                    .clickable(onClick = onBack)
                    .padding(vertical = 6.dp, horizontal = 4.dp)
                    .testTag("onboard.back"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Icon(
                    Icons.AutoMirrored.Filled.ArrowBack,
                    contentDescription = Msg.tour_back,
                    tint = dcs.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
                DText(Msg.tour_back, dcs.onSurfaceVariant, 14, lines = 1)
            }
        }
        Spacer(Modifier.weight(1f))
        if (progress != null) {
            Row(
                Modifier.testTag("onboard.progress"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                for (i in 1..progress.total) {
                    Box(
                        Modifier
                            .width(24.dp)
                            .height(3.5.dp)
                            .clip(RoundedCornerShape(2.dp))
                            .background(if (i <= progress.current) dcs.primary else dcs.outlineVariant),
                    )
                }
            }
        }
    }
}

@Composable
private fun WelcomeHero() {
    val light = MaterialTheme.colorScheme.background.luminance() > 0.5f
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Image(
            painter = painterResource(if (light) R.drawable.brand_light else R.drawable.brand_dark),
            contentDescription = null,
            modifier = Modifier.size(52.dp).clip(RoundedCornerShape(10.dp)),
            contentScale = ContentScale.Fit,
        )
        Text(
            Msg.onboard_welcome_title,
            color = dcs.onSurface,
            fontFamily = BpUi,
            fontSize = 28.sp,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.testTag("onboard.welcome.title"),
        )
        Text(
            Msg.onboard_welcome_subhead,
            color = dcs.onSurfaceVariant,
            fontFamily = BpUi,
            fontSize = 15.sp,
            lineHeight = 22.sp,
            modifier = Modifier.testTag("onboard.welcome.subhead"),
        )
    }
}

@Composable
private fun WelcomeActions(
    onStart: () -> Unit,
    onDemo: (() -> Unit)?,
) {
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        DBtn(Msg.onboard_welcome_cta, true, true, Modifier.fillMaxWidth().height(48.dp).testTag("onboard.welcome.cta"), onClick = onStart)
        if (onDemo != null) {
            DBtn(Msg.native_demo_try, false, true, Modifier.fillMaxWidth().height(46.dp).testTag("pair.demo"), onClick = onDemo)
        }
    }
}

@Composable
private fun ChoiceStep(
    isLandscape: Boolean,
    onEnterprise: () -> Unit,
    onLocal: () -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            Msg.onboard_choice_title,
            color = dcs.onSurface,
            fontFamily = BpUi,
            fontSize = 24.sp,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.testTag("onboard.choice.title"),
        )
        Text(
            Msg.onboard_choice_subhead,
            color = dcs.onSurfaceVariant,
            fontFamily = BpUi,
            fontSize = 14.sp,
            modifier = Modifier.testTag("onboard.choice.subhead"),
        )
    }

    if (isLandscape) {
        Row(Modifier.fillMaxWidth().height(IntrinsicSize.Max), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            ChoiceCard(
                icon = Icons.Outlined.Cloud,
                title = Msg.onboard_choice_enterprise_title,
                desc = Msg.onboard_choice_enterprise_desc,
                cta = Msg.onboard_choice_enterprise_cta,
                tag = "onboard.choice.enterprise",
                modifier = Modifier.weight(1f).fillMaxHeight(),
                onClick = onEnterprise,
            )
            ChoiceCard(
                icon = Icons.Outlined.Computer,
                title = Msg.onboard_choice_local_title,
                desc = Msg.onboard_choice_local_desc,
                cta = Msg.onboard_choice_local_cta,
                tag = "onboard.choice.local",
                modifier = Modifier.weight(1f).fillMaxHeight(),
                onClick = onLocal,
            )
        }
    } else {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            ChoiceCard(
                icon = Icons.Outlined.Cloud,
                title = Msg.onboard_choice_enterprise_title,
                desc = Msg.onboard_choice_enterprise_desc,
                cta = Msg.onboard_choice_enterprise_cta,
                tag = "onboard.choice.enterprise",
                modifier = Modifier.fillMaxWidth(),
                onClick = onEnterprise,
            )
            ChoiceCard(
                icon = Icons.Outlined.Computer,
                title = Msg.onboard_choice_local_title,
                desc = Msg.onboard_choice_local_desc,
                cta = Msg.onboard_choice_local_cta,
                tag = "onboard.choice.local",
                modifier = Modifier.fillMaxWidth(),
                onClick = onLocal,
            )
        }
    }
}

@Composable
private fun ChoiceCard(
    icon: ImageVector,
    title: String,
    desc: String,
    cta: String,
    tag: String,
    modifier: Modifier,
    onClick: () -> Unit,
) {
    Column(
        modifier
            .clip(dShapeCard)
            .background(dcs.surfaceVariant)
            .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
            .padding(16.dp)
            .testTag(tag),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(
                Modifier
                    .size(34.dp)
                    .clip(dShape)
                    .background(dcs.surfaceContainerHigh),
                contentAlignment = Alignment.Center,
            ) {
                Icon(icon, contentDescription = null, tint = dcs.primary, modifier = Modifier.size(18.dp))
            }
            Text(streamed(title), color = dcs.onSurface, fontFamily = BpUi, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        Text(streamed(desc), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 14.sp, lineHeight = 20.sp)
        Spacer(Modifier.weight(1f, fill = false))
        DBtn(cta, false, true, Modifier.fillMaxWidth().height(42.dp).testTag("$tag.cta"), onClick = onClick)
    }
}

private fun resolveEnterpriseBanner(raw: String): Pair<String, String> = when (raw) {
    "enterprise.policy.revoked" -> Msg.onboard_enterprise_policy_revoked_title to Msg.onboard_enterprise_policy_revoked_body
    "enterprise.policy.unverified" -> Msg.onboard_enterprise_policy_unverified_title to Msg.onboard_enterprise_policy_unverified_body
    "enterprise.policy.invalid" -> Msg.onboard_enterprise_policy_invalid_title to Msg.onboard_enterprise_policy_invalid_body
    "onboard.enterprise.error.unreachable" -> Msg.onboard_enterprise_error_unreachable_title to Msg.onboard_enterprise_error_unreachable
    "onboard.enterprise.error.expired" -> Msg.onboard_enterprise_error_expired to ""
    else -> if (OnboardingLogic.isUnreachableError(raw)) {
        Msg.onboard_enterprise_error_unreachable_title to Msg.onboard_enterprise_error_unreachable
    } else {
        Msg.onboard_enterprise_error_title to Tr.t(raw)
    }
}

@Composable
private fun EnterpriseSignInStep(
    lastProvider: String,
    state: OnboardingLogic.State,
    initialTokenShown: Boolean,
    initialServerShown: Boolean,
    onCancelWait: () -> Unit,
    onStartBrowser: (url: String, org: String, provider: String) -> Unit,
    onStartToken: (url: String, token: String) -> Unit,
) {
    var urlText by remember { mutableStateOf(EnterpriseAuth.baseUrl.ifEmpty { EnterpriseLogic.DEFAULT_URL }) }
    var orgText by remember { mutableStateOf(EnterpriseAuth.orgSlug) }
    var serverShown by remember(initialServerShown) { mutableStateOf(initialServerShown) }
    var tokenShown by remember(initialTokenShown) { mutableStateOf(initialTokenShown) }
    var tokenText by remember { mutableStateOf("") }
    var tokenFocused by remember { mutableStateOf(false) }

    LaunchedEffect(state.signInStatus) {
        val err = (state.signInStatus as? OnboardingLogic.SignInStatus.Error)?.message ?: return@LaunchedEffect
        if (err == "onboard.enterprise.error.unreachable" || OnboardingLogic.isUnreachableError(err)) {
            serverShown = true
        }
    }

    val isWaiting = state.signInStatus is OnboardingLogic.SignInStatus.Waiting
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            Msg.onboard_enterprise_title,
            color = dcs.onSurface,
            fontFamily = BpUi,
            fontSize = 24.sp,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.testTag("onboard.enterprise.title"),
        )
        if (!isWaiting) {
            Text(
                Msg.onboard_enterprise_subhead,
                color = dcs.onSurfaceVariant,
                fontFamily = BpUi,
                fontSize = 14.sp,
                modifier = Modifier.testTag("onboard.enterprise.subhead"),
            )
        }
    }

    if (isWaiting) {
        Column(
            Modifier
                .fillMaxWidth()
                .clip(dShapeCard)
                .background(dcs.surfaceVariant)
                .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
                .padding(16.dp)
                .testTag("onboard.enterprise.waiting"),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.5.dp, color = dcs.primary)
                Text(Msg.onboard_enterprise_waiting_title, color = dcs.onSurface, fontFamily = BpUi, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
            }
            Text(Msg.onboard_enterprise_waiting_desc, color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 14.sp, lineHeight = 20.sp)
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                DBtn(Msg.onboard_enterprise_waiting_open, false, true, Modifier.testTag("onboard.enterprise.open")) {
                    onStartBrowser(urlText, orgText, if (orgText.isBlank()) lastProvider else "")
                }
                DBtn(Msg.onboard_enterprise_waiting_cancel, false, true, Modifier.testTag("onboard.enterprise.cancel"), onClick = onCancelWait)
            }
        }
        return
    }

    when (val s = state.signInStatus) {
        is OnboardingLogic.SignInStatus.Error -> {
            val (title, detail) = resolveEnterpriseBanner(s.message)
            UnifiedErrorBanner(title = title, detail = detail)
        }
        OnboardingLogic.SignInStatus.Expired -> UnifiedErrorBanner(
            title = Msg.onboard_enterprise_error_expired,
            detail = "",
        )
        else -> {}
    }

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        DField(
            orgText,
            { orgText = it; EnterpriseAuth.clearError() },
            Msg.enterprise_org_optional,
            Modifier.testTag("enterprise.org"),
            single = true,
            keyboard = KeyboardOptions(imeAction = ImeAction.Done, autoCorrectEnabled = false),
            actions = KeyboardActions(onDone = {
                if (orgText.isNotBlank()) onStartBrowser(urlText, orgText, "")
            }),
            mono = false,
        )

        val urlReady = urlText.trim().isNotEmpty()
        if (orgText.trim().isEmpty()) {
            DBtn(Msg.onboard_enterprise_google, true, urlReady, Modifier.fillMaxWidth().height(48.dp).testTag("enterprise.google")) {
                onStartBrowser(urlText, "", "google")
            }
            DBtn(Msg.onboard_enterprise_github, false, urlReady, Modifier.fillMaxWidth().height(46.dp).testTag("enterprise.github")) {
                onStartBrowser(urlText, "", "github")
            }
        } else {
            DBtn(Msg.onboard_enterprise_browser, true, urlReady, Modifier.fillMaxWidth().height(48.dp).testTag("enterprise.sso")) {
                onStartBrowser(urlText, orgText, "")
            }
        }

        // Same quiet style for both secondary disclosures
        Row(horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.CenterVertically) {
            DText(
                if (tokenShown) Msg.onboard_enterprise_token_hide else Msg.onboard_enterprise_token_toggle,
                dcs.onSurfaceVariant,
                13,
                Modifier.clickable { tokenShown = !tokenShown }.padding(vertical = 4.dp).testTag("enterprise.token.toggle"),
                lines = 1,
            )
            DText(
                Msg.mobile_onboard_server_custom,
                dcs.onSurfaceVariant,
                13,
                Modifier.clickable { serverShown = !serverShown }.padding(vertical = 4.dp).testTag("enterprise.server.toggle"),
                lines = 1,
            )
        }

        if (serverShown) {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                DText(Msg.onboard_enterprise_server_label, dcs.onSurfaceVariant, 12, lines = 1)
                DField(
                    urlText,
                    { urlText = it; EnterpriseAuth.clearError() },
                    Msg.onboard_enterprise_server_label,
                    Modifier.testTag("enterprise.url"),
                    single = true,
                    keyboard = KeyboardOptions(imeAction = ImeAction.Next, keyboardType = KeyboardType.Uri, autoCorrectEnabled = false),
                    mono = true,
                )
            }
        }

        if (tokenShown) {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                DText(Msg.onboard_enterprise_token_label, dcs.onSurfaceVariant, 12, lines = 1)
                Box(
                    Modifier
                        .fillMaxWidth()
                        .clip(dShape)
                        .background(dview)
                        .border(BorderStroke(if (tokenFocused) 1.5.dp else 1.dp, if (tokenFocused) dcs.primary else dcs.outlineVariant), dShape)
                        .padding(horizontal = 12.dp, vertical = 12.dp),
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
                            if (tokenText.isNotBlank() && urlReady) onStartToken(urlText, tokenText)
                        }),
                        modifier = Modifier.fillMaxWidth().onFocusChanged { tokenFocused = it.isFocused }.testTag("enterprise.token.field"),
                    )
                }
                DBtn(Msg.onboard_enterprise_token_cta, false, tokenText.isNotBlank() && urlReady, Modifier.fillMaxWidth().height(44.dp).testTag("enterprise.token.go")) {
                    onStartToken(urlText, tokenText)
                }
            }
        }
    }
}

@Composable
private fun UnifiedErrorBanner(title: String, detail: String) {
    Column(
        Modifier
            .fillMaxWidth()
            .clip(dShape)
            .background(dcs.errorContainer)
            .border(BorderStroke(1.dp, dcs.error.copy(alpha = 0.6f)), dShape)
            .padding(12.dp)
            .testTag("onboard.enterprise.error"),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(Icons.Outlined.WarningAmber, contentDescription = null, tint = dcs.error, modifier = Modifier.size(16.dp))
            Text(streamed(title), color = dcs.error, fontFamily = BpUi, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
        }
        if (detail.isNotEmpty()) {
            Text(streamed(detail), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 13.sp, lineHeight = 18.sp)
        }
    }
}

@Composable
private fun LocalSetupStep(
    repair: Boolean,
    adding: Boolean,
    scan: PairScanner,
    onPickPhoto: () -> Unit,
    onCancelAdd: () -> Unit,
) {
    val clipboard = LocalClipboardManager.current
    var text by remember(DataClient.pairEpoch) { mutableStateOf("") }
    var address by remember(DataClient.pairEpoch) { mutableStateOf("") }
    var code by remember(DataClient.pairEpoch) { mutableStateOf("") }
    var showShortCode by remember { mutableStateOf(false) }
    val codeFocus = remember { FocusRequester() }

    val pairGo = { if (text.isNotBlank() && !DataClient.pairingBusy) DataClient.pair(text) }
    val codeGo = {
        if (address.isNotBlank() && code.isNotBlank() && !DataClient.pairingBusy) {
            val l = Pairing.codeLink(address.trim(), code)
            if (l == null) DataClient.pairingError = Msg.android_pair_code_bad else DataClient.pair(l)
        }
    }

    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            streamed(if (repair) Msg.android_pair_repair else Msg.mobile_onboard_local_title),
            color = dcs.onSurface,
            fontFamily = BpUi,
            fontSize = 24.sp,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.testTag("onboard.local.title"),
        )
        Text(
            streamed(if (repair) Msg.android_pair_revoked else Msg.mobile_onboard_local_subhead),
            color = dcs.onSurfaceVariant,
            fontFamily = BpUi,
            fontSize = 14.sp,
        )
    }

    DBtn(Msg.native_pair_scan, true, !DataClient.pairingBusy, Modifier.fillMaxWidth().height(48.dp).testTag("pair.scan"), onClick = scan.start)

    // Link field + inline Paste inside the bordered box (1:1 parity with iOS)
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 46.dp)
                .clip(dShape)
                .background(dcs.surfaceVariant)
                .border(BorderStroke(1.dp, dcs.outlineVariant), dShape)
                .padding(start = 12.dp, end = 6.dp, top = 5.dp, bottom = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                if (text.isEmpty()) {
                    Text("http://host:3787/pair#invite=…", color = dfaint, fontFamily = BpMono, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                BasicTextField(
                    value = text,
                    onValueChange = { text = it },
                    textStyle = TextStyle(color = dcs.onSurface, fontFamily = BpMono, fontSize = 13.sp),
                    cursorBrush = SolidColor(dcs.primary),
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done, keyboardType = KeyboardType.Uri, autoCorrectEnabled = false),
                    keyboardActions = KeyboardActions(onDone = { pairGo() }),
                    modifier = Modifier.fillMaxWidth().testTag("pair.field"),
                )
            }
            Box(
                Modifier
                    .clip(dShape)
                    .background(dcs.surfaceContainerHigh)
                    .clickable {
                        clipboard.getText()?.text?.trim()?.takeIf { it.isNotEmpty() }?.let { text = it }
                    }
                    .padding(horizontal = 10.dp, vertical = 7.dp)
                    .testTag("pair.paste"),
            ) {
                DText(Msg.android_paste, dcs.primary, 13, bold = true, lines = 1)
            }
        }
        if (DataClient.pairingError.isNotEmpty()) {
            Text(streamed(Tr.t(DataClient.pairingError)), color = dcs.error, fontFamily = BpUi, fontSize = 13.sp)
        }
        if (text.isNotBlank()) {
            DBtn(Msg.native_pair_connect, true, !DataClient.pairingBusy, Modifier.fillMaxWidth().testTag("pair.go"), onClick = pairGo)
        }
    }

    Row(horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.CenterVertically) {
        DText(
            Msg.ios_pair_code_type,
            dcs.onSurfaceVariant,
            14,
            Modifier.clickable { showShortCode = !showShortCode }.padding(vertical = 4.dp).testTag("pair.shortcode.toggle"),
            lines = 1,
        )
        if (adding && DataClient.link != null) {
            Spacer(Modifier.weight(1f))
            DBtn(Msg.common_cancel, false, true, Modifier.testTag("pair.cancel"), onClick = onCancelAdd, small = true)
        }
    }

    if (scan.note.isNotEmpty()) ScanNote(scan)

    if (showShortCode) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            DField(address, { address = it }, "host:port", Modifier.testTag("pair.address"), single = true, keyboard = KeyboardOptions(imeAction = ImeAction.Next), actions = KeyboardActions(onNext = { codeFocus.requestFocus() }), mono = true)
            DField(code, { code = it }, "ABCD-2345", Modifier.testTag("pair.code"), single = true, keyboard = KeyboardOptions(imeAction = ImeAction.Go), actions = KeyboardActions(onGo = { codeGo() }), focus = codeFocus, mono = true)
            DBtn(Msg.native_pair_connect, false, address.isNotBlank() && code.isNotBlank() && !DataClient.pairingBusy, Modifier.testTag("pair.code.go"), onClick = codeGo)
        }
    }
}

@Composable
private fun ReadyStep(
    state: OnboardingLogic.State,
    hubs: List<EnterpriseLogic.CloudHub>,
    isLandscape: Boolean,
    isPreview: Boolean,
    onConnectHub: (EnterpriseLogic.CloudHub) -> Unit,
    onWakeHub: (String) -> Unit,
    onCreateHub: () -> Unit,
    onRefreshHubs: () -> Unit,
    onSwitchLocal: () -> Unit,
    onSignOut: () -> Unit,
    onOpenWorkspace: () -> Unit,
) {
    if (state.mode == OnboardingLogic.Mode.ENTERPRISE) {
        val orgDisplay = state.orgName.ifEmpty { EnterpriseAuth.orgName.ifEmpty { EnterpriseAuth.orgSlug } }
        val emailDisplay = state.email.ifEmpty { EnterpriseAuth.email }
        val summary = OnboardingLogic.orgSummary(orgDisplay, hubs.isNotEmpty())
        val summaryText = when (summary.key) {
            "onboard.enterprise.configured.cloud" -> Msg.onboard_enterprise_configured_cloud(summary.org)
            "onboard.enterprise.configured.both" -> Msg.onboard_enterprise_configured_both(summary.org)
            else -> Msg.onboard_enterprise_configured_org(orgDisplay.ifEmpty { Msg.mobile_enterprise_title })
        }
        val pricingText = when (OnboardingLogic.pricingKey(state.seatTier, state.pricingEnabled)) {
            "onboard.enterprise.pricing.full" -> Msg.onboard_enterprise_pricing_full
            "onboard.enterprise.pricing.botonly" -> Msg.onboard_enterprise_pricing_botonly
            else -> null
        }
        val primaryHub = hubs.firstOrNull { it.canConnect }
        val rawErr = if (isPreview) "" else EnterpriseAuth.error
        val canCreate = isPreview || EnterpriseAuth.mayCreate
        val errText = when {
            rawErr.isNotEmpty() -> rawErr
            !isPreview && EnterpriseAuth.hubsLoaded && hubs.isEmpty() && !canCreate -> Msg.cloud_onboard_err_admin
            else -> ""
        }
        val progress = EnterpriseLogic.cloudProgress(
            signedIn = true,
            signingIn = false,
            hubsLoaded = isPreview || EnterpriseAuth.hubsLoaded,
            hubs = hubs,
            creating = !isPreview && EnterpriseAuth.creatingHub,
            waking = !isPreview && EnterpriseAuth.wakingIds.isNotEmpty(),
            pairing = !isPreview && EnterpriseAuth.autoConnectHubId != null && primaryHub?.id == EnterpriseAuth.autoConnectHubId,
            connected = false,
            error = rawErr,
            mayCreate = canCreate,
        )

        LaunchedEffect(hubs, EnterpriseAuth.autoConnectHubId, isPreview) {
            if (isPreview) return@LaunchedEffect
            val target = EnterpriseAuth.autoConnectHubId ?: return@LaunchedEffect
            val ready = hubs.firstOrNull { it.id == target && it.canConnect } ?: return@LaunchedEffect
            EnterpriseAuth.clearAutoConnect()
            onConnectHub(ready)
        }

        Text(
            Msg.onboard_ready_title,
            color = dcs.onSurface,
            fontFamily = BpUi,
            fontSize = 24.sp,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.testTag("onboard.ready.title"),
        )

        CloudProgressStepper(progress, errText, isLandscape)

        // Single org-configured summary card (no duplicate org name)
        Column(
            Modifier
                .fillMaxWidth()
                .clip(dShapeCard)
                .background(dcs.surfaceVariant)
                .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
                .padding(if (isLandscape) 11.dp else 14.dp)
                .testTag("onboard.ready.orgcard"),
            verticalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Outlined.CheckCircle, contentDescription = null, tint = dok, modifier = Modifier.padding(top = 2.dp).size(18.dp))
                Text(streamed(summaryText), color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, fontWeight = FontWeight.Medium, lineHeight = 20.sp)
            }
            if (emailDisplay.isNotEmpty()) {
                Text(
                    streamed(OnboardingLogic.middleTruncate(emailDisplay, 42)),
                    color = dcs.onSurfaceVariant,
                    fontFamily = BpMono,
                    fontSize = 12.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.testTag("onboard.ready.email"),
                )
            }
            if (pricingText != null) {
                Text(
                    streamed(pricingText),
                    color = dcs.onSurfaceVariant,
                    fontFamily = BpUi,
                    fontSize = 13.sp,
                    maxLines = 1,
                    modifier = Modifier.testTag("onboard.ready.pricing"),
                )
            }
        }

        // Single focal primary CTA driven by live Cloud Hub onboarding progress
        when (val act = progress.action) {
            is EnterpriseLogic.CloudProgressAction.OpenWorkspace -> {
                val target = hubs.firstOrNull { it.id == act.hubId } ?: primaryHub
                DBtn(
                    Msg.onboard_ready_cta,
                    true,
                    target != null,
                    Modifier.fillMaxWidth().height(48.dp).testTag("onboard.ready.cta"),
                ) {
                    target?.let(onConnectHub)
                }
            }
            is EnterpriseLogic.CloudProgressAction.WakeAndOpen -> {
                DBtn(
                    Msg.cloud_onboard_wake_open,
                    true,
                    true,
                    Modifier.fillMaxWidth().height(48.dp).testTag("onboard.ready.wakeopen"),
                ) {
                    onWakeHub(act.hubId)
                }
            }
            EnterpriseLogic.CloudProgressAction.CreateHub -> {
                DBtn(
                    Msg.cloud_onboard_create,
                    true,
                    true,
                    Modifier.fillMaxWidth().height(48.dp).testTag("onboard.ready.create"),
                    onClick = onCreateHub,
                )
            }
            EnterpriseLogic.CloudProgressAction.Retry -> {
                DBtn(
                    Msg.cloud_onboard_retry,
                    true,
                    true,
                    Modifier.fillMaxWidth().height(48.dp).testTag("onboard.ready.retry"),
                ) {
                    EnterpriseAuth.clearError()
                    val stopped = hubs.firstOrNull { it.canWake }
                    when {
                        hubs.isEmpty() -> onCreateHub()
                        stopped != null -> onWakeHub(stopped.id)
                        else -> onRefreshHubs()
                    }
                }
            }
            EnterpriseLogic.CloudProgressAction.None -> {
                val busyLabel = when (progress.phase) {
                    EnterpriseLogic.CloudPhase.CREATING -> Msg.cloud_onboard_creating
                    EnterpriseLogic.CloudPhase.BOOTING -> Msg.cloud_onboard_booting
                    EnterpriseLogic.CloudPhase.PAIRING -> Msg.cloud_onboard_pairing
                    else -> Msg.onboard_ready_cta
                }
                DBtn(
                    busyLabel,
                    true,
                    false,
                    Modifier.fillMaxWidth().height(48.dp).testTag("onboard.ready.cta"),
                ) {}
            }
        }

        // Cloud Hubs (primary hub marked with accent border + checkmark, no duplicate Connect button)
        Column(verticalArrangement = Arrangement.spacedBy(if (isLandscape) 8.dp else 10.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                DMono(Msg.mobile_enterprise_hubs.uppercase(), dfaint, 11, bold = true)
                Spacer(Modifier.weight(1f))
                if (!isPreview) {
                    DBtn(Msg.mobile_enterprise_refresh, false, !EnterpriseAuth.loadingHubs, Modifier.testTag("enterprise.refresh"), small = true, onClick = onRefreshHubs)
                }
            }
            if (hubs.isEmpty()) {
                DText(Msg.mobile_enterprise_hubs_none, dcs.onSurfaceVariant, 13, Modifier.testTag("enterprise.hubs.empty"))
            } else {
                hubs.forEach { hub ->
                    ReadyCloudHubRow(hub, isPrimaryTarget = hub.id == primaryHub?.id, isLandscape = isLandscape, onConnect = onConnectHub, onWake = onWakeHub)
                }
            }
        }

        // Reversible footer — both links use the exact same quiet secondary style
        Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            DText(
                Msg.mobile_onboard_switch_local,
                dcs.onSurfaceVariant,
                13,
                Modifier.clickable(onClick = onSwitchLocal).padding(vertical = 4.dp).testTag("onboard.switch.local"),
                lines = 1,
            )
            Spacer(Modifier.weight(1f))
            DText(
                Msg.mobile_enterprise_signout,
                dcs.onSurfaceVariant,
                13,
                Modifier.clickable(onClick = onSignOut).padding(vertical = 4.dp).testTag("onboard.enterprise.signout"),
                lines = 1,
            )
        }
    } else {
        Text(
            Msg.onboard_ready_title,
            color = dcs.onSurface,
            fontFamily = BpUi,
            fontSize = 24.sp,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.testTag("onboard.ready.title"),
        )

        if (state.localHubName.isNotEmpty()) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .clip(dShapeCard)
                    .background(dcs.surfaceVariant)
                    .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
                    .padding(14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Box(Modifier.size(8.dp).clip(CircleShape).background(dok))
                Text(streamed(state.localHubName), color = dcs.onSurface, fontFamily = BpMono, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                DMono(Msg.mobile_enterprise_hub_online, dok, 11)
            }
        }

        DBtn(Msg.onboard_ready_cta, true, true, Modifier.fillMaxWidth().height(48.dp).testTag("onboard.ready.cta"), onClick = onOpenWorkspace)
    }
}

@Composable
private fun CloudProgressStepper(
    progress: EnterpriseLogic.CloudProgress,
    error: String,
    isLandscape: Boolean,
) {
    Column(
        Modifier
            .fillMaxWidth()
            .clip(dShapeCard)
            .background(dcs.surfaceVariant)
            .border(BorderStroke(1.dp, if (progress.failed) dcs.error.copy(alpha = 0.6f) else dcs.outlineVariant), dShapeCard)
            .padding(if (isLandscape) 10.dp else 12.dp)
            .testTag("onboard.cloud.stepper"),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        EnterpriseLogic.CloudPhase.values().forEach { phase ->
            val done = phase in progress.completed
            val active = progress.phase == phase && !done
            val failed = active && progress.failed
            val label = when (phase) {
                EnterpriseLogic.CloudPhase.SIGNING_IN -> Msg.cloud_onboard_phase_signing_in
                EnterpriseLogic.CloudPhase.CREATING -> Msg.cloud_onboard_phase_creating
                EnterpriseLogic.CloudPhase.BOOTING -> Msg.cloud_onboard_phase_booting
                EnterpriseLogic.CloudPhase.PAIRING -> Msg.cloud_onboard_phase_pairing
                EnterpriseLogic.CloudPhase.READY -> Msg.cloud_onboard_phase_ready
            }
            val dotColor = when {
                done -> dok
                failed -> dcs.error
                active -> dcs.primary
                else -> dcs.outlineVariant
            }
            val textColor = when {
                failed -> dcs.error
                done || active -> dcs.onSurface
                else -> dfaint
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.testTag("onboard.cloud.phase.${phase.id}"),
            ) {
                Box(Modifier.size(8.dp).clip(CircleShape).background(dotColor))
                Text(
                    streamed(label),
                    color = textColor,
                    fontFamily = BpUi,
                    fontSize = 13.sp,
                    fontWeight = if (active) FontWeight.SemiBold else FontWeight.Normal,
                )
            }
        }
        if (error.isNotEmpty()) {
            DMono(Tr.t(error), dcs.error, 11, Modifier.testTag("onboard.cloud.error"))
        }
    }
}

@Composable
private fun ReadyCloudHubRow(
    hub: EnterpriseLogic.CloudHub,
    isPrimaryTarget: Boolean,
    isLandscape: Boolean,
    onConnect: (EnterpriseLogic.CloudHub) -> Unit,
    onWake: (String) -> Unit,
) {
    val online = hub.status == EnterpriseLogic.CloudHubStatus.ONLINE
    val statusText = when (hub.status) {
        EnterpriseLogic.CloudHubStatus.ONLINE -> Msg.mobile_enterprise_hub_online
        EnterpriseLogic.CloudHubStatus.STARTING -> Msg.mobile_enterprise_hub_starting
        EnterpriseLogic.CloudHubStatus.STOPPING -> Msg.mobile_enterprise_hub_stopping
        EnterpriseLogic.CloudHubStatus.STOPPED -> Msg.cloud_onboard_sleeping
    }
    Row(
        Modifier
            .fillMaxWidth()
            .clip(dShape)
            .background(dcs.surfaceVariant)
            .border(BorderStroke(1.dp, if (isPrimaryTarget) dcs.primary.copy(alpha = 0.6f) else dcs.outlineVariant), dShape)
            .padding(if (isLandscape) 10.dp else 12.dp)
            .testTag("enterprise.hub.${hub.id}"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(streamed(hub.label.ifEmpty { Msg.mobile_enterprise_cloud }), color = dcs.onSurface, fontFamily = BpMono, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Box(Modifier.size(7.dp).clip(CircleShape).background(if (online) dok else dfaint))
                DMono(statusText, if (online) dok else dcs.onSurfaceVariant, 11)
                if (hub.region.isNotEmpty()) DMono(hub.region, dfaint, 11)
            }
        }
        if (isPrimaryTarget) {
            Icon(Icons.Outlined.CheckCircle, contentDescription = null, tint = dcs.primary, modifier = Modifier.size(18.dp))
        } else if (hub.canConnect) {
            DBtn(Msg.mobile_enterprise_hub_connect, false, true, Modifier.testTag("enterprise.hub.connect.${hub.id}"), small = true) { onConnect(hub) }
        } else if (hub.canWake) {
            DBtn(Msg.mobile_enterprise_hub_wake, false, hub.id !in EnterpriseAuth.wakingIds, Modifier.testTag("enterprise.hub.wake.${hub.id}"), small = true) { onWake(hub.id) }
        }
    }
}

private data class PreviewConfig(
    val state: OnboardingLogic.State,
    val hubs: List<EnterpriseLogic.CloudHub>? = null,
    val tokenShown: Boolean = false,
    val serverShown: Boolean = false,
)

private fun buildPreviewPreset(name: String): PreviewConfig {
    val sampleHubs = listOf(
        EnterpriseLogic.CloudHub("00000000-0000-4000-8000-000000000001", "acme-lab-hub", "running", "connected", "us-west"),
        EnterpriseLogic.CloudHub("00000000-0000-4000-8000-000000000002", "pcb-build-node", "stopped", "", "eu-central"),
    )
    var st = OnboardingLogic.initial(repair = false, adding = false, enterpriseSignedIn = false)
    return when (name) {
        "welcome" -> PreviewConfig(st)
        "choice" -> PreviewConfig(OnboardingLogic.reduce(st, OnboardingLogic.Action.Start))
        "enterprise_idle" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            PreviewConfig(OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise))
        }
        "enterprise_token" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            PreviewConfig(OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise), tokenShown = true)
        }
        "enterprise_server" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            PreviewConfig(OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise), serverShown = true)
        }
        "enterprise_waiting" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise)
            PreviewConfig(OnboardingLogic.reduce(st, OnboardingLogic.Action.EnterpriseWaiting))
        }
        "enterprise_error" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise)
            PreviewConfig(OnboardingLogic.reduce(st, OnboardingLogic.Action.EnterpriseError("onboard.enterprise.error.unreachable")), serverShown = true)
        }
        "enterprise_expired" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise)
            PreviewConfig(OnboardingLogic.reduce(st, OnboardingLogic.Action.EnterpriseExpired))
        }
        "enterprise_policy_blocked" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise)
            st = OnboardingLogic.reduce(
                st,
                OnboardingLogic.Action.EnterpriseSignedIn(
                    orgName = "Acme Hardware",
                    email = "alex@acme.example",
                    policyState = "revoked",
                    seatTier = "enterprise_full",
                    pricingEnabled = false,
                ),
            )
            PreviewConfig(st)
        }
        "enterprise_policy_unverified" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise)
            st = OnboardingLogic.reduce(
                st,
                OnboardingLogic.Action.EnterpriseSignedIn(
                    orgName = "Acme Hardware",
                    email = "alex@acme.example",
                    policyState = "unverified",
                    seatTier = "enterprise_full",
                    pricingEnabled = false,
                ),
            )
            PreviewConfig(st)
        }
        "local_setup" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            PreviewConfig(OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseLocal))
        }
        "local_ready" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseLocal)
            PreviewConfig(OnboardingLogic.reduce(st, OnboardingLogic.Action.LocalPaired("bench-workstation.local")))
        }
        "enterprise_ready" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise)
            PreviewConfig(
                OnboardingLogic.reduce(
                    st,
                    OnboardingLogic.Action.EnterpriseSignedIn(
                        orgName = "Acme Hardware",
                        email = "alex@acme.example",
                        policyState = "active",
                        seatTier = "enterprise_full",
                        pricingEnabled = true,
                    ),
                ),
                hubs = sampleHubs,
            )
        }
        "enterprise_ready_botonly" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise)
            PreviewConfig(
                OnboardingLogic.reduce(
                    st,
                    OnboardingLogic.Action.EnterpriseSignedIn(
                        orgName = "Acme Hardware",
                        email = "sam@acme.example",
                        policyState = "active",
                        seatTier = "bot_only",
                        pricingEnabled = true,
                    ),
                ),
                hubs = sampleHubs,
            )
        }
        "enterprise_ready_long" -> {
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
            st = OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise)
            PreviewConfig(
                OnboardingLogic.reduce(
                    st,
                    OnboardingLogic.Action.EnterpriseSignedIn(
                        orgName = "Northwestern Precision Avionics & Embedded Systems Corp",
                        email = "alexandra.k.engineering-lead@northwestern-precision-avionics.example.com",
                        policyState = "active",
                        seatTier = "bot_only",
                        pricingEnabled = true,
                    ),
                ),
                hubs = sampleHubs,
            )
        }
        else -> PreviewConfig(st)
    }
}
