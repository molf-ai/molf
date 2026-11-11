package molf.app

import android.app.Application
import android.os.Build

/// One core per process, made on first use with the Keystore-wrapped
/// storage and this phone's model as its name (MB4).
class MolfApplication : Application() {
    val bridge: CoreBridge by lazy {
        CoreBridge(KeystoreStorage(this), Build.MODEL).also { it.notifier = Notifier(this) }
    }
}
