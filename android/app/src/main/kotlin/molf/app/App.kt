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
import molf.app.ui.HomeScreen
import molf.app.ui.MolfTheme
import molf.app.ui.PairScreen
import molf.app.ui.SessionMenu
import molf.app.ui.DefaultExtraKeys
import molf.app.ui.RenameDialog
import molf.app.ui.StopDialog
import molf.app.ui.TerminalScreen

/// The whole interface: one screen at a time from the bridge's state.
@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun App(bridge: CoreBridge) {
    val state by bridge.state.collectAsStateWithLifecycle()
    // The agents' notifications need a permission from Android 13 on;
    // asked once there is a host to hear from (spec/mobile.md, MB9).
    val askNotifications = androidx.activity.compose.rememberLauncherForActivityResult(
        androidx.activity.result.contract.ActivityResultContracts.RequestPermission(),
    ) {}
    val context = androidx.compose.ui.platform.LocalContext.current
    val clipboard = androidx.compose.ui.platform.LocalClipboardManager.current
    androidx.compose.runtime.SideEffect { bridge.keep = { text -> clipboard.setText(androidx.compose.ui.text.AnnotatedString(text)) } }
    androidx.compose.runtime.LaunchedEffect(state.hosts.isNotEmpty()) {
        if (state.hosts.isNotEmpty() && android.os.Build.VERSION.SDK_INT >= 33 &&
            androidx.core.content.ContextCompat.checkSelfPermission(context, android.Manifest.permission.POST_NOTIFICATIONS) !=
            android.content.pm.PackageManager.PERMISSION_GRANTED
        ) {
            askNotifications.launch(android.Manifest.permission.POST_NOTIFICATIONS)
        }
    }
    MolfTheme {
        BackHandler(enabled = state.screen != Screen.Home) { bridge.back() }
        state.notice?.let { code -> Notice(code, onShown = bridge::noticeShown) }
        // Test tags reach uiautomator as resource ids: what the live layer
        // taps by (spec/mobile.md, layer 3).
        androidx.compose.foundation.layout.Box(
            Modifier.fillMaxSize().safeDrawingPadding().semantics { testTagsAsResourceId = true },
        ) {
            // A row's menu acts on the row's own computer.
            val menuFor = { host: String ->
                SessionMenu(
                    onRename = { bridge.showRename(host, it.id) },
                    onPin = { row, pinned -> bridge.setPinned(host, row.id, pinned) },
                    onResetName = { bridge.rename(host, it.id, null) },
                    onStop = { bridge.askStop(host, it.id) },
                )
            }
            when (val screen = state.screen) {
                Screen.Home -> {
                    val current = state.hosts.firstOrNull { it.id == state.current }
                    HomeScreen(
                        hosts = state.hosts,
                        current = current,
                        sessions = current?.let { state.sessions[it.id] }.orEmpty(),
                        onChoose = bridge::choose,
                        onPair = { bridge.show(Screen.Pair) },
                        onLink = bridge::pair,
                        onForget = bridge::forget,
                        onNew = bridge::newSession,
                        onOpen = { host, row -> bridge.openTerminal(host, row.id) },
                        menuFor = menuFor,
                        onReorder = { host, session, index, pinned -> bridge.reorder(host, session.id, index, pinned) },
                        all = state.current == ALL_COMPUTERS,
                        sessionsOf = { state.sessions[it].orEmpty() },
                        onSettings = { bridge.show(Screen.Settings) },
                        onRetry = bridge::retry,
                    )
                }
                Screen.Settings -> molf.app.ui.SettingsScreen(
                    hosts = state.hosts,
                    onBack = { bridge.back() },
                    onVoiceHost = bridge::setVoiceHost,
                )
                is Screen.Terminal -> {
                    val askMicrophone = androidx.activity.compose.rememberLauncherForActivityResult(
                        androidx.activity.result.contract.ActivityResultContracts.RequestPermission(),
                    ) { granted -> if (granted) bridge.startDictation(context) }
                    TerminalScreen(
                        session = state.sessions[screen.host].orEmpty().firstOrNull { it.id == screen.session },
                        screen = state.terminal,
                        extraKeys = state.extraKeys[screen.host] ?: DefaultExtraKeys,
                        actions = bridge.terminal,
                        onBack = { bridge.back() },
                        textLine = state.textLine,
                        onTextLine = bridge::setTextLine,
                        menu = menuFor(screen.host),
                        dictation = state.dictation,
                        // Some computer hears it, not only this one (D203);
                        // read again whenever the state moves.
                        voice = state.voice.isNotEmpty() && state.hosts.isNotEmpty() && bridge.canDictate(screen.host),
                        onMic = {
                            when {
                                state.dictation != null -> bridge.stopDictation()
                                androidx.core.content.ContextCompat.checkSelfPermission(context, android.Manifest.permission.RECORD_AUDIO) ==
                                    android.content.pm.PackageManager.PERMISSION_GRANTED -> bridge.startDictation(context)
                                else -> askMicrophone.launch(android.Manifest.permission.RECORD_AUDIO)
                            }
                        },
                        onDiscard = bridge::discardDictation,
                    )
                }
                Screen.Pair -> PairScreen(
                    pairing = state.pairing,
                    error = state.pairError,
                    onBack = { bridge.back() },
                    onLink = bridge::pair,
                )
            }
            state.renaming?.let { ref ->
                bridge.sessionRow(ref)?.let { row ->
                    RenameDialog(session = row, onDismiss = bridge::dismissDialog, onRename = { bridge.rename(ref.host, row.id, it) })
                }
            }
            state.stopping?.let { ref ->
                bridge.sessionRow(ref)?.let { row ->
                    StopDialog(session = row, onDismiss = bridge::dismissDialog, onStop = { bridge.stop(ref.host, row.id) })
                }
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
        "failed" -> androidx.compose.ui.res.stringResource(R.string.notice_failed)
        "stale" -> androidx.compose.ui.res.stringResource(R.string.notice_stale)
        "voice_nothing_heard" -> androidx.compose.ui.res.stringResource(R.string.voice_nothing_heard)
        "voice_terminal_gone" -> androidx.compose.ui.res.stringResource(R.string.voice_terminal_gone)
        "voice_no_api_key" -> androidx.compose.ui.res.stringResource(R.string.voice_no_api_key)
        "voice_disabled" -> androidx.compose.ui.res.stringResource(R.string.voice_disabled)
        "voice_too_long" -> androidx.compose.ui.res.stringResource(R.string.voice_too_long)
        "voice_refused" -> androidx.compose.ui.res.stringResource(R.string.voice_refused)
        "voice_failed" -> androidx.compose.ui.res.stringResource(R.string.voice_failed)
        else -> androidx.compose.ui.res.stringResource(R.string.notice_input_rejected)
    }
    androidx.compose.runtime.LaunchedEffect(code) {
        android.widget.Toast.makeText(context, text, android.widget.Toast.LENGTH_SHORT).show()
        onShown()
    }
}
