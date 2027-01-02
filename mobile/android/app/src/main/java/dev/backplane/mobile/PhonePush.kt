package dev.backplane.mobile

import android.content.Context
import androidx.work.*
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import okhttp3.*
import org.json.JSONObject
import java.util.concurrent.TimeUnit
import java.util.concurrent.CountDownLatch
import java.util.UUID

object PhonePush {
    fun tag(hub: String) = "push:$hub"
    private fun seen(hub: String) = "seen:$hub"
    /** [front]: the app is on screen. A question never pops up over it: it waits in its thread, and quietly in the shade. */
    fun channel(o: JSONObject, sound: Boolean, front: Boolean = false) = when {
        !sound -> NotifySound.SILENT_CHANNEL_ID
        front && (o.optString("kind") == "needs_you" || target(o).ask.isNotEmpty()) -> NotifySound.SILENT_CHANNEL_ID
        o.optString("kind") == "needs_you" || target(o).ask.isNotEmpty() -> "approval"
        else -> NotifySound.CHANNEL_ID
    }
    fun target(o: JSONObject) = PushTarget.fromFields(
        thread = o.optString("thread").ifEmpty { o.optString("threadId") },
        ask = o.optString("ask").ifEmpty { o.optString("approvalId") },
        sub = o.optString("subKey"), room = o.optString("room"),
        url = o.optString("url"), link = o.optString("link"), hub = o.optString("hub"), botId = o.optString("botId")
    )
    fun channels(app: Context) {
        val nm = app.getSystemService(Context.NOTIFICATION_SERVICE) as android.app.NotificationManager
        val alerts = android.app.NotificationChannel(NotifySound.CHANNEL_ID, "Completions", android.app.NotificationManager.IMPORTANCE_DEFAULT).apply {
            description = "Finished turns, bot messages and reminders"
            setSound(NotifySound.soundUri(app), NotifySound.audioAttributes())
        }
        val silent = android.app.NotificationChannel(NotifySound.SILENT_CHANNEL_ID, "Silent and ongoing", android.app.NotificationManager.IMPORTANCE_LOW).apply {
            description = "Agent progress and updates without sound"
            setSound(null, null)
        }
        nm.createNotificationChannel(android.app.NotificationChannel("approval", "Approvals", android.app.NotificationManager.IMPORTANCE_HIGH).apply {
            description = "Questions and decisions waiting for your review"
        })
        nm.createNotificationChannel(alerts)
        nm.createNotificationChannel(silent)
        if (nm.getNotificationChannel("data-alerts-silent") != null) nm.deleteNotificationChannel("data-alerts-silent")
    }
    /** Both reconnect and worker deliveries go through show(), which deduplicates per hub. */
    fun replay(result: JSONObject, deliver: (JSONObject) -> Unit) {
        val rows = result.optJSONArray("pending") ?: return
        for (i in 0 until rows.length()) {
            val row = rows.optJSONObject(i) ?: continue
            if (row.optString("key").isNotBlank()) deliver(row)
        }
    }

    @Synchronized fun show(app: Context, hub: String, o: JSONObject, remoteStreamer: Boolean = false) {
        val key = o.optString("key")
        val nm = app.getSystemService(Context.NOTIFICATION_SERVICE) as android.app.NotificationManager
        cleared(o)?.let { keys ->
            for (k in keys) {
                mark(app, hub, k)
                nm.cancel(tag(hub), k.hashCode())
            }
            // Mark all as read: everything this hub put here goes, the keys the push had no room for too
            if (o.optBoolean("all")) nm.activeNotifications.filter { it.tag == tag(hub) }.forEach { nm.cancel(it.tag, it.id) }
            return
        }
        if (!nm.areNotificationsEnabled() || !mark(app, hub, key)) return
        val soundOn = o.optBoolean("sound", true)
        if (!AppSettings.alertsOn() && !o.optBoolean("through")) return
        val target = target(o); val tid = target.thread; val ask = target.ask
        // data/1 reserves "sub" for the numeric subscription id.
        val sub = o.optString("subKey").ifEmpty { (o.opt("sub") as? String).orEmpty() }; val room = o.optString("room"); val url = o.optString("url")
        channels(app)
        // a notice of the hub's own (kind import) has no thread: its tap opens the lists
        val intent = android.content.Intent(app, DataActivity::class.java).apply {
            action = "dev.backplane.push.$hub.$key"
            if (target.botId.isNotEmpty()) putExtra("botId", target.botId)
            if (tid.isNotEmpty()) putExtra("thread", tid)
            if (ask.isNotEmpty()) putExtra("ask", ask)
            if (sub.isNotEmpty()) putExtra("sub", sub)
            if (room.isNotEmpty()) putExtra("room", room)
            if (url.isNotEmpty()) putExtra("url", url)
            putExtra("link", o.optString("link"))
            putExtra("hub", hub.ifEmpty { o.optString("hub") })
        }.addFlags(android.content.Intent.FLAG_ACTIVITY_SINGLE_TOP or android.content.Intent.FLAG_ACTIVITY_CLEAR_TOP)
        val open = android.app.PendingIntent.getActivity(app, key.hashCode(), intent, android.app.PendingIntent.FLAG_IMMUTABLE or android.app.PendingIntent.FLAG_UPDATE_CURRENT)
        val channelId = channel(o, soundOn, DataClient.foreground)
        // FCM and catch-up may start before DataClient, or deliver an older frame after a toggle.
        val saved = app.getSharedPreferences("data", Context.MODE_PRIVATE).getString("privacy.streamer", null)
        val hidden = remoteStreamer || saved != null && runCatching {
            val choices = JSONObject(saved)
            choices.keys().asSequence().any { choices.optJSONObject(it)?.optBoolean("on") == true }
        }.getOrDefault(true)
        val title = if (hidden) "Backplane" else o.optString("title").ifEmpty { "Backplane" }
        val quick = if (hidden) "" else o.optString("quick", "")
        val body = if (hidden) "•••" else quick.ifEmpty { Tr.t(o.optString("body")) }
        val review = ask.isNotEmpty()
        val actionContext = app
        val n = android.app.Notification.Builder(app, channelId)
            .setSmallIcon(R.drawable.ic_stat)
            .setColor(when {
                review -> 0xffb55d00.toInt()
                o.optString("kind") == "done" -> 0xff147549.toInt()
                else -> 0xff2475c8.toInt()
            })
            .setVisibility(android.app.Notification.VISIBILITY_PRIVATE)
            .setContentTitle(if (review) body.ifEmpty { title } else title)
            .setContentText(if (review) title else body)
            .setStyle(android.app.Notification.BigTextStyle().setBigContentTitle(title).bigText(body))
            .setNumber(o.optInt("badge")).setContentIntent(open).setAutoCancel(true)
            .apply {
                if (tid.isNotEmpty()) setGroup("$hub:$tid")
                if (review) {
                    setSubText(Msg.viewer_review)
                    if (android.os.Build.VERSION.SDK_INT >= 31 && quick.isNotEmpty()) {
                        for ((value, label) in listOf("accept" to Msg.approval_allow, "decline" to Msg.approval_deny)) {
                            val route = android.content.Intent(actionContext, ApprovalAction::class.java)
                                .setAction("dev.backplane.approval.$hub.$key.$value")
                                .putExtra("hub",hub).putExtra("key",key).putExtra("thread",tid)
                                .putExtra("ask",ask).putExtra("quick",quick).putExtra("answer",value)
                            val tap = android.app.PendingIntent.getBroadcast(actionContext, 0, route,
                                android.app.PendingIntent.FLAG_IMMUTABLE or android.app.PendingIntent.FLAG_UPDATE_CURRENT)
                            addAction(android.app.Notification.Action.Builder(null as android.graphics.drawable.Icon?, label, tap)
                                .setAuthenticationRequired(true).build())
                        }
                    }
                    addAction(android.app.Notification.Action.Builder(null as android.graphics.drawable.Icon?, Msg.viewer_review, open).build())
                } else if (o.optString("kind") == "done") setSubText(Tr.t("Finished"))
            }.build()
        nm.notify(tag(hub), key.hashCode(), n)
    }
    private fun prefs(c: Context) = c.getSharedPreferences("phone-push", Context.MODE_PRIVATE)
    fun remember(set: Set<String>, key: String): Set<String>? =
        if (key.isBlank() || key in set) null else (set.toList().takeLast(511) + key).toSet()
    fun cleared(o: JSONObject): List<String>? = o.optJSONArray("clear")?.let { a ->
        (0 until a.length()).map { a.optString(it) }.filter { it.isNotBlank() }
    }
    @Synchronized fun mark(app: Context, hub: String, key: String): Boolean {
        if (key.isBlank()) return false
        val p = prefs(app)
        val set = p.getStringSet(seen(hub), emptySet()).orEmpty()
        val updated = remember(set, key) ?: return false
        p.edit().putStringSet(seen(hub), updated).apply()
        return true
    }
    fun links(c: Context): List<String> {
        val p = c.getSharedPreferences("data", Context.MODE_PRIVATE)
        return HubList.decode(p.getString("links", null), p.getString("link", null))
    }
    @Synchronized fun register(c: Context): JSONObject? {
        val p = prefs(c)
        val token = p.getString("token", null) ?: p.getString("endpoint", null) ?: return null
        val id = p.getString("installation", null) ?: UUID.randomUUID().toString().also {
            p.edit().putString("installation", it).apply()
        }
        return JSONObject().put("token", token).put("installation", id).put("platform", "android")
            .put("bundle", c.packageName).put("kind", "alert").put("name", android.os.Build.MODEL)
    }
    private val connected get() = Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build()
    fun schedule(c: Context) {
        WorkManager.getInstance(c).enqueueUniquePeriodicWork("phone-push", ExistingPeriodicWorkPolicy.KEEP,
            PeriodicWorkRequestBuilder<PendingPush>(15, TimeUnit.MINUTES).setConstraints(connected).build())
        if (FirebaseApp.getApps(c).isNotEmpty()) {
            FirebaseMessaging.getInstance().token.addOnSuccessListener { token(c, it) }
        } else UnifiedPushReceiver.register(c)
    }
    fun token(c: Context, value: String) {
        if (prefs(c).getString("token", null) == value) return
        prefs(c).edit().putString("token", value).apply()
        WorkManager.getInstance(c).enqueueUniqueWork("phone-token", ExistingWorkPolicy.REPLACE,
            OneTimeWorkRequestBuilder<PendingPush>().setConstraints(connected).build())
    }
}

class PhoneMessaging : FirebaseMessagingService() {
    override fun onNewToken(token: String) = PhonePush.token(this, token)
    override fun onMessageReceived(message: RemoteMessage) {
        val o = runCatching { JSONObject(message.data["payload"] ?: return) }.getOrNull() ?: return
        val hub = o.optString("hubKey")
        if (PhonePush.links(this).none { Pairing.key(it) == hub }) return
        AppSettings.init(this)
        PhonePush.show(this, hub, o)
    }
}

// WorkManager owns the wake lock. A bounded data/1 exchange needs no UI or long-lived service.
class PendingPush(private val app: Context, params: WorkerParameters) : Worker(app, params) {
    override fun doWork(): Result {
        AppSettings.init(app)
        val http = OkHttpClient.Builder().connectTimeout(6, TimeUnit.SECONDS).readTimeout(10, TimeUnit.SECONDS).build()
        try {
            return sync(http)
        } finally {
            http.connectionPool.evictAll()
            http.dispatcher.executorService.shutdown()
        }
    }
    private fun sync(http: OkHttpClient): Result {
        var missed = false
        for (link in PhonePush.links(app)) {
            if (isStopped) break
            if (!runCatching { fetch(http, link) }.getOrDefault(false)) missed = true
        }
        return if (missed && runAttemptCount < 2) Result.retry() else Result.success()
    }
    private fun fetch(http: OkHttpClient, link: String): Boolean {
        val base = Pairing.socket(link) ?: return true
        val hub = Pairing.key(link) ?: return true
        val request = Request.Builder().url(base + (if ('?' in base) "&" else "?") + "data=1&enc=json")
        Pairing.token(link)?.let { request.header("Authorization", "Bearer $it") }
        val latch = CountDownLatch(1)
        var remoteStreamer = false
        var ok = false
        val socket = http.newWebSocket(request.build(), object : WebSocketListener() {
            override fun onMessage(webSocket: WebSocket, text: String) {
                val o = runCatching { JSONObject(text) }.getOrNull() ?: return
                when (o.optString("t")) {
                    "streamer" -> remoteStreamer = o.optBoolean("on")
                    "hello" -> {
                        remoteStreamer = o.optBoolean("streamer")
                        app.getSharedPreferences("phone-push", Context.MODE_PRIVATE).getString("retire", null)?.let {
                            webSocket.send(JSONObject().put("id", 3).put("m", "device.drop").put("p", JSONObject().put("token", it)).toString())
                        }
                        PhonePush.register(app)?.let {
                            webSocket.send(JSONObject().put("id", 1).put("m", "device.register").put("p", it.put("hubKey", hub)).toString())
                        }
                        webSocket.send("""{"id":2,"m":"push.state","p":{"pending":true}}""")
                    }
                    "reply" -> if (o.optInt("id") == 2) {
                        ok = o.optBoolean("ok")
                        val result = o.optJSONObject("result")
                        result?.optJSONArray("keys")?.let { keys ->
                            val active = (0 until keys.length()).map { keys.optString(it).hashCode() }.toSet()
                            val nm = app.getSystemService(android.app.NotificationManager::class.java)
                            nm.activeNotifications.filter { it.tag == PhonePush.tag(hub) && it.id !in active }.forEach { nm.cancel(it.tag, it.id) }
                        }
                        if (result != null) PhonePush.replay(result) { PhonePush.show(app, hub, it, remoteStreamer) }
                        latch.countDown()
                    }
                }
            }
            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) = latch.countDown()
        })
        return try { latch.await(12, TimeUnit.SECONDS) && ok } finally { socket.cancel() }
    }
}

// Only explicit, immutable system notification actions can reach this receiver.
// Never queue a decision for later or remove the notification before hub acknowledgement.
class ApprovalAction : android.content.BroadcastReceiver() {
    override fun onReceive(context: Context, intent: android.content.Intent) {
        val hub = intent.getStringExtra("hub") ?: return
        val link = PhonePush.links(context).firstOrNull { Pairing.key(it) == hub } ?: return
        val base = Pairing.socket(link) ?: return
        val key = intent.getStringExtra("key") ?: return
        val params = JSONObject()
        for (field in listOf("quick", "ask", "thread", "answer")) {
            params.put(field, intent.getStringExtra(field)?.takeIf { it.isNotEmpty() } ?: return)
        }
        val request = Request.Builder().url(base + (if ('?' in base) "&" else "?") + "data=1&enc=json")
        Pairing.token(link)?.let { request.header("Authorization", "Bearer $it") }
        val done = goAsync()
        val app = context.applicationContext
        Thread {
            try {
                val latch = CountDownLatch(1)
                val socket = OkHttpClient().newWebSocket(request.build(), object : WebSocketListener() {
                    override fun onMessage(webSocket: WebSocket, text: String) {
                        val data = runCatching { JSONObject(text) }.getOrNull() ?: return
                        if (data.optString("t") == "hello") {
                            webSocket.send(JSONObject().put("id", 1).put("m", "ask.answer").put("p", params).toString())
                        } else if (data.optString("t") == "reply" && data.optInt("id") == 1) {
                            if (data.optBoolean("ok")) {
                                val nm = app.getSystemService(Context.NOTIFICATION_SERVICE) as android.app.NotificationManager
                                nm.cancel(PhonePush.tag(hub), key.hashCode())
                            }
                            latch.countDown()
                        }
                    }
                    override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) = latch.countDown()
                })
                try { latch.await(7, TimeUnit.SECONDS) } finally { socket.cancel() }
            } finally { done.finish() }
        }.start()
    }
}
