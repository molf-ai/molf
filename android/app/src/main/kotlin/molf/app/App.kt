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
import molf.app.ui.SendToSheet
import molf.app.ui.TerminalScreen
import molf.core.Notice

/// The whole interface: one screen at a time from the bridge's state.
@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun App(bridge: CoreBridge) {
    val state by bridge.state.collectAsStateWithLifecycle()
    // The agents' notifications need a permission from Android 13 on;
    // asked once there is a host to hear from (spec/mobile.md, MB9).
    val askNotifications = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) {}
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    SideEffect { bridge.keep = { text -> clipboard.setText(AnnotatedString(text)) } }
    LaunchedEffect(state.hosts.isNotEmpty()) {
        if (state.hosts.isNotEmpty() && Build.VERSION.SDK_INT >= 33 &&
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
            // A row's menu acts on the row's own host. One per host,
            // kept: a new one each pass is a new argument to every row, and
            // every row would be drawn again.
            val menus = remember(bridge) { HashMap<String, SessionMenu>() }
            val menuFor = remember(bridge) {
                { host: String ->
                    menus.getOrPut(host) {
                        SessionMenu(
                            onRename = { bridge.showRename(host, it.id) },
                            onResetName = { bridge.rename(host, it.id, null) },
                            onStop = { bridge.askStop(host, it.id) },
                        )
                    }
                }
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
                        onReorder = { host, session, index -> bridge.reorder(host, session.id, index) },
                        onSettings = { bridge.show(Screen.Settings) },
                        onRetry = bridge::retry,
                    )
                }
                Screen.Settings -> molf.app.ui.SettingsScreen(
                    hosts = state.hosts,
                    runsOn = state.runsOn,
                    onBack = { bridge.back() },
                    onVoiceHost = bridge::setVoiceHost,
                )
                is Screen.Terminal -> {
                    // Send a file (story 8): the system's picker, with
                    // Recent and its screenshots on top; the session is the
                    // one in front when it was opened.
                    val pickFiles = rememberLauncherForActivityResult(
                        ActivityResultContracts.OpenMultipleDocuments(),
                    ) { uris -> bridge.sendFiles(screen.host, screen.session, uris.map { context.outgoing(it) }) }
                    val terminalMenu = remember(screen.host) {
                        val row = menuFor(screen.host)
                        SessionMenu(row.onRename, row.onResetName, row.onStop, onSendFile = { pickFiles.launch(arrayOf("*/*")) })
                    }
                    val askMicrophone = rememberLauncherForActivityResult(
                        ActivityResultContracts.RequestPermission(),
                    ) { granted -> if (granted) bridge.startDictation(context) }
                    val dictation = state.dictation
                    ShownTerminal(
                        bridge = bridge,
                        shown = screen,
                        session = state.sessions[screen.host].orEmpty().firstOrNull { it.id == screen.session },
                        extraKeys = state.extraKeys[screen.host].orEmpty(),
                        textLine = state.textLine,
                        menu = terminalMenu,
                        dictation = dictation,
                        sending = state.sending?.takeIf { it.host == screen.host && it.session == screen.session },
                        sendFailed = state.sendFailed?.takeIf { it.host == screen.host && it.session == screen.session },
                        onFiles = { uris -> bridge.sendFiles(screen.host, screen.session, uris.map { context.outgoing(it) }) },
                        // Some host hears it, not only this one (D203).
                        voice = screen.host in state.hearing,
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
            // Shared to molf (story 7): which session of the current host.
            state.sharing?.let { files ->
                val current = state.hosts.firstOrNull { it.id == state.current }
                if (current != null) {
                    val rows = state.sessions[current.id].orEmpty()
                    val last = state.lastOpened?.takeIf { it.host == current.id }
                    val ordered = rows.sortedByDescending { it.id == last?.id }
                    SendToSheet(
                        files = files,
                        hostName = current.name,
                        sessions = ordered,
                        onPick = { row -> bridge.shareTo(current.id, row.id) },
                        onDismiss = bridge::dismissShare,
                    )
                }
            }
            state.renaming?.let { ref ->
                bridge.sessionRow(ref)?.let { row ->
                    RenameDialog(session = row, onDismiss = bridge::dismissDialog, onRename = { bridge.rename(ref.host, row.id, it) })
                }
            }
            state.stopping?.let { stopping ->
                bridge.sessionRow(stopping.session)?.let { row ->
                    StopDialog(session = row, program = stopping.program, onDismiss = bridge::dismissDialog, onStop = { bridge.stopSession(stopping.session.host, row.id, stopping.incarnation) })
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
    sending: Sending?,
    sendFailed: SendFailed?,
    onFiles: (List<android.net.Uri>) -> Unit,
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
        sending = sending,
        sendFailed = sendFailed,
        onFiles = onFiles,
        onStopSending = bridge::cancelSending,
        onRetrySend = bridge::retrySend,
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

/// The words of a notice. One about a daemon names its host when the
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
            Notice.STOP_REFUSED -> R.string.notice_stop_refused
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
