package molf.app

import android.app.Application
import android.content.Context
import android.os.Build
import androidx.core.content.edit

/// One core per process, made on first use with the Keystore-wrapped
/// storage and this phone's model as its name (MB4).
class MolfApplication : Application() {
    val bridge: CoreBridge by lazy {
        CoreBridge(KeystoreStorage(this), Build.MODEL, formerCurrent = takeFormerCurrent(this))
            .also { it.notifier = Notifier(this) }
    }
}

/// The current computer as builds before D238 kept it, in the app's
/// preferences; the core keeps it now. Read once and removed, so that a
/// later change of computer is not undone by it.
private fun takeFormerCurrent(context: Context): String? {
    val preferences = context.getSharedPreferences("molf", Context.MODE_PRIVATE)
    val former = preferences.getString("last_host", null) ?: return null
    preferences.edit { remove("last_host") }
    return former
}
