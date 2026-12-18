package dev.backplane.mobile

import android.app.BroadcastOptions
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.work.*
import java.util.UUID

private const val DISTRIBUTOR = "org.unifiedpush.android.distributor."
private const val CONNECTOR = "org.unifiedpush.android.connector."

// The distributor transports only a wake signal. Notification data and decisions
// always come from the paired hub through authenticated data/1.
class UnifiedPushReceiver : BroadcastReceiver() {
    companion object {
        private fun prefs(c: Context) = c.getSharedPreferences("phone-push", Context.MODE_PRIVATE)

        fun endpoint(value: String?): String? = value?.takeIf {
            it.length <= 2048 && runCatching {
                val uri = java.net.URI(it)
                uri.scheme == "https" && uri.host != null && uri.userInfo == null &&
                    uri.fragment == null && uri.rawPath.length > 1
            }.getOrDefault(false)
        }

        @Suppress("DEPRECATION")
        fun register(c: Context) {
            val p = prefs(c)
            val packages = c.packageManager.queryBroadcastReceivers(Intent(DISTRIBUTOR + "REGISTER"), 0)
                .map { it.activityInfo.packageName }.distinct()
            val pkg = packages.singleOrNull() ?: return
            val token = if (pkg == p.getString("distributor", null)) p.getString("connection", null) else null
            val id = token ?: UUID.randomUUID().toString()
            p.edit().putString("distributor", pkg).putString("connection", id).apply()
            val request = Intent(DISTRIBUTOR + "REGISTER").setPackage(pkg).putExtra("token", id)
                .putExtra("application", c.packageName).putExtra("features", arrayOf("unifiedpush.byte_message"))
            if (Build.VERSION.SDK_INT >= 34) {
                c.sendBroadcast(request, null, BroadcastOptions.makeBasic().setShareIdentityEnabled(true).toBundle())
            } else {
                val pi = PendingIntent.getBroadcast(c, 0, Intent().setPackage("org.unifiedpush.dummy_app"), PendingIntent.FLAG_IMMUTABLE)
                c.sendBroadcast(request.putExtra("pi", pi))
            }
        }
    }

    override fun onReceive(context: Context, intent: Intent) {
        val p = prefs(context)
        val token = p.getString("connection", null) ?: return
        if (intent.getStringExtra("token") != token) return
        val pkg = p.getString("distributor", null) ?: return
        when (intent.action) {
            CONNECTOR + "NEW_ENDPOINT" -> {
                val url = endpoint(intent.getStringExtra("endpoint")) ?: return
                p.edit().putString("endpoint", url).apply()
            }
            CONNECTOR + "MESSAGE" -> if (!p.contains("endpoint")) return
            CONNECTOR + "UNREGISTERED", CONNECTOR + "REGISTRATION_FAILED" -> {
                val old = p.getString("endpoint", null)
                p.edit().remove("connection").remove("endpoint").putString("retire", old).apply()
            }
            else -> return
        }
        intent.getStringExtra("id")?.let {
            context.sendBroadcast(Intent(DISTRIBUTOR + "MESSAGE_ACK").setPackage(pkg)
                .putExtra("token", token).putExtra("id", it))
        }
        WorkManager.getInstance(context).enqueueUniqueWork("up-wake", ExistingWorkPolicy.APPEND_OR_REPLACE,
            OneTimeWorkRequestBuilder<PendingPush>()
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                .apply { if (Build.VERSION.SDK_INT >= 31) setExpedited(OutOfQuotaPolicy.RUN_AS_NON_EXPEDITED_WORK_REQUEST) }.build())
    }
}

class PushBinding : android.app.Service() {
    override fun onBind(intent: Intent) = android.os.Binder()
}
