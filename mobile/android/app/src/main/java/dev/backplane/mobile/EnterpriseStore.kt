package dev.backplane.mobile

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import org.json.JSONObject
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

// Android Keystore (AES-256-GCM) storage for Backplane Enterprise bearer tokens and transient PKCE verifiers.
// Tokens are never logged or kept in plaintext SharedPreferences.
object EnterpriseStore {
    private const val PREFS = "enterprise"
    private const val KEY_ALIAS = "dev.backplane.mobile.enterprise.v1"
    private const val ANDROID_KEYSTORE = "AndroidKeyStore"
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val GCM_IV_BYTES = 12
    private const val GCM_TAG_BITS = 128

    private const val KEY_TOKEN_ENC = "token.enc"
    private const val KEY_URL = "url"
    private const val KEY_ORG_SLUG = "org.slug"
    private const val KEY_ORG_NAME = "org.name"
    private const val KEY_EMAIL = "email"
    private const val KEY_DISPLAY_NAME = "display.name"
    private const val KEY_EXPIRES_AT = "expires.at"
    private const val KEY_POLICY_STATE = "policy.state"
    private const val KEY_SEAT_TIER = "seat.tier"
    private const val KEY_PRICING_ENABLED = "pricing.enabled"
    private const val KEY_USER_ID = "user.id"
    private const val KEY_MAY_CREATE = "may.create"
    private const val KEY_VM_NAMES = "vm.names"

    private const val KEY_PENDING_URL = "pending.url"
    private const val KEY_PENDING_ORG = "pending.org"
    private const val KEY_PENDING_VERIFIER_ENC = "pending.verifier.enc"
    private const val KEY_PENDING_AT = "pending.at"

    private var app: Context? = null
    private val prefs get() = app!!.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    data class PendingSignIn(val url: String, val orgSlug: String, val verifier: String, val atMs: Long)
    data class StoredAccount(
        val url: String,
        val orgSlug: String,
        val orgName: String,
        val email: String,
        val displayName: String,
        val expiresAt: String,
        val policyState: String = "",
        val seatTier: String = "",
        val pricingEnabled: Boolean = false,
        val userId: String = "",
        val mayCreate: Boolean = false,
    )

    fun init(ctx: Context) {
        if (app != null) return
        app = ctx.applicationContext
    }

    private fun getOrCreateKey(): SecretKey? = runCatching {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        (ks.getKey(KEY_ALIAS, null) as? SecretKey) ?: run {
            val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
            val spec = KeyGenParameterSpec.Builder(
                KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build()
            gen.init(spec)
            gen.generateKey()
        }
    }.getOrNull()

    private fun encrypt(plain: String): String? = runCatching {
        val key = getOrCreateKey() ?: return null
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key)
        val iv = cipher.iv
        val ct = cipher.doFinal(plain.toByteArray(Charsets.UTF_8))
        val out = ByteArray(iv.size + ct.size)
        System.arraycopy(iv, 0, out, 0, iv.size)
        System.arraycopy(ct, 0, out, iv.size, ct.size)
        Base64.encodeToString(out, Base64.NO_WRAP)
    }.getOrNull()

    private fun decrypt(encoded: String): String? = runCatching {
        val raw = Base64.decode(encoded, Base64.NO_WRAP)
        if (raw.size <= GCM_IV_BYTES) return null
        val key = getOrCreateKey() ?: return null
        val cipher = Cipher.getInstance(TRANSFORMATION)
        val spec = GCMParameterSpec(GCM_TAG_BITS, raw, 0, GCM_IV_BYTES)
        cipher.init(Cipher.DECRYPT_MODE, key, spec)
        val plain = cipher.doFinal(raw, GCM_IV_BYTES, raw.size - GCM_IV_BYTES)
        String(plain, Charsets.UTF_8)
    }.getOrNull()

    fun saveToken(token: String): Boolean {
        val ctx = app ?: return false
        val clean = token.trim()
        if (clean.isEmpty()) return false
        val enc = encrypt(clean) ?: return false
        return ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(KEY_TOKEN_ENC, enc).commit()
    }

    fun loadToken(): String? {
        if (app == null) return null
        val enc = prefs.getString(KEY_TOKEN_ENC, null) ?: return null
        return decrypt(enc)?.takeIf { it.isNotEmpty() }
    }

    fun saveAccount(
        url: String,
        orgSlug: String,
        orgName: String,
        email: String,
        displayName: String,
        expiresAt: String = "",
        policyState: String = "",
        seatTier: String = "",
        pricingEnabled: Boolean = false,
        userId: String = "",
        mayCreate: Boolean = false,
    ) {
        if (app == null) return
        prefs.edit()
            .putString(KEY_URL, url)
            .putString(KEY_ORG_SLUG, orgSlug)
            .putString(KEY_ORG_NAME, orgName)
            .putString(KEY_EMAIL, email)
            .putString(KEY_DISPLAY_NAME, displayName)
            .putString(KEY_POLICY_STATE, policyState)
            .putString(KEY_SEAT_TIER, seatTier)
            .putBoolean(KEY_PRICING_ENABLED, pricingEnabled)
            .putString(KEY_USER_ID, userId)
            .putBoolean(KEY_MAY_CREATE, mayCreate)
            .apply { if (expiresAt.isNotEmpty()) putString(KEY_EXPIRES_AT, expiresAt) }
            .apply()
    }

    fun loadAccount(): StoredAccount? {
        if (app == null) return null
        val url = prefs.getString(KEY_URL, null)?.takeIf { it.isNotEmpty() } ?: return null
        return StoredAccount(
            url = url,
            orgSlug = prefs.getString(KEY_ORG_SLUG, "") ?: "",
            orgName = prefs.getString(KEY_ORG_NAME, "") ?: "",
            email = prefs.getString(KEY_EMAIL, "") ?: "",
            displayName = prefs.getString(KEY_DISPLAY_NAME, "") ?: "",
            expiresAt = prefs.getString(KEY_EXPIRES_AT, "") ?: "",
            policyState = prefs.getString(KEY_POLICY_STATE, "") ?: "",
            seatTier = prefs.getString(KEY_SEAT_TIER, "") ?: "",
            pricingEnabled = prefs.getBoolean(KEY_PRICING_ENABLED, false),
            userId = prefs.getString(KEY_USER_ID, "") ?: "",
            mayCreate = prefs.getBoolean(KEY_MAY_CREATE, false),
        )
    }

    fun savePending(url: String, orgSlug: String, verifier: String, atMs: Long): Boolean {
        if (app == null) return false
        val enc = encrypt(verifier) ?: return false
        return prefs.edit()
            .putString(KEY_PENDING_URL, url)
            .putString(KEY_PENDING_ORG, orgSlug)
            .putString(KEY_PENDING_VERIFIER_ENC, enc)
            .putLong(KEY_PENDING_AT, atMs)
            .commit()
    }

    fun loadPending(): PendingSignIn? {
        if (app == null) return null
        val url = prefs.getString(KEY_PENDING_URL, null)?.takeIf { it.isNotEmpty() } ?: return null
        val enc = prefs.getString(KEY_PENDING_VERIFIER_ENC, null) ?: return null
        val verifier = decrypt(enc)?.takeIf { it.isNotEmpty() } ?: return null
        val org = prefs.getString(KEY_PENDING_ORG, "") ?: ""
        val at = prefs.getLong(KEY_PENDING_AT, 0L)
        return PendingSignIn(url, org, verifier, at)
    }

    fun clearPending() {
        if (app == null) return
        prefs.edit()
            .remove(KEY_PENDING_URL)
            .remove(KEY_PENDING_ORG)
            .remove(KEY_PENDING_VERIFIER_ENC)
            .remove(KEY_PENDING_AT)
            .apply()
    }

    fun putVmNames(names: Map<String, String>) {
        if (app == null) return
        val existing = runCatching { JSONObject(prefs.getString(KEY_VM_NAMES, "{}") ?: "{}") }.getOrNull() ?: JSONObject()
        for ((id, name) in names) {
            if (name.isNotEmpty()) existing.put(id, name)
        }
        prefs.edit().putString(KEY_VM_NAMES, existing.toString()).apply()
    }

    fun vmName(vmId: String): String? {
        if (app == null) return null
        val obj = runCatching { JSONObject(prefs.getString(KEY_VM_NAMES, "{}") ?: "{}") }.getOrNull() ?: return null
        return obj.optString(vmId).takeIf { it.isNotEmpty() }
    }

    fun clear() {
        if (app == null) return
        prefs.edit().clear().apply()
    }
}
