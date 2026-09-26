package molf.app

import android.app.Application
import android.content.Context
import android.os.Build
import androidx.core.content.edit

/// One core per process, made on first use with the Keystore-wrapped
/// storage and this phone's model as its name (MB4).
class MolfApplication : Application() {
    val bridge: CoreBridge by lazy {
        CoreBridge(KeystoreStorage(this), Build.MODEL, lastHost = PreferencesLastHost(this)).also { it.notifier = Notifier(this) }
    }
}

/// The computer last looked at, in the app's preferences: which one is
/// current is no secret, so it stays out of the core's sealed blob.
private class PreferencesLastHost(context: Context) : LastHost {
    private val preferences = context.getSharedPreferences("molf", Context.MODE_PRIVATE)

    override fun load(): String? = preferences.getString(KEY, null)

    override fun save(host: String) {
        preferences.edit { putString(KEY, host) }
    }

    private companion object {
        const val KEY = "last_host"
    }
}
