package molf.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import molf.app.ui.HostsScreen
import molf.app.ui.MolfTheme
import molf.app.ui.PairScreen
import molf.app.ui.SessionsScreen

/// The whole interface: one screen at a time from the bridge's state.
@Composable
fun App(bridge: CoreBridge) {
    val state by bridge.state.collectAsStateWithLifecycle()
    MolfTheme {
        BackHandler(enabled = state.screen != Screen.Hosts) { bridge.back() }
        androidx.compose.foundation.layout.Box(Modifier.fillMaxSize().safeDrawingPadding()) {
            when (val screen = state.screen) {
                Screen.Hosts -> HostsScreen(
                    hosts = state.hosts,
                    onOpen = bridge::open,
                    onPair = { bridge.show(Screen.Pair) },
                    onForget = bridge::forget,
                )
                is Screen.Sessions -> {
                    val host = state.hosts.firstOrNull { it.id == screen.host }
                    SessionsScreen(
                        host = host,
                        sessions = state.sessions[screen.host].orEmpty(),
                        onBack = { bridge.back() },
                        onOpen = {},
                    )
                }
                Screen.Pair -> PairScreen(
                    pairing = state.pairing,
                    error = state.pairError,
                    onBack = { bridge.back() },
                    onLink = bridge::pair,
                )
            }
        }
    }
}
