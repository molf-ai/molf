package molf.app

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.text.AnnotatedString
import androidx.core.content.ContextCompat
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
    // asked once there is a computer to hear from (spec/mobile.md, MB9).
    val askNotifications = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) {}
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    SideEffect { bridge.keep = { text -> clipboard.setText(AnnotatedString(text)) } }
    LaunchedEffect(state.computers.isNotEmpty()) {
        if (state.computers.isNotEmpty() && Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            askNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }
    MolfTheme {
        BackHandler(enabled = state.screen != Screen.Home) { bridge.back() }
        state.notice?.let { notice -> NoticeToast(notice, state.noticeOn, onShown = bridge::noticeShown) }
        // Test tags reach uiautomator as resource ids: what the live layer
        // taps by (spec/mobile.md, layer 3).
        Box(
            Modifier.fillMaxSize().safeDrawingPadding().semantics { testTagsAsResourceId = true },
        ) {
            // A row's menu acts on the row's own computer. One per computer,
            // kept: a new one each pass is a new argument to every row, and
            // every row would be drawn again.
            val menus = remember(bridge) { HashMap<String, SessionMenu>() }
            val menuFor = remember(bridge) {
                { computer: String ->
                    menus.getOrPut(computer) {
                        SessionMenu(
                            onRename = { bridge.showRename(computer, it.id) },
                            onPin = { row, pinned -> bridge.setPinned(computer, row.id, pinned) },
                            onResetName = { bridge.rename(computer, it.id, null) },
                            onStop = { bridge.askStop(computer, it.id) },
                        )
                    }
                }
            }
            when (val screen = state.screen) {
                Screen.Home -> {
                    val shown = state.current
                    val current = (shown as? Current.Computer)?.let { c -> state.computers.firstOrNull { it.id == c.id } }
                    HomeScreen(
                        computers = state.computers,
                        current = current,
                        sessions = current?.let { state.sessions[it.id] }.orEmpty(),
                        onChoose = bridge::choose,
                        onPair = { bridge.show(Screen.Pair) },
                        onLink = bridge::pair,
                        onForget = bridge::forget,
                        onNew = bridge::newSession,
                        onOpen = { computer, row -> bridge.openTerminal(computer, row.id) },
                        menuFor = menuFor,
                        onReorder = { computer, session, index, pinned -> bridge.reorder(computer, session.id, index, pinned) },
                        all = shown is Current.All,
                        sessionsOf = { state.sessions[it].orEmpty() },
                        onSettings = { bridge.show(Screen.Settings) },
                        onRetry = bridge::retry,
                        targets = state.targets,
                        allComputers = state.allComputers,
                    )
                }
                Screen.Settings -> molf.app.ui.SettingsScreen(
                    computers = state.computers,
                    runsOn = state.runsOn,
                    onBack = { bridge.back() },
                    onVoiceComputer = bridge::setVoiceComputer,
                )
                is Screen.Terminal -> {
                    val askMicrophone = rememberLauncherForActivityResult(
                        ActivityResultContracts.RequestPermission(),
                    ) { granted -> if (granted) bridge.startDictation(context) }
                    val dictation = state.dictation
                    ShownTerminal(
                        bridge = bridge,
                        shown = screen,
                        session = state.sessions[screen.computer].orEmpty().firstOrNull { it.id == screen.session },
                        extraKeys = state.extraKeys[screen.computer].orEmpty(),
                        textLine = state.textLine,
                        menu = menuFor(screen.computer),
                        dictation = dictation,
                        // Some computer hears it, not only this one (D203).
                        voice = screen.computer in state.hearing,
                        onMic = {
                            when {
                                dictation != null -> bridge.stopDictation()
                                ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
                                    PackageManager.PERMISSION_GRANTED -> bridge.startDictation(context)
                                else -> askMicrophone.launch(Manifest.permission.RECORD_AUDIO)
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
                    RenameDialog(session = row, onDismiss = bridge::dismissDialog, onRename = { bridge.rename(ref.computer, row.id, it) })
                }
            }
            state.stopping?.let { stopping ->
                bridge.sessionRow(stopping.session)?.let { row ->
                    StopDialog(session = row, onDismiss = bridge::dismissDialog, onStop = { bridge.stopSession(stopping.session.computer, row.id, stopping.incarnation) })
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
        screen = frame?.takeIf { it.computer == shown.computer && it.session == shown.session }?.screen,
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
private fun NoticeToast(notice: Notice, daemonOn: String?, onShown: () -> Unit) {
    val context = LocalContext.current
    val text = noticeWords(notice, daemonOn)
    LaunchedEffect(notice) {
        Toast.makeText(context, text, Toast.LENGTH_SHORT).show()
        onShown()
    }
}

/// The words of a notice. One about a daemon names its computer when the
/// core gives a name — while there are several (D258); each variant is a
/// whole string.
@Composable
internal fun noticeWords(notice: Notice, daemonOn: String?): String {
    if (daemonOn != null) {
        when (notice) {
            Notice.VOICE_NO_API_KEY -> return stringResource(R.string.voice_no_api_key_on, daemonOn)
            Notice.VOICE_DISABLED -> return stringResource(R.string.voice_disabled_on, daemonOn)
            else -> {}
        }
    }
    return stringResource(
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
}
