package molf.app

import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import android.os.Bundle
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge

class MainActivity : ComponentActivity() {
    private val bridge: CoreBridge get() = (application as MolfApplication).bridge

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Log.i(TAG, "onCreate recreated=${savedInstanceState != null}")
        enableEdgeToEdge()
        setContent { App(bridge) }
        // Only the first creation takes the link: a recreated activity
        // gets the same intent again, and the link is not a second scan.
        if (savedInstanceState == null) {
            takeLink(intent)
            takeNotification(intent)
        }
    }

    override fun onDestroy() {
        Log.i(TAG, "onDestroy finishing=$isFinishing")
        super.onDestroy()
    }

    override fun onTrimMemory(level: Int) {
        Log.i(TAG, "onTrimMemory $level")
        super.onTrimMemory(level)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        takeLink(intent)
        takeNotification(intent)
    }

    /// The app is in front: connections proved alive or made anew, the
    /// showings attached again (MB7).
    override fun onStart() {
        super.onStart()
        Log.i(TAG, "onStart")
        bridge.foreground()
        watchNetwork()
    }

    /// Out of sight: showings detached now, connections closed after the
    /// grace (D126).
    override fun onStop() {
        Log.i(TAG, "onStop")
        unwatchNetwork()
        bridge.background()
        super.onStop()
    }

    private var network: ConnectivityManager.NetworkCallback? = null

    /// A change of network — Wi-Fi to mobile, the VPN up — remakes every
    /// connection at once rather than waiting for a socket to admit it is
    /// dead (MB7).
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

    /// An agent's notification tapped: its session opens (D149). Taken
    /// once, like the link.
    private fun takeNotification(intent: Intent?) {
        val computer = intent?.getStringExtra(Notifier.EXTRA_COMPUTER) ?: return
        val session = intent.getLongExtra(Notifier.EXTRA_SESSION, -1)
        intent.removeExtra(Notifier.EXTRA_COMPUTER)
        setIntent(intent)
        if (session >= 0) bridge.openFromNotification(computer, session.toULong())
    }

    private companion object {
        const val TAG = "molf"
    }
}

/// Which default networks count as a change (MB7). The first one heard
/// after watching starts is where the phone already is; a different one
/// after it is a change, and so is any one after the default was lost
/// with nothing in its place — the quick tries that gave up meanwhile
/// start over (D238).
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

