package molf.app

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import molf.app.ui.TerminalActions
import molf.core.AgentDot
import molf.core.Core
import molf.core.CoreException
import molf.core.CoreInterface
import molf.core.ExtraKeyRow
import molf.core.HostInfo
import molf.core.Listener
import molf.core.ScreenSnapshot
import molf.core.ScrollPosition
import molf.core.SessionRow
import molf.core.Storage

/// Which screen is in front. One stack of at most two: the computers, and
/// what was opened from them.
sealed interface Screen {
    data object Hosts : Screen
    data class Sessions(val host: String) : Screen
    data object Pair : Screen
    data class Terminal(val host: String, val session: ULong) : Screen
}

enum class PairError { NotALink, Unreachable, Refused, Failed }

/// Everything the interface draws, as one value: the core's snapshots and
/// where the person is.
data class AppState(
    val hosts: List<HostInfo> = emptyList(),
    val sessions: Map<String, List<SessionRow>> = emptyMap(),
    val screen: Screen = Screen.Hosts,
    val pairing: Boolean = false,
    val pairError: PairError? = null,
    /// The copy of the screen of the session being shown, if any.
    val terminal: ScreenSnapshot? = null,
    val extraKeys: Map<String, List<ExtraKeyRow>> = emptyMap(),
    /// Hosts with voice input on (V8); a host not here has it off.
    val voice: Map<String, Boolean> = emptyMap(),
    val textLine: Boolean = false,
    /// A code the interface turns into words (D91); cleared once shown.
    val notice: String? = null,
    /// The session whose actions are up, and which step of them.
    val actions: ULong? = null,
    val renaming: ULong? = null,
    val stopping: ULong? = null,
    /// The list of sessions is in its reorder mode: rows are moved by
    /// their handles and neither open nor show their actions.
    val reordering: Boolean = false,
    /// The microphone is open, or the daemon is listening to what it heard.
    val dictation: Dictation? = null,
)

/// A dictation under way (MB12): its target, how long, how loud, and
/// whether it is at the service now.
data class Dictation(
    val host: String,
    val session: ULong,
    val seconds: Float = 0f,
    val level: Float = 0f,
    val transcribing: Boolean = false,
)

/// The core and the state it feeds. The core calls back on its own
/// threads; a StateFlow takes that, and Compose reads it on the main one.
///
/// The scopes and `makeCore` are for the JVM tests (layer 2): scopes that
/// run inline and a core that answers from a script, so what the bridge
/// does with each callback and each tap is checked without a daemon. The
/// app passes none of them.
class CoreBridge(
    storage: Storage,
    deviceName: String,
    private val scope: CoroutineScope = CoreScope,
    /// Everything a showing sends to its pty goes down one lane, in the
    /// order it happened: on the shared pool two keystrokes launched a
    /// moment apart ran on two threads, and under load the second reached
    /// the daemon first ("ehco" for "echo", seen on the emulator).
    private val pty: CoroutineScope = PtyScope,
    makeCore: (Storage, Listener) -> CoreInterface = { s, l -> Core(s, l, deviceName) },
) {
    private val _state = MutableStateFlow(AppState())
    val state: StateFlow<AppState> = _state

    private val listener = object : Listener {
        override fun hostsChanged() {
            _state.update { it.copy(hosts = core.hosts()) }
        }

        override fun sessionsChanged(host: String) {
            val sessions = core.sessions(host)
            _state.update { state ->
                // The session in front is gone — its process ended (DM10),
                // or the desk stopped it: there is nothing left to show, so
                // the list comes back, as the window's tab closes.
                val shown = state.screen
                val ended = shown is Screen.Terminal && shown.host == host && sessions.none { it.id == shown.session }
                state.copy(
                    sessions = state.sessions + (host to sessions),
                    hosts = core.hosts(),
                    screen = if (ended) Screen.Sessions(host) else shown,
                    terminal = if (ended) null else state.terminal,
                )
            }
        }

        override fun screenChanged(host: String, session: ULong) {
            val shown = _state.value.screen
            if (shown is Screen.Terminal && shown.host == host && shown.session == session) {
                val snapshot = core.screen(host, session)
                android.util.Log.i("molf", "screen changed: generation ${snapshot?.generation}")
                _state.update { it.copy(terminal = snapshot) }
            } else {
                android.util.Log.i("molf", "screen changed for a session not in front: $shown")
            }
        }

        override fun settingsChanged(host: String) {
            val rows = core.extraKeys(host)
            val voice = core.voiceEnabled(host)
            _state.update {
                it.copy(
                    extraKeys = if (rows != null) it.extraKeys + (host to rows) else it.extraKeys,
                    voice = it.voice + (host to voice),
                )
            }
        }

        override fun notice(host: String, code: String) {
            _state.update { it.copy(notice = code) }
        }

        override fun attention(host: String, session: ULong, name: String, state: AgentDot) {
            notifier?.show(host, session, name, state)
        }

        override fun attentionGone(host: String, session: ULong) {
            notifier?.retract(host, session)
        }

        override fun dictationDone(host: String, session: ULong, text: String, delivered: Boolean, failure: String) {
            val code = when {
                failure.isNotEmpty() -> failure
                text.isEmpty() -> "voice_nothing_heard"
                !delivered -> "voice_terminal_gone"
                else -> null
            }
            if (!delivered && text.isNotEmpty()) keep?.invoke(text)
            _state.update { it.copy(dictation = null, notice = code) }
        }
    }

    /// Where an undelivered dictation goes: the clipboard (V4).
    var keep: ((String) -> Unit)? = null

    private var recorder: Recorder? = null

    /// The microphone opens for the session in front (V1, V2); the
    /// interface has asked for the permission before this.
    fun startDictation(context: android.content.Context) {
        val shown = _state.value.screen as? Screen.Terminal ?: return
        // No key on screen without it; a call from elsewhere is still no.
        if (_state.value.voice[shown.host] != true) return
        if (_state.value.dictation != null) return
        core.dictationStart(shown.host, shown.session)
        _state.update { it.copy(dictation = Dictation(shown.host, shown.session)) }
        recorder = Recorder(context) { chunk ->
            val level = core.dictationFeed(chunk)
            val seconds = core.dictationSeconds()
            _state.update { s -> s.copy(dictation = s.dictation?.copy(seconds = seconds, level = level)) }
        }.also { it.start() }
    }

    /// The button again: stop and send (V1).
    fun stopDictation() {
        val current = _state.value.dictation ?: return
        recorder?.stop()
        recorder = null
        _state.update { it.copy(dictation = current.copy(transcribing = true, level = 0f)) }
        scope.launch { core.dictationStop() }
    }

    /// The cross: nothing is sent.
    fun discardDictation() {
        recorder?.stop()
        recorder = null
        core.dictationDiscard()
        _state.update { it.copy(dictation = null) }
    }

    /// Who posts the agents' notifications (MB9); none on the JVM.
    var notifier: Notifier? = null

    /// The showing's size, kept so a re-opened terminal starts at it.
    private var cells: Pair<Int, Int> = 40 to 20

    /// What the terminal screen does; the showing is the one in front.
    val terminal = object : TerminalActions {
        private fun shown(): Screen.Terminal? = _state.value.screen as? Screen.Terminal

        override fun resize(cols: Int, rows: Int) {
            cells = cols to rows
            val t = shown() ?: return
            pty.launch {
                if (_state.value.terminal == null) core.attach(t.host, t.session, cols.toUShort(), rows.toUShort())
                else core.resize(t.host, t.session, cols.toUShort(), rows.toUShort())
            }
        }

        override fun text(text: String) {
            val t = shown() ?: return
            pty.launch { core.text(t.host, t.session, text) }
        }

        override fun key(key: String, mods: Int, text: String?) {
            val t = shown() ?: return
            pty.launch { core.key(t.host, t.session, key, mods.toUByte(), text) }
        }

        override fun paste(text: String) {
            val t = shown() ?: return
            pty.launch { core.paste(t.host, t.session, text) }
        }

        // On the caller's thread, not the pty's queue: the answer is where
        // to draw this frame, and the call only sends.
        override fun scroll(rows: Float, col: Int, row: Int): ScrollPosition? {
            val t = shown() ?: return null
            return core.scroll(t.host, t.session, rows, col.toUShort(), row.toUShort())
        }

        override fun settle(): ScrollPosition? {
            val t = shown() ?: return null
            return core.scrollSettle(t.host, t.session)
        }
    }

    fun openTerminal(host: String, session: ULong) {
        _state.update { it.copy(screen = Screen.Terminal(host, session), terminal = null, textLine = false) }
        pty.launch {
            core.markSeen(host, session)
            // The view says its size as it lays out; until then the last
            // known one gets the first screen on its way.
            core.attach(host, session, cells.first.toUShort(), cells.second.toUShort())
        }
    }

    fun setTextLine(on: Boolean) = _state.update { it.copy(textLine = on) }

    // ---------------------------------------------------------------- managing (MB-4)

    private fun host(): String? = when (val screen = _state.value.screen) {
        is Screen.Sessions -> screen.host
        is Screen.Terminal -> screen.host
        else -> null
    }

    fun sessionRow(id: ULong): SessionRow? = host()?.let { h -> _state.value.sessions[h].orEmpty().firstOrNull { it.id == id } }

    /// A shell in the home of the host, then straight into it.
    fun newSession() {
        val host = host() ?: return
        scope.launch {
            try {
                val id = core.spawn(host, cells.first.toUShort(), cells.second.toUShort())
                openTerminal(host, id)
            } catch (e: CoreException) {
                _state.update { it.copy(notice = "failed") }
            }
        }
    }

    fun showActions(id: ULong?) = _state.update { it.copy(actions = id, renaming = null, stopping = null) }

    /// Into the reorder mode, from the bar or from a row's actions; out of
    /// it with Done or Back.
    fun reorderMode(on: Boolean) = _state.update { it.copy(reordering = on, actions = null) }
    fun showRename(id: ULong) = _state.update { it.copy(actions = null, renaming = id) }

    fun rename(id: ULong, name: String?) {
        val host = host() ?: return
        _state.update { it.copy(renaming = null) }
        scope.launch { core.rename(host, id, name) }
    }

    fun setPinned(id: ULong, pinned: Boolean) {
        val host = host() ?: return
        _state.update { it.copy(actions = null) }
        scope.launch { core.setPinned(host, id, pinned) }
    }

    /// A row dragged to `index` of the whole list, into the section
    /// `pinned` names (S3, D115). The list shows the daemon's answer.
    fun reorder(id: ULong, index: Int, pinned: Boolean) {
        val host = host() ?: return
        scope.launch { core.reorder(host, id, index.toUInt(), pinned) }
    }

    /// Stop asks first when an agent lives in the session (S2); a shell
    /// goes without a question.
    fun askStop(id: ULong) {
        val row = sessionRow(id)
        if (row?.agent != null) {
            _state.update { it.copy(actions = null, stopping = id) }
        } else {
            stop(id)
        }
    }

    fun stop(id: ULong) {
        val host = host() ?: return
        val shown = _state.value.screen
        _state.update { it.copy(actions = null, stopping = null) }
        if (shown is Screen.Terminal && shown.session == id) back()
        scope.launch { core.stopSession(host, id) }
    }

    fun noticeShown() = _state.update { it.copy(notice = null) }

    val core: CoreInterface = makeCore(storage, listener).also { it.initLogging() }

    fun start() = core.start()
    fun stop() = core.stop()
    fun foreground() = core.foreground()
    fun background() = core.background()
    fun networkChanged() = core.networkChanged()

    fun show(screen: Screen) = _state.update { it.copy(screen = screen, pairError = null, reordering = false) }

    fun back(): Boolean {
        if (_state.value.reordering) {
            reorderMode(false)
            return true
        }
        val screen = _state.value.screen
        when (screen) {
            Screen.Hosts -> return false
            is Screen.Terminal -> {
                scope.launch { core.detach(screen.host, screen.session) }
                _state.update { it.copy(screen = Screen.Sessions(screen.host), terminal = null) }
            }
            else -> show(Screen.Hosts)
        }
        return true
    }

    fun open(host: String) {
        _state.update { it.copy(screen = Screen.Sessions(host), sessions = it.sessions + (host to core.sessions(host))) }
    }

    fun forget(host: String) {
        scope.launch { core.forget(host) }
    }

    /// A link scanned, pasted or opened from outside. Blocking in the
    /// core, so off the main thread; the screen shows "Pairing…" meanwhile.
    fun pair(link: String) {
        _state.update { it.copy(pairing = true, pairError = null) }
        scope.launch {
            val outcome = try {
                Result.success(core.pair(link))
            } catch (e: CoreException) {
                Result.failure(e)
            }
            _state.update { state ->
                outcome.fold(
                    onSuccess = { host ->
                        state.copy(pairing = false, screen = Screen.Sessions(host), sessions = state.sessions + (host to core.sessions(host)))
                    },
                    onFailure = { error ->
                        val kind = when (error) {
                            is CoreException.NotAPairingLink -> PairError.NotALink
                            is CoreException.Unreachable -> PairError.Unreachable
                            is CoreException.PairingRefused -> PairError.Refused
                            else -> PairError.Failed
                        }
                        state.copy(pairing = false, screen = Screen.Pair, pairError = kind)
                    },
                )
            }
        }
    }

    private companion object {
        val CoreScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        // One task at a time, first come first served: the core only
        // enqueues what these send, so nothing waits here for the network.
        val PtyScope = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1))
    }
}
