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
import molf.core.ActivityAct
import molf.core.ActivityEntry
import molf.core.AgentRow
import molf.core.CellSize
import molf.core.Grid
import molf.core.NoticeRow
import molf.core.Core
import molf.core.CoreException
import molf.core.CoreInterface
import molf.core.ExtraKeyRow
import molf.core.HostInfo
import molf.core.Listener
import molf.core.RunsOn
import molf.core.ScreenSnapshot
import molf.core.ScrollPosition
import molf.core.SelectionSnapshot
import molf.core.SessionRow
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
data class Stopping(val session: SessionId, val incarnation: UInt, val program: String)

/// Everything the interface draws, as one value: the core's snapshots and
/// where the person is.
data class AppState(
    val hosts: List<HostInfo> = emptyList(),
    val sessions: Map<String, List<SessionRow>> = emptyMap(),
    /// The host home shows, as the core decided (D149); none only while
    /// nothing is paired.
    val current: String? = null,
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
    val textLine: Boolean = false,
    /// Everything molf tells the person beside a terminal, most urgent
    /// first (D342): the icon in the bar and its sheet draw it.
    val activity: List<ActivityEntry> = emptyList(),
    /// The number of that list: one told later with a lower number is
    /// older, and is dropped.
    val activityRevision: ULong = 0u,
    /// Entries to pop up once as Snackbars, oldest first; each leaves the
    /// queue as its Snackbar is asked for.
    val toasts: List<ActivityEntry> = emptyList(),
    /// The session whose name is being edited, or whose stop is being
    /// asked about. The menu before them is the row's own.
    val renaming: SessionId? = null,
    val stopping: Stopping? = null,
    /// The microphone is open, or the daemon is listening to what it heard.
    val dictation: Dictation? = null,
    /// Files shared to molf from another app, waiting for the person to
    /// pick their session in the Send to sheet.
    val sharing: List<Outgoing>? = null,
    /// The session opened last: first in the Send to sheet.
    val lastOpened: SessionId? = null,
    /// Whether the terminals show the pictures programs draw (MB15): the
    /// phone's switch in Settings, kept by the core.
    val showImages: Boolean = true,
)

/// A file on its way to a session (D315): what the interface read of it —
/// its name and size, `-1` when the provider would not say — and how to
/// open it, every time anew: the core's Retry reads it again. `preview` is
/// a small picture of it for the Send to sheet, where the provider has one.
data class Outgoing(
    val name: String,
    val size: Long,
    val preview: (() -> android.graphics.Bitmap?)? = null,
    val open: () -> java.io.InputStream?,
)

/// An [Outgoing] as the core reads it (D343): opened anew on each of the
/// core's tries, read in pieces on its thread. A provider that would not
/// say the size is read whole first.
internal class OutgoingSource(private val file: Outgoing) : molf.core.OutgoingFile {
    @Volatile private var stream: java.io.InputStream? = null

    override fun name(): String = file.name

    override fun open(): ULong? {
        finished()
        val opened = try {
            file.open()
        } catch (e: Exception) {
            null
        } ?: return null
        if (file.size >= 0) {
            stream = opened
            return file.size.toULong()
        }
        val bytes = try {
            opened.use { it.readBytes() }
        } catch (e: java.io.IOException) {
            return null
        }
        stream = java.io.ByteArrayInputStream(bytes)
        return bytes.size.toULong()
    }

    override fun read(max: UInt): ByteArray {
        val from = stream ?: return ByteArray(0)
        val buffer = ByteArray(max.toInt())
        val n = try {
            from.read(buffer)
        } catch (e: java.io.IOException) {
            -1
        }
        return if (n <= 0) ByteArray(0) else buffer.copyOf(n)
    }

    override fun finished() {
        try {
            stream?.close()
        } catch (e: java.io.IOException) {
            // Nothing more is read from it either way.
        }
        stream = null
    }
}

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
    /// Renames, moves, stops and forgets go down a lane of their
    /// own, in order: on the shared pool a rename and its reset a moment
    /// apart could reach the daemon the other way round. Not the pty's:
    /// a keystroke does not wait behind them.
    private val control: CoroutineScope = ControlScope,
    /// Files are handed to the core down a lane of their own (D315).
    private val filesLane: CoroutineScope = FilesScope,
    /// Pictures are decoded off every lane above and off the main thread
    /// (MB15): a screenshot is a moment of work on a core of its own.
    decoding: CoroutineScope = DecodeScope,
    makeCore: (Storage, Listener) -> CoreInterface = { s, l -> Core(s, l, deviceName) },
) {
    private val _state = MutableStateFlow(AppState())
    val state: StateFlow<AppState> = _state

    private val _frame = MutableStateFlow<Frame?>(null)
    val frame: StateFlow<Frame?> = _frame

    /// The bitmaps of the pictures the screens draw (MB15).
    val pictures = Pictures(decoding)

    /// The picture opened in the viewer (MB16) and what the viewer draws
    /// of it, as the core last said; `null` while none is opened. Whether
    /// one is opened is the core's to say and nobody else's: it closes the
    /// viewer itself — the picture's daemon started anew — and a second
    /// word kept here would go on showing a viewer of nothing. Written
    /// only from the core's word, read and kept in one step
    /// (`viewedLock`). Where the picture lies is not read from here —
    /// each gesture is answered with it (`viewer`).
    private val _viewed = MutableStateFlow<molf.core.ViewedPicture?>(null)
    val viewed: StateFlow<molf.core.ViewedPicture?> = _viewed

    /// The core tells of the viewer from the thread of the picture's host,
    /// and from the caller's when that host has none: two threads that
    /// each read and then wrote could leave the older word here.
    private val viewedLock = Any()

    /// Whether the viewer stands over `screen`: over the terminal its
    /// picture was opened from, and over nothing else.
    private fun over(viewed: molf.core.ViewedPicture, screen: Screen): Boolean =
        screen is Screen.Terminal && screen.host == viewed.host && screen.session == viewed.session

    /// The state with `hosts` in it, and what home shows as the core
    /// decides it from `wanted` (D149): a forgotten current gives way.
    /// What is kept per host goes with a host no longer paired: a host
    /// forgotten and paired again starts from its fresh list, not the one
    /// it had; a new one gets its key rows once.
    private fun withHosts(state: AppState, hosts: List<HostInfo>, wanted: String? = state.current): AppState {
        val current = core.current(wanted)
        val shown = listOfNotNull(current)
        val paired = hosts.mapTo(HashSet()) { it.id }
        val kept = state.sessions.filterKeys { it in paired }
        val sessions = kept + shown.filter { it !in kept }.associateWith { core.sessions(it) }
        return state.copy(
            hosts = hosts,
            current = current,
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

        override fun activityChanged(revision: ULong, entries: List<ActivityEntry>) {
            _state.update { if (revision > it.activityRevision) it.copy(activity = entries, activityRevision = revision) else it }
        }

        override fun toast(entry: ActivityEntry) {
            _state.update { it.copy(toasts = it.toasts + entry) }
        }

        override fun attention(host: String, session: ULong, name: String, hostName: String?, agent: AgentRow?, notice: NoticeRow?) {
            notifier?.show(host, session, name, hostName, agent, notice)
        }

        override fun attentionGone(host: String, session: ULong) {
            notifier?.retract(host, session)
        }

        override fun stopAsked(host: String, session: ULong, incarnation: UInt, program: String) {
            _state.update { it.copy(renaming = null, stopping = Stopping(SessionId(host, session), incarnation, program)) }
        }

        override fun dictationDone(host: String, session: ULong, text: String, delivered: Boolean) {
            if (!delivered && text.isNotEmpty()) keep?.invoke(text)
            _state.update { it.copy(dictation = null) }
        }

        override fun pictureArrived(picture: ULong, png: ByteArray, reduction: UInt) = pictures.arrived(core, picture, png, reduction)

        override fun pictureDropped(picture: ULong) = pictures.dropped(picture)

        override fun pictureViewChanged() {
            val viewed = synchronized(viewedLock) { core.pictureViewed().also { _viewed.value = it } }
            // Opened a moment before its terminal left the front: nobody
            // is shown it, and nobody would close it.
            if (viewed != null && !over(viewed, _state.value.screen)) closePicture()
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

    /// The switch for pictures in the phone's settings (MB15). Shown as
    /// chosen at once; kept, and carried out, on the control lane.
    fun setShowImages(show: Boolean) {
        _state.update { it.copy(showImages = show) }
        control.launch { core.setShowImages(show) }
    }

    /// Who posts the agents' notifications (MB9); none on the JVM.
    var notifier: Notifier? = null

    /// The showing's grid, kept so a re-opened terminal starts at it. No
    /// cell until a terminal view has measured its own.
    /// Written by the view's thread, read on the pty's lane.
    @Volatile private var grid = Grid(40u, 20u, null)

    /// What the terminal screen does; the showing is the one in front.
    val terminal = object : TerminalActions {
        private fun shown(): Screen.Terminal? = _state.value.screen as? Screen.Terminal

        override fun resize(cols: Int, rows: Int, cellWidth: Float, cellHeight: Float) {
            val fits = Grid(cols.toUShort(), rows.toUShort(), CellSize(cellWidth, cellHeight))
            grid = fits
            val t = shown() ?: return
            pty.launch {
                // A picture of this very session: it is attached. One of
                // the session before, or none yet, is not.
                val f = _frame.value
                if (f?.screen != null && f.host == t.host && f.session == t.session) {
                    core.resize(t.host, t.session, fits)
                } else {
                    core.attach(t.host, t.session, fits)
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

        // On the caller's thread too, as the swipe that is its wheel: the
        // answer says whether the keyboard comes up for this tap.
        override fun tap(col: Int, row: Int): Boolean {
            val t = shown() ?: return false
            return core.tap(t.host, t.session, col.toUShort(), row.toUShort())
        }

        override fun linkAt(col: Float, row: ULong): String? {
            val t = shown() ?: return null
            return core.linkAt(t.host, t.session, col, row)
        }

        override fun pictureAt(col: Float, row: ULong, down: Float): ULong? {
            val t = shown() ?: return null
            return core.pictureAt(t.host, t.session, col, row, down)
        }

        // The viewer is there when the core says a picture is opened
        // (`viewed`). On the control lane, so that an opening and a
        // closing reach the core in the order they were made.
        override fun viewPicture(image: ULong) {
            val t = shown() ?: return
            control.launch { core.pictureView(t.host, t.session, image) }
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
        _state.update { it.copy(screen = Screen.Terminal(host, session), textLine = false, lastOpened = SessionId(host, session)) }
        pty.launch {
            core.markSeen(host, session)
            // The view says its size as it lays out; until then the last
            // known one gets the first screen on its way.
            core.attach(host, session, grid)
        }
    }

    /// The viewer's gestures (MB16). On the caller's thread, as a scroll
    /// is: the answer is where to draw this frame, and the calls only take
    /// a lock in the core.
    val viewer = object : molf.app.ui.ViewerActions {
        override fun resized(width: Float, height: Float) = core.pictureViewResized(width, height)?.at
        override fun zoomed(factor: Float, x: Float, y: Float) = core.pictureViewZoomed(factor, x, y)?.at
        override fun panned(dx: Float, dy: Float) = core.pictureViewPanned(dx, dy)?.at
        override fun toggled(x: Float, y: Float) = core.pictureViewToggled(x, y)?.at
    }

    /// The viewer closes: the core lets go of the copy made for the zoom
    /// and says there is no viewer (`viewed`); the terminal under it is as
    /// it was.
    fun closePicture() {
        control.launch { core.pictureViewClosed() }
    }

    fun setTextLine(on: Boolean) = _state.update { it.copy(textLine = on) }

    // ---------------------------------------------------------------- files (D315)

    /// Shared to molf: the Send to sheet asks which session.
    fun share(files: List<Outgoing>) = _state.update { it.copy(sharing = files.ifEmpty { null }) }

    fun dismissShare() = _state.update { it.copy(sharing = null) }

    /// The session picked in the Send to sheet: opened, and the files on
    /// their way into it.
    fun shareTo(host: String, session: ULong) {
        val files = _state.value.sharing ?: return
        _state.update { it.copy(sharing = null) }
        openFromNotification(host, session)
        sendFiles(host, session, files)
    }

    /// Files into the session (D315, D343): the core sends them one after
    /// another and pastes their paths once all are there; how it goes is
    /// an Activity entry, with Stop while it goes and Retry if it fails.
    fun sendFiles(host: String, session: ULong, files: List<Outgoing>) {
        if (files.isEmpty()) return
        filesLane.launch { core.sendFiles(host, session, files.map { OutgoingSource(it) }) }
    }

    // ---------------------------------------------------------------- activity (D342)

    /// A button of an Activity entry, in the sheet or on a Snackbar. Pair
    /// again is the pairing screen, here; the rest is the core's.
    fun act(entry: ActivityEntry, act: ActivityAct) {
        if (act == ActivityAct.PAIR_AGAIN) {
            show(Screen.Pair)
            return
        }
        control.launch { core.act(entry.seq, act) }
    }

    /// The Snackbar of `entry` is on its way: it leaves the queue.
    fun toastShown(entry: ActivityEntry) = _state.update { it.copy(toasts = it.toasts.filter { t -> t.seq != entry.seq }) }

    // ---------------------------------------------------------------- managing (MB-4)

    /// The host a new session goes to: the one shown.
    private fun host(): String? = when (val screen = _state.value.screen) {
        is Screen.Terminal -> screen.host
        else -> _state.value.current
    }

    fun sessionRow(ref: SessionId): SessionRow? = _state.value.sessions[ref.host].orEmpty().firstOrNull { it.id == ref.id }

    /// A shell in the home of the host shown, then straight into it. A
    /// failure the core has told already.
    fun newSession() {
        val host = host() ?: return
        scope.launch {
            try {
                val id = core.spawn(host, grid.cols, grid.rows)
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

    /// A row dragged to `index` of its host's list (S3). The order is the
    /// phone's own (D210): the list shows it at once.
    fun reorder(host: String, id: ULong, index: Int) {
        control.launch { core.reorder(host, id, index.toUInt()) }
    }

    /// Stop (S2, D302): the daemon ends a shell at its prompt at once, and
    /// with a program running the core comes back with a question
    /// (`stopAsked`).
    fun askStop(host: String, id: ULong) {
        _state.update { it.copy(renaming = null) }
        control.launch { core.stop(host, id) }
    }

    /// Ends this incarnation of the session: the one the person saw.
    fun stopSession(host: String, id: ULong, incarnation: UInt) {
        val shown = _state.value.screen
        _state.update { it.copy(stopping = null) }
        if (shown is Screen.Terminal && shown.host == host && shown.session == id) back()
        control.launch { core.stopSession(host, id, incarnation) }
    }

    val core: CoreInterface = makeCore(storage, listener).also { it.initLogging() }

    // The paired hosts are known before any connection: without them
    // the first frame would be the first-launch screen, flashing by.
    init {
        val hosts = core.hosts()
        // Nothing is wanted yet: the core opens on the host it kept.
        _state.update { withHosts(it, hosts).copy(activity = core.activity(), showImages = core.showImages()) }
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
        // The viewer is over the terminal it was opened from: whatever
        // puts another screen in front — Back is not the only way: a
        // notification's session, a pairing link, the session's end —
        // closes it. One collector, for the reason above, and so that a
        // way to another screen added later cannot forget to.
        scope.launch {
            state.map { it.screen }.distinctUntilChanged().collect { screen ->
                val viewed = _viewed.value
                if (viewed != null && !over(viewed, screen)) closePicture()
            }
        }
    }

    /// Android wants memory back (`onTrimMemory`): the core lets go of the
    /// pictures no screen names (MB15). Off the main thread, which tells of
    /// it: the copies let go come back to be recycled there.
    fun memoryTrimmed() {
        control.launch { core.memoryTrimmed() }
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
        // The viewer is over the terminal: Back takes it away first.
        if (_viewed.value?.let { over(it, screen) } == true) {
            closePicture()
            return true
        }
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

    /// Another host picked in home's bar; kept for the next launch.
    fun choose(host: String) {
        _state.update { withHosts(it, it.hosts, wanted = host) }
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
        choose(host)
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
                        withHosts(state.copy(pairing = false, screen = Screen.Home), core.hosts(), wanted = host)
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
        val FilesScope = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1))
        // Work for a processor, not waiting: the pool sized by the cores.
        val DecodeScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    }
}
