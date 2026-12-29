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
 * Wire format:
 *   magic (4 bytes: "SHKS") | version (1 byte: 0x01) | ivLen (1 byte: 12) | iv (ivLen bytes) | ciphertext+tag
 *
 * Static JVM signatures exposed to Rust JNI (`src/android/wincrypt.rs`):
 *   - `seal([B)[B`
 *   - `unseal([B)[B`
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

    private fun getOrCreateKey(): SecretKey {
        synchronized(keyLock) {
            val ks = KeyStore.getInstance(KEYSTORE_PROVIDER)
            ks.load(null)
            val existing = ks.getKey(KEY_ALIAS, null)
            if (existing is SecretKey) {
                return existing
            }
            val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER)
            val spec = KeyGenParameterSpec.Builder(
                KEY_ALIAS,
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

    @JvmStatic
    fun seal(plain: ByteArray): ByteArray {
        val key = getOrCreateKey()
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

    @JvmStatic
    fun unseal(sealed: ByteArray): ByteArray {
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
        val key = getOrCreateKey()
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, iv))
        return cipher.doFinal(ciphertext)
    }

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
