package molf.app

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge

class MainActivity : ComponentActivity() {
    private val bridge: CoreBridge get() = (application as MolfApplication).bridge

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent { App(bridge) }
        takeLink(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        takeLink(intent)
    }

    /// The app is in front: hosts are connected and kept so (MB7).
    override fun onStart() {
        super.onStart()
        bridge.start()
    }

    override fun onStop() {
        bridge.stop()
        super.onStop()
    }

    /// A `molf://pair` link from outside: the camera app, a browser, `adb`.
    private fun takeLink(intent: Intent?) {
        val link = intent?.data?.toString() ?: return
        if (intent.action == Intent.ACTION_VIEW && link.startsWith("molf://pair")) {
            intent.data = null
            bridge.pair(link)
        }
    }
}
