package dev.backplane.mobile

import android.os.Bundle
import androidx.compose.ui.Modifier
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.statusBarsPadding
import kotlinx.coroutines.launch

// The launcher: the data/1 app (docs/PHONE-DATA.md). No engine; the hub sends plain data and these screens draw it.
class DataActivity : ComponentActivity() {
    private val paused = androidx.compose.runtime.mutableStateOf(false)

    private fun protectSnapshot(protectedMode: Boolean) {
        if (android.os.Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(!protectedMode)
        // Older releases lack a separate recents policy. On newer phones
        // allow the sanitized foreground to be streamed.
        val flag = android.view.WindowManager.LayoutParams.FLAG_SECURE
        if (protectedMode && (paused.value || android.os.Build.VERSION.SDK_INT < 33)) window.addFlags(flag)
        else window.clearFlags(flag)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Skip Android 12+ 250ms splash exit reveal animation so cached frame 0 is immediately visible and touchable.
        if (android.os.Build.VERSION.SDK_INT >= 31) splashScreen.setOnExitAnimationListener { it.remove() }
        enableEdgeToEdge()
        AppSettings.init(this)
        // the system's language (a change of it makes the activity anew): Automatic follows it (Tr.kt)
        Tr.system = resources.configuration.locales[0].language
        // a check without hands (debug builds): --es thread <id> --es vtab 3D opens that thread's viewer on that tab
        if (BuildConfig.DEBUG) DataClient.openViewerTab = intent?.getStringExtra("vtab")
        val initialPush = pushTargetOf(intent)
        if (!initialPush.isEmpty && initialPush.thread.isNotEmpty() && initialPush.account.isEmpty() && initialPush.room.isEmpty() && initialPush.settings.isEmpty()) {
            DataClient.openFromIntent = initialPush.thread
        }
        DataClient.init(this)
        intent?.data?.let { route(it) }
        handleShare(intent)
        // Defer non-rendering Binder IPC (notification channels), EnterpriseAuth KeyStore init, and WS connect until right after frame 0 is queued.
        val appCtx = applicationContext
        if (DataClient.link != null && intent?.data?.let { EnterpriseLogic.isCallbackUri(it.toString()) } != true) {
            window.decorView.post {
                DataClient.runPostFirstFrame()
                EnterpriseAuth.init(appCtx)
                Thread { DataClient.channels() }.start()
            }
        } else {
            DataClient.runPostFirstFrame()
            EnterpriseAuth.init(this)
            Thread { DataClient.channels() }.start()
        }
        // alerts are not asked for at start: AlertsBanner says why first, and its Allow alerts shows the system's question (Android 13+); after its Not now, a week later
        DataClient.alertsAsk = android.os.Build.VERSION.SDK_INT >= 33 && checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) != android.content.pm.PackageManager.PERMISSION_GRANTED && alertsDue(System.currentTimeMillis(), AppSettings.alertsLaterAt())
        // a check without a hub (debug builds): --es mdpreview /data/local/tmp/x.md [--ez stream true] draws that file as a message
        val preview = if (BuildConfig.DEBUG) intent?.getStringExtra("mdpreview") else null
        val stream = intent?.getBooleanExtra("stream", false) == true
        if (preview != null) { setContent { Theme(AppSettings.appearance) { MdPreview(java.io.File(preview).readText(), stream) } }; return }
        // a check without a hub (debug builds): --es onboard_preview <preset> [--es theme light|dark] [--es lang en|es|ja]
        val onboardPreview = if (BuildConfig.DEBUG) intent?.getStringExtra("onboard_preview") else null
        if (onboardPreview != null) {
            intent?.getStringExtra("lang")?.takeIf { it in setOf("en", "es", "ja") }?.let { AppSettings.putLang(it) }
            val forcedTheme = intent?.getStringExtra("theme")?.takeIf { it in setOf("light", "dark") } ?: AppSettings.appearance
            setContent { Theme(forcedTheme) { OnboardingScreen(onDemo = {}, previewPreset = onboardPreview) } }
            return
        }
        // a check without a hub (debug builds): --es plan_preview /data/local/tmp/x.json [--es theme light|dark]
        val planPreview = if (BuildConfig.DEBUG) intent?.getStringExtra("plan_preview") else null
        if (planPreview != null) {
            val forcedTheme = intent?.getStringExtra("theme")?.takeIf { it in setOf("light", "dark") } ?: AppSettings.appearance
            val raw = java.io.File(planPreview).readText()
            val root = org.json.JSONObject(raw)
            val obj = root.optJSONObject("result")?.optJSONObject("panel") ?: root.optJSONObject("panel") ?: root
            DataClient.setPreviewPlan(obj)
            setContent {
                Theme(forcedTheme) {
                    androidx.compose.foundation.layout.Box(
                        androidx.compose.ui.Modifier
                            .fillMaxSize()
                            .background(dcs.background)
                            .statusBarsPadding()
                            .navigationBarsPadding(),
                    ) {
                        PlanFloorplannerPanel("/proj/ecc83-pp.kicad_pro")
                    }
                }
            }
            return
        }
        if (!initialPush.isEmpty) DataClient.applyPushTarget(initialPush)
        setContent {
            val protectedMode = DataClient.streamer
            androidx.compose.runtime.SideEffect { protectSnapshot(protectedMode) }
            Theme(AppSettings.appearance) {
                androidx.compose.foundation.layout.Box(Modifier.fillMaxSize()) {
                    StreamerClipboardProvider { DataRoot() }
                    if (protectedMode && paused.value) {
                        androidx.compose.foundation.layout.Box(Modifier.fillMaxSize().background(dcs.background))
                    }
                }
            }
        }
    }
    override fun onNewIntent(intent: android.content.Intent) {
        super.onNewIntent(intent)
        if (BuildConfig.DEBUG) DataClient.openViewerTab = intent.getStringExtra("vtab")
        val push = pushTargetOf(intent)
        if (!push.isEmpty) DataClient.applyPushTarget(push)
        intent.data?.let { route(it) }
        handleShare(intent)
    }
    @Suppress("DEPRECATION")
    private fun handleShare(i: android.content.Intent?) {
        val action = i?.action ?: return
        val uris: List<android.net.Uri> = when (action) {
            android.content.Intent.ACTION_SEND -> listOfNotNull(i.getParcelableExtra(android.content.Intent.EXTRA_STREAM))
            android.content.Intent.ACTION_SEND_MULTIPLE -> i.getParcelableArrayListExtra<android.net.Uri>(android.content.Intent.EXTRA_STREAM).orEmpty()
            else -> return
        }
        if (uris.isEmpty()) return
        val appCtx = applicationContext
        val intentType = i.type
        Thread {
            val imgs = mutableListOf<ByteArray>()
            val vids = mutableListOf<android.net.Uri>()
            for (u in uris) {
                val isVid = VideoMedia.isVideoUri(appCtx, u) || VideoMedia.isVideoMime(intentType)
                if (isVid) {
                    VideoMedia.stageSharedVideo(appCtx, u)?.let { vids.add(it) }
                } else {
                    DataClient.prepared(appCtx, u)?.let { imgs.add(it) }
                }
            }
            if (imgs.isEmpty() && vids.isEmpty()) return@Thread
            runOnUiThread {
                DataClient.incomingImages.addAll(imgs)
                DataClient.incomingVideos.addAll(vids)
            }
        }.start()
    }
    private fun pushTargetOf(i: android.content.Intent?): PushTarget = PushTarget.fromFields(
        thread = i?.getStringExtra("thread"),
        ask = i?.getStringExtra("ask"),
        sub = i?.getStringExtra("sub"),
        room = i?.getStringExtra("room"),
        link = i?.getStringExtra("link"),
        url = i?.getStringExtra("url"),
        hub = i?.getStringExtra("hub"), botId = i?.getStringExtra("botId"),
    )
    // backplane://enterprise/callback finishes Enterprise sign-in; backplane://thread/<id>[?ask=&sub=] opens that thread/sub/approval, backplane://room/<id> opens that room/swarm, backplane://account/<id> that account's sign-in; any other link of this app's scheme asks before it pairs
    private fun route(u: android.net.Uri) {
        if (EnterpriseLogic.isCallbackUri(u.toString())) { EnterpriseAuth.handleCallback(u.toString()); return }
        if (u.scheme != BuildConfig.URL_SCHEME || u.host == "google") return
        if (u.host == "mcp-oauth") { kotlinx.coroutines.MainScope().launch { DataMcp.load() }; return }
        // debug builds only: bpgpui://unpair forgets the hub in this process (a test's fresh start without pm clear or force-stop: on the emulator,
        // every app process that draws and then dies leaves its rendering memory behind on the host; scripts/android-emu.sh fresh)
        if (BuildConfig.DEBUG && u.host == "unpair") { DataClient.unpair(); return }
        // (a thread of another machine, `desktop~t9` or a link id: the hub says which thread it is; this machine's own opens as it did)
        if (u.host == "thread") u.pathSegments.firstOrNull()?.let { tid ->
            if (tid.contains('~')) DataClient.openLink(u.toString(), "")
            else DataClient.applyPushTarget(PushTarget.parseUrl("backplane://" + u.toString().substringAfter("://")))
        }
        else if (u.host == "room") u.pathSegments.firstOrNull()?.let { DataClient.applyPushTarget(PushTarget.parseUrl("backplane://" + u.toString().substringAfter("://"))) }
        else if (u.host == "account") u.pathSegments.firstOrNull()?.let { DataClient.openAccount = it }
        else if (u.host == "settings") {
            val seg = u.pathSegments.firstOrNull()
            if (seg == "accounts") DataClient.openAccounts = true
            else if (!seg.isNullOrEmpty()) DataClient.openSettingsSection = seg
            else DataClient.openSettings = true
        }
        else DataClient.askLink = u.toString()
    }
    override fun onResume() {
        super.onResume()
        paused.value = false
        protectSnapshot(DataClient.streamer)
        DataClient.foreground = true; DataClient.foreground(); DataVoice.background(false)
    }
    override fun onPause() {
        paused.value = true
        protectSnapshot(DataClient.streamer)
        super.onPause()
        DataClient.background(); DataVoice.background(true)
    }
}
