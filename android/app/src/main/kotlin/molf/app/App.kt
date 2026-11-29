package molf.app

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import androidx.compose.ui.platform.testTag
import kotlinx.coroutines.launch
import molf.app.ui.ActivityButton
import molf.app.ui.ActivitySheet
import molf.app.ui.Ayu
import molf.app.ui.actLabel
import molf.app.ui.activityTitle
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
import molf.core.ActivityAct
import molf.core.ActivityKind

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
        var activityOpen by remember { mutableStateOf(false) }
        val several = state.hosts.size > 1
        val activityButton: @Composable () -> Unit = { ActivityButton(state.activity) { activityOpen = true } }
        val snackbars = remember { SnackbarHostState() }
        Toasts(state.toasts, several, snackbars, onShown = bridge::toastShown, onAct = bridge::act)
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
                        activity = activityButton,
                    )
                }
                Screen.Settings -> molf.app.ui.SettingsScreen(
                    hosts = state.hosts,
                    runsOn = state.runsOn,
                    onBack = { bridge.back() },
                    onVoiceHost = bridge::setVoiceHost,
                    showImages = state.showImages,
                    onShowImages = bridge::setShowImages,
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
                        onFiles = { uris -> bridge.sendFiles(screen.host, screen.session, uris.map { context.outgoing(it) }) },
                        linkLost = state.hosts.firstOrNull { it.id == screen.host }?.status?.kind.let { it != null && it != molf.core.HostKind.CONNECTED },
                        activity = activityButton,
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
                    ShownPicture(bridge, screen)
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
            if (activityOpen) {
                ActivitySheet(state.activity, several, onAct = { entry, act ->
                    if (act == ActivityAct.PAIR_AGAIN) activityOpen = false
                    bridge.act(entry, act)
                }, onDismiss = { activityOpen = false })
            }
            // Over the keys in a terminal — Android puts a Snackbar above
            // what is at the bottom — and above the keyboard when it is up.
            SnackbarHost(
                snackbars,
                modifier = Modifier.align(Alignment.BottomCenter).imePadding()
                    .padding(bottom = if (state.screen is Screen.Terminal) 96.dp else 16.dp).testTag("snackbars"),
            ) { data ->
                Snackbar(data, containerColor = Ayu.text, contentColor = Ayu.bg, actionColor = androidx.compose.ui.graphics.Color(0xFF1A6FB0))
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
    onFiles: (List<android.net.Uri>) -> Unit,
    linkLost: Boolean,
    activity: @Composable () -> Unit,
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
        onFiles = onFiles,
        linkLost = linkLost,
        activity = activity,
        pictures = bridge.pictures::get,
    )
}

/// The viewer over the terminal (MB16), while the core says a picture of
/// this terminal is opened. What it draws is read here, in a function of
/// its own, as the terminal's frames are.
@Composable
private fun ShownPicture(bridge: CoreBridge, shown: Screen.Terminal) {
    val viewed by bridge.viewed.collectAsStateWithLifecycle()
    // Only over the terminal it was opened from: the core's last word may
    // still be of the session before.
    val picture = viewed?.takeIf { it.host == shown.host && it.session == shown.session } ?: return
    molf.app.ui.PictureViewerWindow(
        viewed = picture,
        pictures = bridge.pictures::get,
        actions = bridge.viewer,
        onBack = bridge::closePicture,
    )
}

/// The entries to pop up once (D342), as Snackbars: each taken off the
/// queue as it is asked for — the host keeps its own queue and shows one at
/// a time. A failure with Retry carries it and stays long; a note goes
/// soon. Whatever a Snackbar's button does is the entry's act, as in the
/// sheet; one that stays listed is still there after it goes.
@Composable
private fun Toasts(
    toasts: List<molf.core.ActivityEntry>,
    several: Boolean,
    host: SnackbarHostState,
    onShown: (molf.core.ActivityEntry) -> Unit,
    onAct: (molf.core.ActivityEntry, ActivityAct) -> Unit,
) {
    val next = toasts.firstOrNull() ?: return
    val scope = rememberCoroutineScope()
    val message = activityTitle(next, several)
    val act = next.acts.firstOrNull { it == ActivityAct.RETRY }
    val label = act?.let { actLabel(it) }
    LaunchedEffect(next.seq) {
        onShown(next)
        scope.launch {
            val duration = when {
                act != null -> SnackbarDuration.Long
                next.kind == ActivityKind.NOTE -> SnackbarDuration.Short
                else -> SnackbarDuration.Long
            }
            val result = host.showSnackbar(message, actionLabel = label, withDismissAction = act != null, duration = duration)
            if (result == SnackbarResult.ActionPerformed && act != null) onAct(next, act)
        }
    }
}
