package molf.app

import android.content.Intent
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
        if (savedInstanceState == null) takeLink(intent)
    }

    override fun onDestroy() {
        Log.i(TAG, "onDestroy finishing=$isFinishing")
        super.onDestroy()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        takeLink(intent)
    }

    /// The app is in front: hosts are connected and kept so (MB7).
    override fun onStart() {
        super.onStart()
        Log.i(TAG, "onStart")
        bridge.start()
    }

    override fun onStop() {
        Log.i(TAG, "onStop")
        bridge.stop()
        super.onStop()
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

    private companion object {
        const val TAG = "molf"
    }
}
