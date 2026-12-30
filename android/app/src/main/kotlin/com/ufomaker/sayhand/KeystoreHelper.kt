package com.ufomaker.sayhand

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Android Keystore backed AES-256-GCM envelope encryption for SayHand secrets.
 *
 * Each model/voice key slot uses its own dedicated Android Keystore AES-256 key alias so
 * Xiaoma gateway, official OpenAI, official DeepSeek, and custom keys stay isolated at the
 * Keystore level as well as on disk.
 *
 * Wire format:
 *   magic (4 bytes: "SHKS") | version (1 byte: 0x01) | ivLen (1 byte: 12) | iv (ivLen bytes) | ciphertext+tag
 *
 * Static JVM signatures exposed to Rust JNI (`src/android/wincrypt.rs`):
 *   - `seal([B)[B`
 *   - `unseal([B)[B`
 *   - `sealFor(Ljava/lang/String;[B)[B`
 *   - `unsealFor(Ljava/lang/String;[B)[B`
 *   - `isAvailable()Z`
 */
object KeystoreHelper {
    private const val KEYSTORE_PROVIDER = "AndroidKeyStore"
    private const val KEY_ALIAS = "sayhand_master_key_v1"
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val TAG_BITS = 128
    private const val HEADER_VERSION: Byte = 1
    private val MAGIC = byteArrayOf('S'.code.toByte(), 'H'.code.toByte(), 'K'.code.toByte(), 'S'.code.toByte())
    private val keyLock = Any()

    private val SLOT_ALIASES = mapOf(
        "xiaoma_key" to "sayhand_key_xiaoma_v1",
        "official_openai_key" to "sayhand_key_official_openai_v1",
        "official_deepseek_key" to "sayhand_key_official_deepseek_v1",
        "custom_key" to "sayhand_key_custom_v1",
        "voice_openai_key" to "sayhand_key_voice_openai_v1",
        "voice_deepseek_key" to "sayhand_key_voice_deepseek_v1",
        "minicpm_key" to "sayhand_key_minicpm_v1",
        "gemini_key" to "sayhand_key_gemini_v1",
        "admin_key" to "sayhand_key_admin_v1",
    )

    private fun resolveAlias(slot: String): String =
        SLOT_ALIASES[slot] ?: throw IllegalArgumentException("Unknown keystore slot: $slot")

    private fun getOrCreateKey(alias: String): SecretKey {
        synchronized(keyLock) {
            val ks = KeyStore.getInstance(KEYSTORE_PROVIDER)
            ks.load(null)
            val existing = ks.getKey(alias, null)
            if (existing is SecretKey) {
                return existing
            }
            val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER)
            val spec = KeyGenParameterSpec.Builder(
                alias,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .setRandomizedEncryptionRequired(true)
                .build()
            generator.init(spec)
            return generator.generateKey()
        }
    }

    private fun sealWithAlias(alias: String, plain: ByteArray): ByteArray {
        val key = getOrCreateKey(alias)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key)
        val iv = cipher.iv
        require(iv != null && iv.size in 12..32) { "Invalid GCM IV length" }
        val ciphertext = cipher.doFinal(plain)
        val out = ByteArray(MAGIC.size + 2 + iv.size + ciphertext.size)
        System.arraycopy(MAGIC, 0, out, 0, MAGIC.size)
        out[MAGIC.size] = HEADER_VERSION
        out[MAGIC.size + 1] = iv.size.toByte()
        System.arraycopy(iv, 0, out, MAGIC.size + 2, iv.size)
        System.arraycopy(ciphertext, 0, out, MAGIC.size + 2 + iv.size, ciphertext.size)
        return out
    }

    private fun unsealWithAlias(alias: String, sealed: ByteArray): ByteArray {
        require(sealed.size >= MAGIC.size + 2 + 12 + 16) { "Sealed payload too short" }
        for (i in MAGIC.indices) {
            require(sealed[i] == MAGIC[i]) { "Unrecognized keystore envelope header" }
        }
        val version = sealed[MAGIC.size]
        require(version == HEADER_VERSION) { "Unsupported keystore envelope version: $version" }
        val ivLen = sealed[MAGIC.size + 1].toInt() and 0xFF
        require(ivLen in 12..32) { "Invalid GCM IV length in header" }
        val headerLen = MAGIC.size + 2
        require(sealed.size >= headerLen + ivLen + 16) { "Truncated keystore envelope" }
        val iv = sealed.copyOfRange(headerLen, headerLen + ivLen)
        val ciphertext = sealed.copyOfRange(headerLen + ivLen, sealed.size)
        val key = getOrCreateKey(alias)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, iv))
        return cipher.doFinal(ciphertext)
    }

    @JvmStatic
    fun seal(plain: ByteArray): ByteArray = sealWithAlias(KEY_ALIAS, plain)

    @JvmStatic
    fun unseal(sealed: ByteArray): ByteArray = unsealWithAlias(KEY_ALIAS, sealed)

    @JvmStatic
    fun sealFor(slot: String, plain: ByteArray): ByteArray = sealWithAlias(resolveAlias(slot), plain)

    @JvmStatic
    fun unsealFor(slot: String, sealed: ByteArray): ByteArray = unsealWithAlias(resolveAlias(slot), sealed)

    @JvmStatic
    fun isAvailable(): Boolean = try {
        val sample = byteArrayOf(0x53, 0x48, 0x03)
        val enc = seal(sample)
        val dec = unseal(enc)
        dec.contentEquals(sample)
    } catch (_: Throwable) {
        false
    }
}
