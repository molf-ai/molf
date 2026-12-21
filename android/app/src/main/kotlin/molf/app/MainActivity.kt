package molf.app

import android.content.Intent
import android.graphics.Color
import android.net.ConnectivityManager
import android.net.Network
import android.os.Bundle
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge

class MainActivity : ComponentActivity() {
    private val bridge: CoreBridge get() = (application as MolfApplication).bridge

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Log.i(TAG, "onCreate recreated=${savedInstanceState != null}")
        // The app is dark whatever the system is: light signs on its bars.
        val bars = SystemBarStyle.dark(Color.TRANSPARENT)
        enableEdgeToEdge(bars, bars)
        setContent { App(bridge) }
        // Only the first creation takes the link: a recreated activity
        // gets the same intent again, and the link is not a second scan.
        if (savedInstanceState == null) {
            takeLink(intent)
            takeNotification(intent)
            takeShare(intent)
        }
    }

    override fun onDestroy() {
        Log.i(TAG, "onDestroy finishing=$isFinishing")
        super.onDestroy()
    }

    override fun onTrimMemory(level: Int) {
        Log.i(TAG, "onTrimMemory $level")
        super.onTrimMemory(level)
        // In the background and asked for memory: what the screens do not
        // name of pictures goes. Levels below that are of an app in
        // front, where scrolling back to a picture is the next thing done.
        if (level >= TRIM_MEMORY_BACKGROUND) bridge.memoryTrimmed()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        takeLink(intent)
        takeNotification(intent)
        takeShare(intent)
    }

    /// The app is in front: connections proved alive or made anew, the
    /// showings attached again.
    override fun onStart() {
        super.onStart()
        Log.i(TAG, "onStart")
        bridge.foreground()
        watchNetwork()
    }

    /// Out of sight: showings detached now, connections closed after the
    /// grace.
    override fun onStop() {
        Log.i(TAG, "onStop")
        unwatchNetwork()
        bridge.background()
        super.onStop()
    }

    private var network: ConnectivityManager.NetworkCallback? = null

    /// A change of network — Wi-Fi to mobile, the VPN up — remakes every
    /// connection at once rather than waiting for a socket to admit it is
    /// dead.
    private fun watchNetwork() {
        val manager = getSystemService(ConnectivityManager::class.java) ?: return
        val callback = object : ConnectivityManager.NetworkCallback() {
            private val watch = NetworkWatch<Network>()
            override fun onAvailable(network: Network) {
                if (watch.available(network)) bridge.networkChanged()
            }
            override fun onLost(network: Network) = watch.lost(network)
        }
        network = callback
        manager.registerDefaultNetworkCallback(callback)
    }

    private fun unwatchNetwork() {
        val callback = network ?: return
        network = null
        getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(callback)
    }

    /// A `molf://pair` link from outside: the camera app, a browser, `adb`.
    private fun takeLink(intent: Intent?) {
        val link = intent?.data?.toString() ?: return
        if (intent.action == Intent.ACTION_VIEW && link.startsWith("molf://pair")) {
            Log.i(TAG, "pairing link from outside")
            intent.data = null
            setIntent(intent)
            bridge.pair(link)
        }
    }

    /// An agent's notification tapped: its session opens. Taken
    /// once, like the link.
    private fun takeNotification(intent: Intent?) {
        val host = intent?.getStringExtra(Notifier.EXTRA_HOST) ?: return
        val session = intent.getLongExtra(Notifier.EXTRA_SESSION, -1)
        intent.removeExtra(Notifier.EXTRA_HOST)
        setIntent(intent)
        if (session >= 0) bridge.openFromNotification(host, session.toULong())
    }

    /// Shared to molf from another app: one file or
    /// several; the Send to sheet asks which session. Taken once.
    private fun takeShare(intent: Intent?) {
        val action = intent?.action ?: return
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) return
        val uris = if (action == Intent.ACTION_SEND) {
            listOfNotNull(androidx.core.content.IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, android.net.Uri::class.java))
        } else {
            androidx.core.content.IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, android.net.Uri::class.java).orEmpty()
        }
        Log.i(TAG, "shared ${uris.size} file(s)")
        intent.removeExtra(Intent.EXTRA_STREAM)
        intent.action = Intent.ACTION_MAIN
        setIntent(intent)
        bridge.share(uris.map { outgoing(it) })
    }

    private companion object {
        const val TAG = "molf"
    }
}

/// A `content://` file as the bridge sends it: its display name and size
/// as the provider says them, opened anew for every try.
fun android.content.Context.outgoing(uri: android.net.Uri): Outgoing {
    var name: String? = null
    var size = -1L
    try {
        contentResolver.query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME, android.provider.OpenableColumns.SIZE), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) {
                name = cursor.getString(0)
                if (!cursor.isNull(1)) size = cursor.getLong(1)
            }
        }
    } catch (e: Exception) {
        Log.w("molf", "no name for a shared file: $e")
    }
    val resolver = contentResolver
    // The provider's own thumbnail; before Android 10 there is no such
    // call, and the sheet shows the name alone.
    val preview = if (android.os.Build.VERSION.SDK_INT >= 29) {
        {
            try {
                resolver.loadThumbnail(uri, android.util.Size(192, 192), null)
            } catch (e: Exception) {
                null
            }
        }
    } else {
        null
    }
    return Outgoing(name ?: uri.lastPathSegment ?: "file", size, preview) { resolver.openInputStream(uri) }
}

/// Which default networks count as a change. The first one heard
/// after watching starts is where the phone already is; a different one
/// after it is a change, and so is any one after the default was lost
/// with nothing in its place — the quick tries that gave up meanwhile
/// start over.
internal class NetworkWatch<N> {
    private var last: N? = null
    private var lostAll = false

    /// `network` is the default now: whether that is a change.
    fun available(network: N): Boolean {
        val changed = lostAll || (last != null && last != network)
        last = network
        lostAll = false
        return changed
    }

    /// `network` is gone; the default with it, when it was the default.
    fun lost(network: N) {
        if (last == network) {
            last = null
            lostAll = true
        }
    }
}

