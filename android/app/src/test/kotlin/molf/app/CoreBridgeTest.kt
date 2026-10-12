package molf.app

import android.content.Context
import androidx.test.ext.junit.runners.AndroidJUnit4
import java.io.File
import java.util.concurrent.Executor
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.asCoroutineDispatcher
import molf.core.AgentDot
import molf.core.AgentRow
import molf.core.CoreException
import molf.core.CoreInterface
import molf.core.CursorSnapshot
import molf.core.ExtraKeyInfo
import molf.core.KeyRole
import molf.core.ExtraKeyRow
import molf.core.HostInfo
import molf.core.HostState
import molf.core.Listener
import molf.core.ScreenSnapshot
import molf.core.ScrollPosition
import molf.core.SelectionRead
import molf.core.SelectionSnapshot
import molf.core.SessionRow
import molf.core.Storage
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

/// Layer 2 (spec/mobile.md, "Окружение и слои проверок"): the bridge
/// between the core and the screens, on the JVM. The core here answers
/// from a script and writes down what it was asked — its own behaviour is
/// layer 1 (`molf-mobile/tests/core.rs`) — and the scope runs inline, so
/// every `launch` has finished when the call returns. What is checked is
/// the Kotlin side of the contract: the state each callback produces,
/// and the core call each tap makes.
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35])
class CoreBridgeTest {
    private val core = ScriptedCore()
    private lateinit var listener: Listener
    private val failures = mutableListOf<Throwable>()
    private val inline = inlineScope(CoroutineExceptionHandler { _, e -> failures += e })
    private val bridge = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline) { _, l ->
        listener = l
        core
    }

    private val state get() = bridge.state.value

    @After
    fun nothingFailedInTheBackground() {
        assertEquals(emptyList<Throwable>(), failures)
    }

    // ------------------------------------------------------------ callbacks

    @Test
    fun hostsChangedReplacesTheList() {
        core.hosts = listOf(workstation)
        listener.hostsChanged()
        assertEquals(listOf(workstation), state.hosts)
    }

    @Test
    fun sessionsChangedLoadsThatHostAndKeepsTheOthers() {
        core.sessions["a"] = listOf(shell)
        listener.sessionsChanged("a")
        core.sessions["b"] = listOf(agent)
        core.hosts = listOf(workstation)
        listener.sessionsChanged("b")
        // The workstation, current as the only one paired, has its list too.
        assertEquals(mapOf("a" to listOf(shell), workstation.id to emptyList(), "b" to listOf(agent)), state.sessions)
        assertEquals(listOf(workstation), state.hosts)
        assertEquals(workstation.id, state.current)
    }

    @Test
    fun sessionsChangedClosesTheTerminalWhoseSessionIsGone() {
        showTerminal("a", 1u)
        core.sessions["a"] = listOf(shell)
        listener.sessionsChanged("a")
        assertEquals(Screen.Home, state.screen)
        assertNull(state.terminal)
    }

    @Test
    fun sessionsChangedKeepsTheTerminalWhoseSessionStays() {
        showTerminal("a", 1u)
        core.sessions["a"] = listOf(agent, shell)
        listener.sessionsChanged("a")
        // Another host losing a session of the same number is not ours.
        core.sessions["b"] = emptyList()
        listener.sessionsChanged("b")
        assertEquals(Screen.Terminal("a", 1u), state.screen)
        assertEquals(picture, state.terminal)
    }

    @Test
    fun screenChangedIsReadOnlyForTheSessionInFront() {
        bridge.openTerminal("a", 1u)
        core.calls.clear()
        core.screen = picture
        listener.screenChanged("a", 2u)
        assertNull(state.terminal)
        assertEquals(emptyList<String>(), core.calls)
        listener.screenChanged("a", 1u)
        assertEquals(picture, state.terminal)
        assertEquals(listOf("screen a 1"), core.calls)
    }

    @Test
    fun settingsChangedKeepsRowsPerHostAndIgnoresAHostWithout() {
        val rows = listOf(ExtraKeyRow(listOf(ExtraKeyInfo("F1", null, KeyRole.ENGINE))))
        core.extraKeys = rows
        listener.settingsChanged("a")
        core.extraKeys = null
        core.voice = false
        listener.settingsChanged("b")
        assertEquals(mapOf("a" to rows), state.extraKeys)
        // Voice comes with the same callback, and a host without rows
        // still says whether it has voice (V8).
        assertEquals(mapOf("a" to true, "b" to false), state.voice)
    }

    @Test
    fun dictationDoesNotStartOnAHostWithVoiceOff() {
        val context = RuntimeEnvironment.getApplication() as Context
        core.voice = false
        listener.settingsChanged("a")
        showTerminal("a", 1u)
        core.calls.clear()
        bridge.startDictation(context)
        assertNull(state.dictation)
        assertEquals(emptyList<String>(), core.calls)
    }

    @Test
    fun noticeStaysUntilShown() {
        listener.notice("a", "input_rejected")
        assertEquals("input_rejected", state.notice)
        bridge.noticeShown()
        assertNull(state.notice)
    }

    @Test
    fun dictationDoneShowsTheCoresNoticeAndKeepsWhatHadNowhereToGo() {
        val kept = mutableListOf<String>()
        bridge.keep = { kept += it }

        listener.dictationDone("a", 1u, "hello", delivered = true, notice = "")
        assertNull(state.notice)

        listener.dictationDone("a", 1u, "", delivered = false, notice = "voice_nothing_heard")
        assertEquals("voice_nothing_heard", state.notice)

        listener.dictationDone("a", 1u, "hello", delivered = false, notice = "voice_terminal_gone")
        assertEquals("voice_terminal_gone", state.notice)

        listener.dictationDone("a", 1u, "hello", delivered = false, notice = "voice_too_long")
        assertEquals("voice_too_long", state.notice)

        // Only the text that had nowhere to go went to the clipboard.
        assertEquals(listOf("hello", "hello"), kept)
        assertNull(state.dictation)
    }

    // ------------------------------------------------------------ pairing

    @Test
    fun pairingOpensTheSessionsOfTheNewHost() {
        onHost("a")
        core.pair = { "h" }
        core.hosts = core.hosts + host("h")
        core.sessions["h"] = listOf(shell)
        bridge.show(Screen.Pair)
        bridge.pair("molf://pair?…")
        assertFalse(state.pairing)
        assertNull(state.pairError)
        assertEquals(Screen.Home, state.screen)
        assertEquals("h", state.current)
        assertEquals("h", core.current)
        assertEquals(listOf(shell), state.sessions["h"])
    }

    // ------------------------------------------------------------ the current computer (D149)

    @Test
    fun theKeptComputerIsCurrentFromTheStart() {
        core.hosts = listOf(host("a"), host("b"))
        core.current = "b"
        val bridge = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline) { _, _ -> core }
        assertEquals("b", bridge.state.value.current)
        assertEquals(Screen.Home, bridge.state.value.screen)
    }

    @Test
    fun anUnknownKeptComputerGivesWayToTheFirst() {
        core.hosts = listOf(host("a"), host("b"))
        core.current = "gone"
        val bridge = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline) { _, _ -> core }
        assertEquals("a", bridge.state.value.current)
        assertEquals("a", core.current)
    }

    /// D239: what an earlier build kept in its preferences is the current
    /// computer until the core keeps one, and from then on the core's.
    @Test
    fun theFormerlyKeptComputerIsTakenOverOnce() {
        core.hosts = listOf(host("a"), host("b"))
        val bridge = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline, formerCurrent = "b") { _, _ -> core }
        assertEquals("b", bridge.state.value.current)
        assertEquals("b", core.current)
        core.current = "a"
        val later = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline, formerCurrent = "b") { _, _ -> core }
        assertEquals("the core's wins", "a", later.state.value.current)
    }

    @Test
    fun nothingPairedMeansNoCurrent() {
        assertNull(state.current)
        assertEquals(Screen.Home, state.screen)
        assertFalse(bridge.back())
    }

    @Test
    fun choosingAComputerMakesItCurrentAndKeepsIt() {
        core.hosts = listOf(host("a"), host("b"))
        core.sessions["b"] = listOf(shell)
        listener.hostsChanged()
        assertEquals("a", state.current)
        bridge.choose("b")
        assertEquals("b", state.current)
        assertEquals("b", core.current)
        assertEquals(listOf(shell), state.sessions["b"])
        // One not paired is not chosen.
        bridge.choose("x")
        assertEquals("a", state.current)
    }

    /// The IO pool runs what was launched in any order: whatever order the
    /// writes of a quick A → B → A run in, the core keeps A.
    @Test
    fun aQuickBackAndForthKeepsTheLastChoice() {
        val queued = mutableListOf<Runnable>()
        val pool = CoroutineScope(Executor { queued += it }.asCoroutineDispatcher())
        fun drainBackwards() {
            while (queued.isNotEmpty()) {
                val batch = queued.reversed()
                queued.clear()
                batch.forEach { it.run() }
            }
        }
        core.hosts = listOf(host("a"), host("b"))
        val bridge = CoreBridge(NoStorage, "jvm", scope = pool, pty = inline) { _, _ -> core }
        drainBackwards()
        assertEquals("a", core.current)
        bridge.choose("b")
        bridge.choose("a")
        bridge.choose("b")
        bridge.choose("a")
        drainBackwards()
        assertEquals("a", bridge.state.value.current)
        assertEquals("a", core.current)
    }

    @Test
    fun forgettingTheCurrentComputerMovesToTheNext() {
        core.hosts = listOf(host("a"), host("b"))
        listener.hostsChanged()
        bridge.choose("b")
        core.hosts = listOf(host("a"))
        listener.hostsChanged()
        assertEquals("a", state.current)
        core.hosts = emptyList()
        listener.hostsChanged()
        assertNull(state.current)
    }

    @Test
    fun aNotificationOpensItsSessionOnItsComputer() {
        core.hosts = listOf(host("a"), host("b"))
        listener.hostsChanged()
        showTerminal("a", 1u)
        core.calls.clear()
        bridge.openFromNotification("b", 2u)
        assertEquals("b", state.current)
        assertEquals(Screen.Terminal("b", 2u), state.screen)
        assertEquals(listOf("detach a 1", "sessions b", "markSeen b 2", "attach b 2 40x20"), core.calls)
        // Back lands among that computer's sessions.
        bridge.back()
        assertEquals(Screen.Home, state.screen)
        assertEquals("b", state.current)
        // A computer no longer paired: nothing opens.
        bridge.openFromNotification("x", 1u)
        assertEquals(Screen.Home, state.screen)
    }

    @Test
    fun pairingErrorsBecomeTheirKinds() {
        val kinds = mapOf<CoreException, PairError>(
            CoreException.NotAPairingLink("") to PairError.NotALink,
            CoreException.Unreachable("") to PairError.Unreachable,
            CoreException.PairingRefused("") to PairError.Refused,
            CoreException.Failed("") to PairError.Failed,
        )
        for ((error, kind) in kinds) {
            core.pair = { throw error }
            bridge.pair("molf://pair?…")
            assertEquals(kind, state.pairError)
            assertEquals(Screen.Pair, state.screen)
            assertFalse(state.pairing)
        }
    }

    // ------------------------------------------------------------ the terminal

    @Test
    fun openingATerminalMarksItSeenAndAttachesAtTheLastKnownSize() {
        // The size the last view reported is remembered even with no
        // terminal in front, and nothing is sent for it.
        bridge.terminal.resize(52, 21)
        assertEquals(emptyList<String>(), core.calls)
        bridge.setTextLine(true)
        bridge.openTerminal("a", 1u)
        assertEquals(listOf("markSeen a 1", "attach a 1 52x21"), core.calls)
        assertEquals(Screen.Terminal("a", 1u), state.screen)
        assertNull(state.terminal)
        assertFalse(state.textLine)
    }

    @Test
    fun resizeAttachesUntilTheFirstScreenAndResizesAfter() {
        bridge.openTerminal("a", 1u)
        core.calls.clear()
        bridge.terminal.resize(60, 30)
        core.screen = picture
        listener.screenChanged("a", 1u)
        bridge.terminal.resize(61, 31)
        assertEquals(listOf("attach a 1 60x30", "screen a 1", "resize a 1 61x31"), core.calls)
    }

    @Test
    fun inputGoesToTheSessionInFrontOnly() {
        bridge.terminal.text("ls")
        bridge.terminal.key("Enter", 0, null)
        bridge.terminal.paste("p")
        bridge.terminal.scroll(-3f, 4, 5)
        assertEquals(emptyList<String>(), core.calls)

        bridge.openTerminal("a", 1u)
        core.calls.clear()
        bridge.terminal.text("ls")
        bridge.terminal.key("c", 2, null)
        bridge.terminal.paste("p")
        bridge.terminal.scroll(-3f, 4, 5)
        assertEquals(listOf("text a 1 ls", "key a 1 c mods=2 text=null", "paste a 1 p", "scroll a 1 -3.0 at 4,5"), core.calls)
    }

    @Test
    fun backDetachesTheTerminalThenLeavesFromHome() {
        showTerminal("a", 1u)
        core.calls.clear()
        assertTrue(bridge.back())
        assertEquals(listOf("detach a 1"), core.calls)
        assertEquals(Screen.Home, state.screen)
        assertNull(state.terminal)
        assertFalse(bridge.back())
        bridge.show(Screen.Pair)
        assertTrue(bridge.back())
        assertEquals(Screen.Home, state.screen)
    }

    // ------------------------------------------------------------ managing (MB-4)

    @Test
    fun newSessionSpawnsAtTheLastKnownSizeAndOpensIt() {
        core.spawn = { 7u }
        onHost("a")
        bridge.newSession()
        assertEquals(listOf("spawn a 40x20", "markSeen a 7", "attach a 7 40x20"), core.calls)
        assertEquals(Screen.Terminal("a", 7u), state.screen)
    }

    @Test
    fun newSessionThatFailsSaysSoAndStays() {
        core.spawn = { throw CoreException.Failed("") }
        onHost("a")
        bridge.newSession()
        assertEquals("failed", state.notice)
        assertEquals(Screen.Home, state.screen)
    }

    @Test
    fun renameAndPinGoToTheRowsHostAndCloseTheirStep() {
        onHost("a")
        bridge.showRename("a", 1u)
        assertEquals(SessionRef("a", 1u), state.renaming)
        bridge.dismissDialog()
        assertNull(state.renaming)
        bridge.showRename("a", 1u)
        bridge.rename("a", 1u, "x")
        assertNull(state.renaming)
        bridge.setPinned("a", 1u, true)
        bridge.rename("a", 1u, null)
        // A row of another computer, as the list of all shows it.
        bridge.setPinned("b", 3u, false)
        assertEquals(listOf("rename a 1 x", "setPinned a 1 true", "rename a 1 null", "setPinned b 3 false"), core.calls)
    }

    @Test
    fun reorderGoesToTheRowsHost() {
        bridge.reorder("a", 1u, 2, true)
        assertEquals(listOf("reorder a 1 2 true"), core.calls)
    }

    /// Plan/remote.md, step 8: all computers at once while there are two,
    /// each one's sessions loaded; a new session there names its computer.
    @Test
    fun allComputersShowsEveryHostAndAsksWhereANewSessionGoes() {
        core.hosts = listOf(host("a"), host("b"))
        core.sessions["a"] = listOf(shell)
        core.sessions["b"] = listOf(agent)
        listener.hostsChanged()
        bridge.choose(ALL_COMPUTERS)
        assertEquals(ALL_COMPUTERS, state.current)
        assertEquals(setOf("a", "b"), state.sessions.keys)
        core.spawn = { 9u }
        bridge.newSession()
        assertEquals("no computer named, none chosen", emptyList<String>(), core.calls.filter { it.startsWith("spawn") })
        bridge.newSession("b")
        assertEquals(Screen.Terminal("b", 9u), state.screen)

        // One computer left: home shows it.
        core.hosts = listOf(host("a"))
        listener.hostsChanged()
        bridge.choose(ALL_COMPUTERS)
        assertEquals("a", state.current)
    }

    @Test
    fun stopAsksOnlyWhenAnAgentLivesInTheSession() {
        core.sessions["a"] = listOf(agent, shell)
        onHost("a")

        bridge.askStop("a", shell.id)
        assertEquals(listOf("stopSession a 2"), core.calls)
        assertNull(state.stopping)

        bridge.askStop("a", agent.id)
        assertEquals(SessionRef("a", agent.id), state.stopping)
        assertEquals(listOf("stopSession a 2"), core.calls)

        bridge.stop("a", agent.id)
        assertNull(state.stopping)
        assertEquals(listOf("stopSession a 2", "stopSession a 1"), core.calls)
    }

    @Test
    fun stoppingTheSessionInFrontLeavesItsTerminal() {
        showTerminal("a", 1u)
        core.calls.clear()
        bridge.stop("a", 1u)
        assertEquals(listOf("detach a 1", "stopSession a 1"), core.calls)
        assertEquals(Screen.Home, state.screen)
    }

    @Test
    fun forgetGoesToTheCore() {
        bridge.forget("a")
        assertEquals(listOf("forget a"), core.calls)
    }

    // ------------------------------------------------------------ dictation (MB12)

    @Test
    fun dictationFeedsTheMicrophoneToTheCoreAndStopsIntoTranscribing() {
        val context = RuntimeEnvironment.getApplication() as Context
        // A debug build takes the recording from this file (Recorder):
        // two chunks of silence, then silence until stopped.
        File(context.filesDir, "dictation.raw").writeBytes(ByteArray(6400))

        // No terminal in front: no microphone.
        bridge.startDictation(context)
        assertNull(state.dictation)

        showTerminal("a", 1u)
        core.calls.clear()
        core.level = 0.5f
        bridge.startDictation(context)
        assertEquals(Dictation("a", 1u), state.dictation)
        // Pressing again while it runs changes nothing.
        bridge.startDictation(context)
        waitUntil("the recorder fed a chunk") { (state.dictation?.seconds ?: 0f) >= 0.2f }
        assertEquals(0.5f, state.dictation?.level)

        bridge.stopDictation()
        assertEquals(Dictation("a", 1u, seconds = state.dictation!!.seconds, level = 0f, transcribing = true), state.dictation)
        assertEquals("dictationStart a 1", core.calls.first())
        assertEquals("dictationStop", core.calls.last())
        assertTrue(core.calls.count { it == "dictationFeed" } >= 2)

        listener.dictationDone("a", 1u, "hello", delivered = true, notice = "")
        assertNull(state.dictation)
    }

    @Test
    fun discardedDictationSendsNothing() {
        val context = RuntimeEnvironment.getApplication() as Context
        File(context.filesDir, "dictation.raw").writeBytes(ByteArray(3200))
        showTerminal("a", 1u)
        core.calls.clear()
        bridge.startDictation(context)
        bridge.discardDictation()
        assertNull(state.dictation)
        assertEquals("dictationStart a 1", core.calls.first())
        assertEquals("dictationDiscard", core.calls.last())
        assertFalse("dictationStop" in core.calls)
    }

    // ------------------------------------------------------------ fixtures

    private val workstation = HostInfo("ab".repeat(32), "workstation", listOf("192.168.1.20:7337"), HostState.CONNECTED, 2u, 1u, false, false)
    private val agent = SessionRow(1u, 1u, "fix the tests", "/home/me/molf", pinned = false, running = true, agent = AgentRow("claude", AgentDot.WAITING, seen = false))
    private val shell = SessionRow(2u, 1u, "~", "/home/me", pinned = false, running = true, agent = null)
    private val picture = ScreenSnapshot(3u, 40u, emptyList(), 0u, ScrollPosition(0u, 0f), CursorSnapshot(0u, 0u, 0u, false), 0u, 0u, 0u, 0u, 0u, false)

    private fun host(id: String) = HostInfo(id, id, listOf("10.0.0.1:7337"), HostState.CONNECTED, 0u, 0u, false, false)

    /// `id` paired and current, with nothing asked of the core yet.
    private fun onHost(id: String) {
        core.hosts = core.hosts.filter { it.id != id } + host(id)
        listener.hostsChanged()
        bridge.choose(id)
        core.calls.clear()
    }

    /// A terminal in front with its first screen already on it, on a host
    /// whose voice setting the bridge has heard.
    private fun showTerminal(host: String, session: ULong) {
        listener.settingsChanged(host)
        bridge.openTerminal(host, session)
        core.screen = picture
        listener.screenChanged(host, session)
        assertEquals(picture, state.terminal)
    }

    private fun waitUntil(what: String, condition: () -> Boolean) {
        val deadline = System.currentTimeMillis() + 3000
        while (!condition()) {
            assertTrue("timed out waiting until $what", System.currentTimeMillis() < deadline)
            Thread.sleep(20)
        }
    }
}

/// A scope whose `launch` runs to completion where it is called, so a test
/// sees the core calls of a tap when the tap returns. Not
/// `Dispatchers.Unconfined`: on Robolectric's main thread it queued the
/// launches instead of running them, and the calls arrived a step late.
internal fun inlineScope(handler: CoroutineExceptionHandler? = null): CoroutineScope {
    val dispatcher = Executor { it.run() }.asCoroutineDispatcher()
    return CoroutineScope(if (handler != null) dispatcher + handler else dispatcher)
}

/// The core as a script: answers set by the test, calls written down as
/// one line each.
private class ScriptedCore : CoreInterface {
    val calls = mutableListOf<String>()
    var hosts: List<HostInfo> = emptyList()
    var current: String? = null
    val sessions = mutableMapOf<String, List<SessionRow>>()
    var screen: ScreenSnapshot? = null
    var extraKeys: List<ExtraKeyRow>? = null
    var voice = true
    var pair: () -> String = { "host" }
    var spawn: () -> ULong = { 1u }
    var level = 0f
    private var fed = 0

    override fun initLogging() {}
    override fun fingerprint(): String? = null
    override fun hosts(): List<HostInfo> = hosts
    override fun sessions(host: String): List<SessionRow> {
        calls += "sessions $host"
        return sessions[host].orEmpty()
    }
    override fun pair(link: String): String = pair.invoke()
    override fun forget(host: String) { calls += "forget $host" }
    override fun start() { calls += "start" }
    override fun stop() { calls += "stop" }
    override fun background() { calls += "background" }
    override fun foreground() { calls += "foreground" }
    override fun networkChanged() { calls += "networkChanged" }
    override fun retryHost(host: String) { calls += "retryHost $host" }
    override fun spawn(host: String, cols: UShort, rows: UShort): ULong {
        calls += "spawn $host ${cols}x$rows"
        return spawn.invoke()
    }
    override fun rename(host: String, session: ULong, name: String?) { calls += "rename $host $session $name" }
    override fun setPinned(host: String, session: ULong, pinned: Boolean) { calls += "setPinned $host $session $pinned" }
    override fun reorder(host: String, session: ULong, index: UInt, pinned: Boolean) { calls += "reorder $host $session $index $pinned" }
    override fun stopSession(host: String, session: ULong) { calls += "stopSession $host $session" }
    override fun dictationStart(host: String, session: ULong) { calls += "dictationStart $host $session" }
    override fun dictationFeed(pcm: ByteArray): Float {
        calls += "dictationFeed"
        fed += 1
        return level
    }
    override fun dictationSeconds(): Float = fed * 0.1f
    override fun dictationDiscard() { calls += "dictationDiscard" }
    override fun dictationStop() { calls += "dictationStop" }
    override fun attach(host: String, session: ULong, cols: UShort, rows: UShort) { calls += "attach $host $session ${cols}x$rows" }
    override fun detach(host: String, session: ULong) { calls += "detach $host $session" }
    override fun resize(host: String, session: ULong, cols: UShort, rows: UShort) { calls += "resize $host $session ${cols}x$rows" }
    override fun screen(host: String, session: ULong): ScreenSnapshot? {
        calls += "screen $host $session"
        return screen
    }
    override fun key(host: String, session: ULong, key: String, mods: UByte, text: String?) { calls += "key $host $session $key mods=$mods text=$text" }
    override fun text(host: String, session: ULong, text: String) { calls += "text $host $session $text" }
    override fun extraKey(host: String, session: ULong, name: String, mods: UByte) { calls += "extraKey $host $session $name mods=$mods" }
    override fun paste(host: String, session: ULong, text: String) { calls += "paste $host $session $text" }
    override fun scroll(host: String, session: ULong, rows: Float, col: UShort, row: UShort): ScrollPosition? {
        calls += "scroll $host $session $rows at $col,$row"
        return null
    }
    override fun scrollSettle(host: String, session: ULong): ScrollPosition? {
        calls += "scrollSettle $host $session"
        return null
    }
    override fun markSeen(host: String, session: ULong) { calls += "markSeen $host $session" }
    var selected: SelectionSnapshot? = null
    override fun selectWord(host: String, session: ULong, col: Float, row: ULong): SelectionSnapshot? {
        calls += "selectWord $host $session $col,$row"
        return selected
    }
    override fun selectExtend(host: String, session: ULong, col: Float, row: ULong): SelectionSnapshot? {
        calls += "selectExtend $host $session $col,$row"
        return selected
    }
    override fun selectHold(host: String, session: ULong, end: Boolean): SelectionSnapshot? {
        calls += "selectHold $host $session $end"
        return selected
    }
    override fun selectClear(host: String, session: ULong) { calls += "selectClear $host $session" }
    override fun selection(host: String, session: ULong): SelectionSnapshot? = selected
    override fun selectionTake(host: String, session: ULong): SelectionRead? {
        calls += "selectionTake $host $session"
        return null
    }
    override fun selectionText(host: String, session: ULong, read: SelectionRead): String? = null
    override fun extraKeys(host: String): List<ExtraKeyRow>? = extraKeys
    override fun voiceEnabled(host: String): Boolean = voice
    override fun dictationHost(host: String): String? = if (voice) host else null
    override fun setVoiceHost(host: String?) { calls += "setVoiceHost $host" }
    override fun currentHost(): String? = current
    override fun setCurrentHost(host: String) { current = host }
}

/// Storage the scripted core never reads.
private object NoStorage : Storage {
    override fun load(): ByteArray? = null
    override fun save(bytes: ByteArray) {}
}
