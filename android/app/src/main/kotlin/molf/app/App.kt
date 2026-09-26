package molf.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import molf.app.ui.HostsScreen
import molf.app.ui.MolfTheme
import molf.app.ui.PairScreen
import molf.app.ui.SessionsScreen
import molf.app.ui.DefaultExtraKeys
import molf.app.ui.TerminalScreen

/// The whole interface: one screen at a time from the bridge's state.
@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun App(bridge: CoreBridge) {
    val state by bridge.state.collectAsStateWithLifecycle()
    MolfTheme {
        BackHandler(enabled = state.screen != Screen.Hosts) { bridge.back() }
        state.notice?.let { code -> Notice(code, onShown = bridge::noticeShown) }
        // Test tags reach uiautomator as resource ids: what the live layer
        // taps by (plan/mobile.md, layer 3).
        androidx.compose.foundation.layout.Box(
            Modifier.fillMaxSize().safeDrawingPadding().semantics { testTagsAsResourceId = true },
        ) {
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
                        onOpen = { bridge.openTerminal(screen.host, it.id) },
                    )
                }
                is Screen.Terminal -> TerminalScreen(
                    session = state.sessions[screen.host].orEmpty().firstOrNull { it.id == screen.session },
                    screen = state.terminal,
                    extraKeys = state.extraKeys[screen.host] ?: DefaultExtraKeys,
                    actions = bridge.terminal,
                    onBack = { bridge.back() },
                    textLine = state.textLine,
                    onTextLine = bridge::setTextLine,
                )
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

/// A short toast for a code the core reported (D91): the words are the
/// interface's.
@Composable
private fun Notice(code: String, onShown: () -> Unit) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val text = when (code) {
        "no_such_session" -> androidx.compose.ui.res.stringResource(R.string.notice_no_such_session)
        else -> androidx.compose.ui.res.stringResource(R.string.notice_input_rejected)
    }
    androidx.compose.runtime.LaunchedEffect(code) {
        android.widget.Toast.makeText(context, text, android.widget.Toast.LENGTH_SHORT).show()
        onShown()
    }
}
