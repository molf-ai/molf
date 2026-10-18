package molf.app

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import molf.app.ui.TerminalActions
import molf.core.AgentDot
import molf.core.Core
import molf.core.CoreException
import molf.core.CoreInterface
import molf.core.Current
import molf.core.ExtraKeyRow
import molf.core.HostInfo
import molf.core.Listener
import molf.core.Notice
import molf.core.RunsOn
import molf.core.ScreenSnapshot
import molf.core.ScrollPosition
import molf.core.SelectionSnapshot
import molf.core.SessionRow
import molf.core.Stop
import molf.core.Storage

/// Which screen is in front. One stack of at most two: home — the
/// sessions of the current host — and what was opened from it. There
/// is no screen of hosts: the current one is picked in home's bar
/// (D149).
sealed interface Screen {
    data object Home : Screen
    data object Pair : Screen
    data object Settings : Screen
    data class Terminal(val host: String, val session: ULong) : Screen
}

enum class PairError { NotALink, Unreachable, Refused, Failed }

/// A session on its host: what a dialog about a row is about, now that
/// home may show rows of several.
data class SessionId(val host: String, val id: ULong)

/// A Stop the person is asked about (S2): the session, and the process in
/// it the question is about — a yes ends that one, not a shell that
/// replaced it meanwhile.
data class Stopping(val session: SessionId, val incarnation: UInt)

/// Everything the interface draws, as one value: the core's snapshots and
/// where the person is.
data class AppState(
    val hosts: List<HostInfo> = emptyList(),
    val sessions: Map<String, List<SessionRow>> = emptyMap(),
    /// What home shows, as the core decided (D149); none only while
    /// nothing is paired.
    val current: Current? = null,
    /// The hosts a new session can open on (S5), as the core says.
    val targets: List<String> = emptyList(),
    val screen: Screen = Screen.Home,
    val pairing: Boolean = false,
    val pairError: PairError? = null,
    val extraKeys: Map<String, List<ExtraKeyRow>> = emptyMap(),
    /// Hosts whose sessions a dictation can go into: some host would
    /// hear it (D203, V8). Asked of the core when hosts or their settings
    /// move, not while drawing.
    val hearing: Set<String> = emptySet(),
    /// The line under Runs on in Settings, as the core decides it (D255);
    /// none while there is nothing to choose from, and then no row.
    val runsOn: RunsOn? = null,
    /// "All hosts" is offered: the rule the core keeps what home
    /// shows by (D149).
    val allHosts: Boolean = false,
    val textLine: Boolean = false,
    /// What the core told, for the interface to put in words (D91);
    /// cleared once shown.
    val notice: Notice? = null,
    /// The host whose daemon the notice is about, by name — only while
    /// there are several (D258), as the core says.
    val noticeOn: String? = null,
    /// The session whose name is being edited, or whose stop is being
    /// asked about. The menu before them is the row's own.
    val renaming: SessionId? = null,
    val stopping: Stopping? = null,
    /// The microphone is open, or the daemon is listening to what it heard.
    val dictation: Dictation? = null,
)

/// The copy of the screen of the session the terminal shows, with the
/// session it is of: `screen` is null until the first picture arrives.
/// Apart from [AppState], which would otherwise change with every frame of
/// the terminal and redraw every screen with it; only the terminal reads
/// this. It is also where the session in front is decided for a picture:
/// one arriving for another session is dropped in the same `update`.
data class Frame(val host: String, val session: ULong, val screen: ScreenSnapshot? = null)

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
    /// Renames, pins, moves, stops and forgets go down a lane of their
    /// own, in order: on the shared pool a rename and its reset a moment
    /// apart could reach the daemon the other way round. Not the pty's:
    /// a keystroke does not wait behind them.
    private val control: CoroutineScope = ControlScope,
    /// The current host as an earlier build kept it, in the app's
    /// preferences: taken over once by the core, which keeps it since
    /// (D239).
    private val formerCurrent: String? = null,
    makeCore: (Storage, Listener) -> CoreInterface = { s, l -> Core(s, l, deviceName) },
) {
    private val _state = MutableStateFlow(AppState())
    val state: StateFlow<AppState> = _state

    private val _frame = MutableStateFlow<Frame?>(null)
    val frame: StateFlow<Frame?> = _frame

    /// The state with `hosts` in it, and what home shows as the core
    /// decides it from `wanted` (D149): a forgotten current gives way.
    /// What is kept per host goes with a host no longer paired: a host
    /// forgotten and paired again starts from its fresh list, not the one
    /// it had; a new one gets its key rows once.
    private fun withHosts(state: AppState, hosts: List<HostInfo>, wanted: Current? = state.current): AppState {
        val current = core.current(wanted)
        val shown = when (current) {
            is Current.All -> hosts.map { it.id }
            is Current.Host -> listOf(current.id)
            null -> emptyList()
        }
        val paired = hosts.mapTo(HashSet()) { it.id }
        val kept = state.sessions.filterKeys { it in paired }
        val sessions = kept + shown.filter { it !in kept }.associateWith { core.sessions(it) }
        return state.copy(
            hosts = hosts,
            current = current,
            targets = core.spawnTargets(),
            allHosts = core.allStands(),
            runsOn = core.runsOn(),
            sessions = sessions,
            extraKeys = hosts.associate { it.id to (state.extraKeys[it.id] ?: core.extraKeys(it.id)) },
            hearing = state.hearing.filterTo(HashSet()) { it in paired },
        )
    }

    /// The hosts into whose sessions a dictation would be heard (D203).
    private fun hearing(hosts: List<HostInfo>): Set<String> =
        hosts.mapNotNullTo(HashSet()) { host -> host.id.takeIf { core.dictationHost(it) != null } }

    private val listener = object : Listener {
        override fun hostsChanged() {
            val hosts = core.hosts()
            val hearing = hearing(hosts)
            _state.update { withHosts(it, hosts).copy(hearing = hearing) }
        }

        override fun sessionsChanged(host: String) {
            val sessions = core.sessions(host)
            val hosts = core.hosts()
            _state.update { state ->
                // The session in front is gone — its process ended (DM10),
                // or the desk stopped it: there is nothing left to show, so
                // the list comes back, as the window's tab closes.
                val shown = state.screen
                val ended = shown is Screen.Terminal && shown.host == host && sessions.none { it.id == shown.session }
                withHosts(
                    state.copy(
                        sessions = state.sessions + (host to sessions),
                        screen = if (ended) Screen.Home else shown,
                    ),
                    hosts,
                )
            }
            _frame.update { f -> if (f != null && f.host == host && sessions.none { it.id == f.session }) null else f }
        }

        override fun screenChanged(host: String, session: ULong) {
            // A first look saves the core a call for a session not in
            // front; the decision is the `update` below, against the frame
            // as it is then: a terminal opened meanwhile has replaced it,
            // and a picture of the session before is not its.
            val before = _frame.value
            if (before == null || before.host != host || before.session != session) return
            val snapshot = core.screen(host, session)
            _frame.update { f -> if (f != null && f.host == host && f.session == session) f.copy(screen = snapshot) else f }
        }

        // The phone draws no chat yet; the core holds it ready (D292).
        override fun chatChanged(host: String, session: ULong) {}

        // Nor the host's accounts: the core holds them ready (D341).
        override fun accountsChanged(host: String) {}

        override fun settingsChanged(host: String) {
            val rows = core.extraKeys(host)
            // Voice on or off here may change who hears a dictation
            // everywhere (D203), and whether there is a choice (D255).
            val hosts = core.hosts()
            val hearing = hearing(hosts)
            _state.update {
                it.copy(
                    hosts = hosts,
                    extraKeys = it.extraKeys + (host to rows),
                    hearing = hearing,
                    runsOn = core.runsOn(),
                )
            }
        }

        override fun notice(host: String, notice: Notice) {
            _state.update { it.copy(notice = notice, noticeOn = null) }
        }

        override fun attention(host: String, session: ULong, name: String, state: AgentDot) {
            notifier?.show(host, session, name, state)
        }

        override fun attentionGone(host: String, session: ULong) {
            notifier?.retract(host, session)
        }

        override fun dictationDone(host: String, session: ULong, text: String, delivered: Boolean, notice: Notice?, daemonOn: String?) {
            if (!delivered && text.isNotEmpty()) keep?.invoke(text)
            _state.update { it.copy(dictation = null, notice = notice, noticeOn = daemonOn) }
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
        if (!canDictate(shown.host)) return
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

    /// Whether a dictation into a session of `host` would be heard by
    /// some host (D203): the core's rule, asked again at the tap.
    private fun canDictate(host: String): Boolean = core.dictationHost(host) != null

    /// Runs on in the phone's settings (D214), or Automatic with `null`.
    /// On the control lane: two choices in a row are kept in that order.
    fun setVoiceHost(host: String?) {
        control.launch { core.setVoiceHost(host) }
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
                // A picture of this very session: it is attached. One of
                // the session before, or none yet, is not.
                val f = _frame.value
                if (f?.screen != null && f.host == t.host && f.session == t.session) {
                    core.resize(t.host, t.session, cols.toUShort(), rows.toUShort())
                } else {
                    core.attach(t.host, t.session, cols.toUShort(), rows.toUShort())
                }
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

        override fun extraKey(name: String, mods: Int) {
            val t = shown() ?: return
            pty.launch { core.extraKey(t.host, t.session, name, mods.toUByte()) }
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

        // The selection is the core's; these only take a lock there, so
        // they answer on the caller's thread, in time for its frame.
        override fun selectWord(col: Float, row: ULong): SelectionSnapshot? {
            val t = shown() ?: return null
            return core.selectWord(t.host, t.session, col, row)
        }

        override fun selectExtend(col: Float, row: ULong): SelectionSnapshot? {
            val t = shown() ?: return null
            return core.selectExtend(t.host, t.session, col, row)
        }

        override fun selectHold(end: Boolean): SelectionSnapshot? {
            val t = shown() ?: return null
            return core.selectHold(t.host, t.session, end)
        }

        override fun selectClear() {
            val t = shown() ?: return
            core.selectClear(t.host, t.session)
        }

        override fun selection(): SelectionSnapshot? {
            val t = shown() ?: return null
            return core.selection(t.host, t.session)
        }

        // The selection ends here and now; the daemon is asked for its
        // text and waited for off the interface's thread.
        override fun copy(done: (String?) -> Unit) {
            val t = shown() ?: return done(null)
            val read = core.selectionTake(t.host, t.session) ?: return done(null)
            scope.launch { done(core.selectionText(t.host, t.session, read)) }
        }
    }

    fun openTerminal(host: String, session: ULong) {
        // The frame first: from here on a picture of the session before is
        // dropped, before the screen even says it changed.
        _frame.value = Frame(host, session)
        _state.update { it.copy(screen = Screen.Terminal(host, session), textLine = false) }
        pty.launch {
            core.markSeen(host, session)
            // The view says its size as it lays out; until then the last
            // known one gets the first screen on its way.
            core.attach(host, session, cells.first.toUShort(), cells.second.toUShort())
        }
    }

    fun setTextLine(on: Boolean) = _state.update { it.copy(textLine = on) }

    // ---------------------------------------------------------------- managing (MB-4)

    /// The host a new session goes to without asking: the one shown.
    private fun host(): String? = when (val screen = _state.value.screen) {
        is Screen.Terminal -> screen.host
        else -> (_state.value.current as? Current.Host)?.id
    }

    fun sessionRow(ref: SessionId): SessionRow? = _state.value.sessions[ref.host].orEmpty().firstOrNull { it.id == ref.id }

    /// A shell in the home of `host` — the one shown when none is named —
    /// then straight into it. A failure the core has told already.
    fun newSession(on: String? = null) {
        val host = on ?: host() ?: return
        scope.launch {
            try {
                val id = core.spawn(host, cells.first.toUShort(), cells.second.toUShort())
                openTerminal(host, id)
            } catch (e: CoreException) {
                // Nothing to add: the notice came from the core.
            }
        }
    }

    /// The rename or stop dialog goes away with nothing done.
    fun dismissDialog() = _state.update { it.copy(renaming = null, stopping = null) }

    fun showRename(host: String, id: ULong) = _state.update { it.copy(renaming = SessionId(host, id), stopping = null) }

    fun rename(host: String, id: ULong, name: String?) {
        _state.update { it.copy(renaming = null) }
        control.launch { core.rename(host, id, name) }
    }

    fun setPinned(host: String, id: ULong, pinned: Boolean) {
        control.launch { core.setPinned(host, id, pinned) }
    }

    /// A row dragged to `index` of its host's list, into the section
    /// `pinned` names (S3, D115). The list shows the daemon's answer.
    fun reorder(host: String, id: ULong, index: Int, pinned: Boolean) {
        control.launch { core.reorder(host, id, index.toUInt(), pinned) }
    }

    /// Stop, as the core answers it (S2): a question first when an agent
    /// ends with the session, otherwise at once; nothing for one gone.
    fun askStop(host: String, id: ULong) {
        when (val stop = core.stopOf(host, id)) {
            is Stop.Ask -> _state.update { it.copy(renaming = null, stopping = Stopping(SessionId(host, id), stop.incarnation)) }
            is Stop.Kill -> stopSession(host, id, stop.incarnation)
            null -> {}
        }
    }

    /// Ends this incarnation of the session: the one the person saw.
    fun stopSession(host: String, id: ULong, incarnation: UInt) {
        val shown = _state.value.screen
        _state.update { it.copy(stopping = null) }
        if (shown is Screen.Terminal && shown.host == host && shown.session == id) back()
        control.launch { core.stopSession(host, id, incarnation) }
    }

    fun noticeShown() = _state.update { it.copy(notice = null, noticeOn = null) }

    val core: CoreInterface = makeCore(storage, listener).also { it.initLogging() }

    // The paired hosts are known before any connection: without them
    // the first frame would be the first-launch screen, flashing by.
    init {
        val hosts = core.hosts()
        // An earlier build's choice, if there is one, is asked for once;
        // otherwise the core opens on the one it kept.
        _state.update { withHosts(it, hosts, formerCurrent?.let { id -> Current.Host(id) }) }
        // Kept by the core between launches: the app opens on it (D149).
        // Written from the state, by one collector: not from inside
        // `update`, whose function runs again when another update wins the
        // race, nor as a launch per change, whose order the IO pool does not
        // keep — after a quick A → B → A the core could keep B.
        scope.launch {
            state.map { it.current }.distinctUntilChanged().collect { current ->
                if (current != null) core.setCurrent(current)
            }
        }
    }

    fun foreground() = core.foreground()
    fun background() = core.background()
    fun networkChanged() = core.networkChanged()

    /// Try again under the host (D250): a try now, as the window's.
    fun retry(host: String) = core.retryHost(host)

    fun show(screen: Screen) = _state.update { it.copy(screen = screen, pairError = null) }

    /// Home is the bottom of the stack: Back there leaves the app.
    fun back(): Boolean {
        val screen = _state.value.screen
        when (screen) {
            Screen.Home -> return false
            is Screen.Terminal -> {
                // Down the pty's lane, as its attach went: Back and the
                // same row again must not detach after attaching.
                pty.launch { core.detach(screen.host, screen.session) }
                _frame.value = null
                _state.update { it.copy(screen = Screen.Home) }
            }
            Screen.Pair, Screen.Settings -> show(Screen.Home)
        }
        return true
    }

    /// Another host picked in home's bar, or all of them; kept for the
    /// next launch.
    fun choose(current: Current) {
        _state.update { withHosts(it, it.hosts, wanted = current) }
    }

    /// An agent's notification tapped: its session, on its host, which
    /// becomes the current one — Back from the terminal lands among that
    /// host's sessions (D149).
    fun openFromNotification(host: String, session: ULong) {
        if (_state.value.hosts.none { it.id == host }) return
        val shown = _state.value.screen
        if (shown is Screen.Terminal) {
            if (shown.host == host && shown.session == session) return
            pty.launch { core.detach(shown.host, shown.session) }
        }
        choose(Current.Host(host))
        openTerminal(host, session)
    }

    fun forget(host: String) {
        control.launch { core.forget(host) }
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
                        withHosts(state.copy(pairing = false, screen = Screen.Home), core.hosts(), wanted = Current.Host(host))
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
        // A lane of its own, one at a time: the order of the person's
        // changes is kept, and input does not wait behind them.
        val ControlScope = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1))
    }
}
