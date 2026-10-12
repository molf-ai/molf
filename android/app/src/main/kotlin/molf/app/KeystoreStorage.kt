package molf.app

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.File
import java.security.GeneralSecurityException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import molf.core.Storage
import molf.core.StorageException

/// The core's blob — the phone's key and its computers — in a file of the
/// app, wrapped by an AES key that lives in the Android Keystore and never
/// leaves it (D126). rustls needs the TLS key itself, which a key inside
/// the Keystore would not give, so the TLS key is wrapped rather than
/// kept there. No biometrics: the phone's unlock is the gate.
class KeystoreStorage(context: Context) : Storage {
    private val file = File(context.filesDir, "core.bin")

    override fun load(): ByteArray? {
        if (!file.exists()) return null
        val bytes = file.readBytes()
        if (bytes.size <= IV_BYTES) return null
        // A key that no longer opens the file — gone with a cleared
        // lock screen, or a file from another install — is the core's to
        // decide about, as an unreadable store, not a crash at launch.
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(TAG_BITS, bytes, 0, IV_BYTES))
            cipher.doFinal(bytes, IV_BYTES, bytes.size - IV_BYTES)
        } catch (e: GeneralSecurityException) {
            throw StorageException.Unreadable(e.toString())
        }
    }

    override fun save(bytes: ByteArray) {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val sealed = cipher.iv + cipher.doFinal(bytes)
        // Written whole beside the file and moved over it: a crash halfway
        // leaves the previous blob, not half of a new one.
        val fresh = File(file.parentFile, "core.bin.tmp")
        fresh.writeBytes(sealed)
        if (!fresh.renameTo(file)) {
            file.writeBytes(sealed)
            fresh.delete()
        }
    }

    private fun key(): SecretKey {
        val store = KeyStore.getInstance(KEYSTORE).apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE)
        generator.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return generator.generateKey()
    }

    private companion object {
        const val KEYSTORE = "AndroidKeyStore"
        const val ALIAS = "molf-core"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val IV_BYTES = 12
        const val TAG_BITS = 128
    }
}
