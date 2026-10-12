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
import molf.core.ComputerInfo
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
/// sessions of the current computer — and what was opened from it. There
/// is no screen of computers: the current one is picked in home's bar
/// (D149).
sealed interface Screen {
    data object Home : Screen
    data object Pair : Screen
    data object Settings : Screen
    data class Terminal(val computer: String, val session: ULong) : Screen
}

enum class PairError { NotALink, Unreachable, Refused, Failed }

/// A session on its computer: what a dialog about a row is about, now that
/// home may show rows of several.
data class SessionId(val computer: String, val id: ULong)

/// A Stop the person is asked about (S2): the session, and the process in
/// it the question is about — a yes ends that one, not a shell that
/// replaced it meanwhile.
data class Stopping(val session: SessionId, val incarnation: UInt)

/// Everything the interface draws, as one value: the core's snapshots and
/// where the person is.
data class AppState(
    val computers: List<ComputerInfo> = emptyList(),
    val sessions: Map<String, List<SessionRow>> = emptyMap(),
    /// What home shows, as the core decided (D149); none only while
    /// nothing is paired.
    val current: Current? = null,
    /// The computers a new session can open on (S5), as the core says.
    val targets: List<String> = emptyList(),
    val screen: Screen = Screen.Home,
    val pairing: Boolean = false,
    val pairError: PairError? = null,
    val extraKeys: Map<String, List<ExtraKeyRow>> = emptyMap(),
    /// Computers whose sessions a dictation can go into: some computer would
    /// hear it (D203, V8). Asked of the core when computers or their settings
    /// move, not while drawing.
    val hearing: Set<String> = emptySet(),
    /// The line under Runs on in Settings, as the core decides it (D255);
    /// none while there is nothing to choose from, and then no row.
    val runsOn: RunsOn? = null,
    /// "All computers" is offered: the rule the core keeps what home
    /// shows by (D149).
    val allComputers: Boolean = false,
    val textLine: Boolean = false,
    /// What the core told, for the interface to put in words (D91);
    /// cleared once shown.
    val notice: Notice? = null,
    /// The computer whose daemon the notice is about, by name — only while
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
data class Frame(val computer: String, val session: ULong, val screen: ScreenSnapshot? = null)

/// A dictation under way (MB12): its target, how long, how loud, and
/// whether it is at the service now.
data class Dictation(
    val computer: String,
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
    /// The current computer as an earlier build kept it, in the app's
    /// preferences: taken over once by the core, which keeps it since
    /// (D239).
    private val formerCurrent: String? = null,
    makeCore: (Storage, Listener) -> CoreInterface = { s, l -> Core(s, l, deviceName) },
) {
    private val _state = MutableStateFlow(AppState())
    val state: StateFlow<AppState> = _state

    private val _frame = MutableStateFlow<Frame?>(null)
    val frame: StateFlow<Frame?> = _frame

    /// The state with `computers` in it, and what home shows as the core
    /// decides it from `wanted` (D149): a forgotten current gives way.
    /// What is kept per computer goes with a computer no longer paired: a computer
    /// forgotten and paired again starts from its fresh list, not the one
    /// it had; a new one gets its key rows once.
    private fun withComputers(state: AppState, computers: List<ComputerInfo>, wanted: Current? = state.current): AppState {
        val current = core.current(wanted)
        val shown = when (current) {
            is Current.All -> computers.map { it.id }
            is Current.Computer -> listOf(current.id)
            null -> emptyList()
        }
        val paired = computers.mapTo(HashSet()) { it.id }
        val kept = state.sessions.filterKeys { it in paired }
        val sessions = kept + shown.filter { it !in kept }.associateWith { core.sessions(it) }
        return state.copy(
            computers = computers,
            current = current,
            targets = core.spawnTargets(),
            allComputers = core.allStands(),
            runsOn = core.runsOn(),
            sessions = sessions,
            extraKeys = computers.associate { it.id to (state.extraKeys[it.id] ?: core.extraKeys(it.id)) },
            hearing = state.hearing.filterTo(HashSet()) { it in paired },
        )
    }

    /// The computers into whose sessions a dictation would be heard (D203).
    private fun hearing(computers: List<ComputerInfo>): Set<String> =
        computers.mapNotNullTo(HashSet()) { computer -> computer.id.takeIf { core.dictationComputer(it) != null } }

    private val listener = object : Listener {
        override fun computersChanged() {
            val computers = core.computers()
            val hearing = hearing(computers)
            _state.update { withComputers(it, computers).copy(hearing = hearing) }
        }

        override fun sessionsChanged(computer: String) {
            val sessions = core.sessions(computer)
            val computers = core.computers()
            _state.update { state ->
                // The session in front is gone — its process ended (DM10),
                // or the desk stopped it: there is nothing left to show, so
                // the list comes back, as the window's tab closes.
                val shown = state.screen
                val ended = shown is Screen.Terminal && shown.computer == computer && sessions.none { it.id == shown.session }
                withComputers(
                    state.copy(
                        sessions = state.sessions + (computer to sessions),
                        screen = if (ended) Screen.Home else shown,
                    ),
                    computers,
                )
            }
            _frame.update { f -> if (f != null && f.computer == computer && sessions.none { it.id == f.session }) null else f }
        }

        override fun screenChanged(computer: String, session: ULong) {
            // A first look saves the core a call for a session not in
            // front; the decision is the `update` below, against the frame
            // as it is then: a terminal opened meanwhile has replaced it,
            // and a picture of the session before is not its.
            val before = _frame.value
            if (before == null || before.computer != computer || before.session != session) return
            val snapshot = core.screen(computer, session)
            _frame.update { f -> if (f != null && f.computer == computer && f.session == session) f.copy(screen = snapshot) else f }
        }

        override fun settingsChanged(computer: String) {
            val rows = core.extraKeys(computer)
            // Voice on or off here may change who hears a dictation
            // everywhere (D203), and whether there is a choice (D255).
            val computers = core.computers()
            val hearing = hearing(computers)
            _state.update {
                it.copy(
                    computers = computers,
                    extraKeys = it.extraKeys + (computer to rows),
                    hearing = hearing,
                    runsOn = core.runsOn(),
                )
            }
        }

        override fun notice(computer: String, notice: Notice) {
            _state.update { it.copy(notice = notice, noticeOn = null) }
        }

        override fun attention(computer: String, session: ULong, name: String, state: AgentDot) {
            notifier?.show(computer, session, name, state)
        }

        override fun attentionGone(computer: String, session: ULong) {
            notifier?.retract(computer, session)
        }

        override fun dictationDone(computer: String, session: ULong, text: String, delivered: Boolean, notice: Notice?, daemonOn: String?) {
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
        if (!canDictate(shown.computer)) return
        if (_state.value.dictation != null) return
        core.dictationStart(shown.computer, shown.session)
        _state.update { it.copy(dictation = Dictation(shown.computer, shown.session)) }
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

    /// Whether a dictation into a session of `computer` would be heard by
    /// some computer (D203): the core's rule, asked again at the tap.
    private fun canDictate(computer: String): Boolean = core.dictationComputer(computer) != null

    /// Runs on in the phone's settings (D214), or Automatic with `null`.
    /// On the control lane: two choices in a row are kept in that order.
    fun setVoiceComputer(computer: String?) {
        control.launch { core.setVoiceComputer(computer) }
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
                if (f?.screen != null && f.computer == t.computer && f.session == t.session) {
                    core.resize(t.computer, t.session, cols.toUShort(), rows.toUShort())
                } else {
                    core.attach(t.computer, t.session, cols.toUShort(), rows.toUShort())
                }
            }
        }

        override fun text(text: String) {
            val t = shown() ?: return
            pty.launch { core.text(t.computer, t.session, text) }
        }

        override fun key(key: String, mods: Int, text: String?) {
            val t = shown() ?: return
            pty.launch { core.key(t.computer, t.session, key, mods.toUByte(), text) }
        }

        override fun extraKey(name: String, mods: Int) {
            val t = shown() ?: return
            pty.launch { core.extraKey(t.computer, t.session, name, mods.toUByte()) }
        }

        override fun paste(text: String) {
            val t = shown() ?: return
            pty.launch { core.paste(t.computer, t.session, text) }
        }

        // On the caller's thread, not the pty's queue: the answer is where
        // to draw this frame, and the call only sends.
        override fun scroll(rows: Float, col: Int, row: Int): ScrollPosition? {
            val t = shown() ?: return null
            return core.scroll(t.computer, t.session, rows, col.toUShort(), row.toUShort())
        }

        override fun settle(): ScrollPosition? {
            val t = shown() ?: return null
            return core.scrollSettle(t.computer, t.session)
        }

        // The selection is the core's; these only take a lock there, so
        // they answer on the caller's thread, in time for its frame.
        override fun selectWord(col: Float, row: ULong): SelectionSnapshot? {
            val t = shown() ?: return null
            return core.selectWord(t.computer, t.session, col, row)
        }

        override fun selectExtend(col: Float, row: ULong): SelectionSnapshot? {
            val t = shown() ?: return null
            return core.selectExtend(t.computer, t.session, col, row)
        }

        override fun selectHold(end: Boolean): SelectionSnapshot? {
            val t = shown() ?: return null
            return core.selectHold(t.computer, t.session, end)
        }

        override fun selectClear() {
            val t = shown() ?: return
            core.selectClear(t.computer, t.session)
        }

        override fun selection(): SelectionSnapshot? {
            val t = shown() ?: return null
            return core.selection(t.computer, t.session)
        }

        // The selection ends here and now; the daemon is asked for its
        // text and waited for off the interface's thread.
        override fun copy(done: (String?) -> Unit) {
            val t = shown() ?: return done(null)
            val read = core.selectionTake(t.computer, t.session) ?: return done(null)
            scope.launch { done(core.selectionText(t.computer, t.session, read)) }
        }
    }

    fun openTerminal(computer: String, session: ULong) {
        // The frame first: from here on a picture of the session before is
        // dropped, before the screen even says it changed.
        _frame.value = Frame(computer, session)
        _state.update { it.copy(screen = Screen.Terminal(computer, session), textLine = false) }
        pty.launch {
            core.markSeen(computer, session)
            // The view says its size as it lays out; until then the last
            // known one gets the first screen on its way.
            core.attach(computer, session, cells.first.toUShort(), cells.second.toUShort())
        }
    }

    fun setTextLine(on: Boolean) = _state.update { it.copy(textLine = on) }

    // ---------------------------------------------------------------- managing (MB-4)

    /// The computer a new session goes to without asking: the one shown.
    private fun computer(): String? = when (val screen = _state.value.screen) {
        is Screen.Terminal -> screen.computer
        else -> (_state.value.current as? Current.Computer)?.id
    }

    fun sessionRow(ref: SessionId): SessionRow? = _state.value.sessions[ref.computer].orEmpty().firstOrNull { it.id == ref.id }

    /// A shell in the home of `computer` — the one shown when none is named —
    /// then straight into it. A failure the core has told already.
    fun newSession(on: String? = null) {
        val computer = on ?: computer() ?: return
        scope.launch {
            try {
                val id = core.spawn(computer, cells.first.toUShort(), cells.second.toUShort())
                openTerminal(computer, id)
            } catch (e: CoreException) {
                // Nothing to add: the notice came from the core.
            }
        }
    }

    /// The rename or stop dialog goes away with nothing done.
    fun dismissDialog() = _state.update { it.copy(renaming = null, stopping = null) }

    fun showRename(computer: String, id: ULong) = _state.update { it.copy(renaming = SessionId(computer, id), stopping = null) }

    fun rename(computer: String, id: ULong, name: String?) {
        _state.update { it.copy(renaming = null) }
        control.launch { core.rename(computer, id, name) }
    }

    fun setPinned(computer: String, id: ULong, pinned: Boolean) {
        control.launch { core.setPinned(computer, id, pinned) }
    }

    /// A row dragged to `index` of its computer's list, into the section
    /// `pinned` names (S3, D115). The list shows the daemon's answer.
    fun reorder(computer: String, id: ULong, index: Int, pinned: Boolean) {
        control.launch { core.reorder(computer, id, index.toUInt(), pinned) }
    }

    /// Stop, as the core answers it (S2): a question first when an agent
    /// ends with the session, otherwise at once; nothing for one gone.
    fun askStop(computer: String, id: ULong) {
        when (val stop = core.stopOf(computer, id)) {
            is Stop.Ask -> _state.update { it.copy(renaming = null, stopping = Stopping(SessionId(computer, id), stop.incarnation)) }
            is Stop.Kill -> stopSession(computer, id, stop.incarnation)
            null -> {}
        }
    }

    /// Ends this incarnation of the session: the one the person saw.
    fun stopSession(computer: String, id: ULong, incarnation: UInt) {
        val shown = _state.value.screen
        _state.update { it.copy(stopping = null) }
        if (shown is Screen.Terminal && shown.computer == computer && shown.session == id) back()
        control.launch { core.stopSession(computer, id, incarnation) }
    }

    fun noticeShown() = _state.update { it.copy(notice = null, noticeOn = null) }

    val core: CoreInterface = makeCore(storage, listener).also { it.initLogging() }

    // The paired computers are known before any connection: without them
    // the first frame would be the first-launch screen, flashing by.
    init {
        val computers = core.computers()
        // An earlier build's choice, if there is one, is asked for once;
        // otherwise the core opens on the one it kept.
        _state.update { withComputers(it, computers, formerCurrent?.let { id -> Current.Computer(id) }) }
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

    /// The core's lines, all of them: not one session's (`stopSession`).
    fun startCore() = core.start()
    fun stopCore() = core.stop()
    fun foreground() = core.foreground()
    fun background() = core.background()
    fun networkChanged() = core.networkChanged()

    /// Try again under the computer (D250): a try now, as the window's.
    fun retry(computer: String) = core.retryComputer(computer)

    fun show(screen: Screen) = _state.update { it.copy(screen = screen, pairError = null) }

    /// Home is the bottom of the stack: Back there leaves the app.
    fun back(): Boolean {
        val screen = _state.value.screen
        when (screen) {
            Screen.Home -> return false
            is Screen.Terminal -> {
                // Down the pty's lane, as its attach went: Back and the
                // same row again must not detach after attaching.
                pty.launch { core.detach(screen.computer, screen.session) }
                _frame.value = null
                _state.update { it.copy(screen = Screen.Home) }
            }
            Screen.Pair, Screen.Settings -> show(Screen.Home)
        }
        return true
    }

    /// Another computer picked in home's bar, or all of them; kept for the
    /// next launch.
    fun choose(current: Current) {
        _state.update { withComputers(it, it.computers, wanted = current) }
    }

    /// An agent's notification tapped: its session, on its computer, which
    /// becomes the current one — Back from the terminal lands among that
    /// computer's sessions (D149).
    fun openFromNotification(computer: String, session: ULong) {
        if (_state.value.computers.none { it.id == computer }) return
        val shown = _state.value.screen
        if (shown is Screen.Terminal) {
            if (shown.computer == computer && shown.session == session) return
            pty.launch { core.detach(shown.computer, shown.session) }
        }
        choose(Current.Computer(computer))
        openTerminal(computer, session)
    }

    fun forget(computer: String) {
        control.launch { core.forget(computer) }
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
                    onSuccess = { computer ->
                        withComputers(state.copy(pairing = false, screen = Screen.Home), core.computers(), wanted = Current.Computer(computer))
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
