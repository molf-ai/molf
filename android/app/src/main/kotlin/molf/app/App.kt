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
import molf.app.ui.RenameDialog
import molf.app.ui.StopDialog
import molf.app.ui.TerminalScreen
import molf.core.Current
import molf.core.Notice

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
        state.notice?.let { notice -> NoticeToast(notice, onShown = bridge::noticeShown) }
        // Test tags reach uiautomator as resource ids: what the live layer
        // taps by (spec/mobile.md, layer 3).
        androidx.compose.foundation.layout.Box(
            Modifier.fillMaxSize().safeDrawingPadding().semantics { testTagsAsResourceId = true },
        ) {
            // A row's menu acts on the row's own computer. One per computer,
            // kept: a new one each pass is a new argument to every row, and
            // every row would be drawn again.
            val menus = androidx.compose.runtime.remember(bridge) { HashMap<String, SessionMenu>() }
            val menuFor = androidx.compose.runtime.remember(bridge) {
                { host: String ->
                    menus.getOrPut(host) {
                        SessionMenu(
                            onRename = { bridge.showRename(host, it.id) },
                            onPin = { row, pinned -> bridge.setPinned(host, row.id, pinned) },
                            onResetName = { bridge.rename(host, it.id, null) },
                            onStop = { bridge.askStop(host, it.id) },
                        )
                    }
                }
            }
            when (val screen = state.screen) {
                Screen.Home -> {
                    val shown = state.current
                    val current = (shown as? Current.Host)?.let { c -> state.hosts.firstOrNull { it.id == c.id } }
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
                        all = shown is Current.All,
                        sessionsOf = { state.sessions[it].orEmpty() },
                        onSettings = { bridge.show(Screen.Settings) },
                        onRetry = bridge::retry,
                        targets = state.targets,
                        allComputers = state.allComputers,
                    )
                }
                Screen.Settings -> molf.app.ui.SettingsScreen(
                    hosts = state.hosts,
                    runsOn = state.runsOn,
                    onBack = { bridge.back() },
                    onVoiceHost = bridge::setVoiceHost,
                )
                is Screen.Terminal -> {
                    val askMicrophone = androidx.activity.compose.rememberLauncherForActivityResult(
                        androidx.activity.result.contract.ActivityResultContracts.RequestPermission(),
                    ) { granted -> if (granted) bridge.startDictation(context) }
                    val dictation = state.dictation
                    ShownTerminal(
                        bridge = bridge,
                        shown = screen,
                        session = state.sessions[screen.host].orEmpty().firstOrNull { it.id == screen.session },
                        extraKeys = state.extraKeys[screen.host].orEmpty(),
                        textLine = state.textLine,
                        menu = menuFor(screen.host),
                        dictation = dictation,
                        // Some computer hears it, not only this one (D203).
                        voice = screen.host in state.hearing,
                        onMic = {
                            when {
                                dictation != null -> bridge.stopDictation()
                                androidx.core.content.ContextCompat.checkSelfPermission(context, android.Manifest.permission.RECORD_AUDIO) ==
                                    android.content.pm.PackageManager.PERMISSION_GRANTED -> bridge.startDictation(context)
                                else -> askMicrophone.launch(android.Manifest.permission.RECORD_AUDIO)
                            }
                        },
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
            state.stopping?.let { stopping ->
                bridge.sessionRow(stopping.session)?.let { row ->
                    StopDialog(session = row, onDismiss = bridge::dismissDialog, onStop = { bridge.stop(stopping.session.host, row.id, stopping.incarnation) })
                }
            }
        }
    }
}

/// The terminal with its picture. The frames are read here, in a function
/// of its own, so that a new one redraws this and not the whole app.
@Composable
private fun ShownTerminal(
    bridge: CoreBridge,
    shown: Screen.Terminal,
    session: molf.core.SessionRow?,
    extraKeys: List<molf.core.ExtraKeyRow>,
    textLine: Boolean,
    menu: SessionMenu,
    dictation: Dictation?,
    voice: Boolean,
    onMic: () -> Unit,
) {
    val frame by bridge.frame.collectAsStateWithLifecycle()
    TerminalScreen(
        session = session,
        // Only a picture of this very session.
        screen = frame?.takeIf { it.host == shown.host && it.session == shown.session }?.screen,
        extraKeys = extraKeys,
        actions = bridge.terminal,
        onBack = { bridge.back() },
        textLine = textLine,
        onTextLine = bridge::setTextLine,
        menu = menu,
        dictation = dictation,
        voice = voice,
        onMic = onMic,
        onDiscard = bridge::discardDictation,
    )
}

/// A short toast for what the core told (D91): the words are the
/// interface's, one for each thing that can go wrong.
@Composable
private fun NoticeToast(notice: Notice, onShown: () -> Unit) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val text = androidx.compose.ui.res.stringResource(
        when (notice) {
            Notice.INPUT_REJECTED -> R.string.notice_input_rejected
            Notice.NO_SUCH_SESSION -> R.string.notice_no_such_session
            Notice.SELECTION_MOVED -> R.string.notice_stale
            Notice.COPY_FAILED -> R.string.notice_copy_failed
            Notice.RENAME_REFUSED -> R.string.notice_rename_refused
            Notice.PIN_REFUSED -> R.string.notice_pin_refused
            Notice.SPAWN_FAILED -> R.string.notice_spawn_failed
            Notice.VOICE_NOTHING_HEARD -> R.string.voice_nothing_heard
            Notice.VOICE_TERMINAL_GONE -> R.string.voice_terminal_gone
            Notice.VOICE_NO_API_KEY -> R.string.voice_no_api_key
            Notice.VOICE_DISABLED -> R.string.voice_disabled
            Notice.VOICE_TOO_LONG -> R.string.voice_too_long
            Notice.VOICE_REFUSED -> R.string.voice_refused
            Notice.VOICE_FAILED -> R.string.voice_failed
        },
    )
    androidx.compose.runtime.LaunchedEffect(notice) {
        android.widget.Toast.makeText(context, text, android.widget.Toast.LENGTH_SHORT).show()
        onShown()
    }
}
