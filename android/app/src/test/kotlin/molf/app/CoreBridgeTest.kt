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
import molf.core.RunsOn
import molf.core.Current
import molf.core.CursorSnapshot
import molf.core.ExtraKeyInfo
import molf.core.KeyRole
import molf.core.ExtraKeyRow
import molf.core.ComputerInfo
import molf.core.ComputerKind
import molf.core.ComputerReason
import molf.core.ComputerStatus
import molf.core.Listener
import molf.core.Notice
import molf.core.ScreenSnapshot
import molf.core.ScrollPosition
import molf.core.SelectionRead
import molf.core.SelectionSnapshot
import molf.core.SessionRow
import molf.core.Stop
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
    private val bridge = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline, control = inline) { _, l ->
        listener = l
        core
    }

    private val state get() = bridge.state.value

    /// The picture the terminal would draw: the frame's, when it is of the
    /// session in front.
    private val shownScreen: ScreenSnapshot?
        get() {
            val f = bridge.frame.value ?: return null
            val shown = state.screen as? Screen.Terminal ?: return null
            return f.screen.takeIf { f.computer == shown.computer && f.session == shown.session }
        }

    @After
    fun nothingFailedInTheBackground() {
        assertEquals(emptyList<Throwable>(), failures)
    }

    // ------------------------------------------------------------ callbacks

    @Test
    fun computersChangedReplacesTheList() {
        core.computers = listOf(workstation)
        listener.computersChanged()
        assertEquals(listOf(workstation), state.computers)
    }

    @Test
    fun sessionsChangedLoadsThatComputerAndKeepsTheOthers() {
        core.computers = listOf(workstation, computer("a"), computer("b"))
        core.sessions["a"] = listOf(shell)
        listener.sessionsChanged("a")
        core.sessions["b"] = listOf(agent)
        listener.sessionsChanged("b")
        // The workstation, current as the first paired, has its list too.
        assertEquals(mapOf(workstation.id to emptyList(), "a" to listOf(shell), "b" to listOf(agent)), state.sessions)
        assertEquals(on(workstation.id), state.current)
        // A computer not paired keeps no list.
        core.sessions["x"] = listOf(shell)
        listener.sessionsChanged("x")
        assertFalse("x" in state.sessions)
    }

    /// Forgotten and paired again: its list is asked for anew, not the one
    /// it had before shown again (and kept from being asked for).
    @Test
    fun aComputerPairedAgainShowsItsFreshList() {
        core.computers = listOf(computer("a"), computer("b"))
        core.sessions["b"] = listOf(shell)
        val rows = listOf(ExtraKeyRow(listOf(ExtraKeyInfo("F1", null, KeyRole.ENGINE))))
        core.extraKeys = rows
        listener.settingsChanged("b")
        listener.computersChanged()
        bridge.choose(on("b"))
        assertEquals(listOf(shell), state.sessions["b"])
        assertEquals(rows, state.extraKeys["b"])

        core.computers = listOf(computer("a"))
        core.answer = { on("a") }
        listener.computersChanged()
        assertEquals(setOf("a"), state.sessions.keys)
        assertEquals(setOf("a"), state.extraKeys.keys)
        core.answer = { it }

        core.sessions["b"] = listOf(agent)
        core.computers = listOf(computer("a"), computer("b"))
        listener.computersChanged()
        bridge.choose(on("b"))
        assertEquals(listOf(agent), state.sessions["b"])
    }

    @Test
    fun sessionsChangedClosesTheTerminalWhoseSessionIsGone() {
        showTerminal("a", 1u)
        core.sessions["a"] = listOf(shell)
        listener.sessionsChanged("a")
        assertEquals(Screen.Home, state.screen)
        assertNull(bridge.frame.value)
    }

    @Test
    fun sessionsChangedKeepsTheTerminalWhoseSessionStays() {
        showTerminal("a", 1u)
        core.sessions["a"] = listOf(agent, shell)
        listener.sessionsChanged("a")
        // Another computer losing a session of the same number is not ours.
        core.sessions["b"] = emptyList()
        listener.sessionsChanged("b")
        assertEquals(Screen.Terminal("a", 1u), state.screen)
        assertEquals(picture, shownScreen)
    }

    @Test
    fun screenChangedIsReadOnlyForTheSessionInFront() {
        bridge.openTerminal("a", 1u)
        core.calls.clear()
        core.screen = picture
        listener.screenChanged("a", 2u)
        assertNull(shownScreen)
        assertEquals(emptyList<String>(), core.calls)
        listener.screenChanged("a", 1u)
        assertEquals(picture, shownScreen)
        assertEquals(listOf("screen a 1"), core.calls)
    }

    /// A picture asked for while another terminal opens is the session
    /// before's: it does not land on the new one, and the new one's first
    /// size still attaches it rather than resizing what was never attached.
    @Test
    fun aPictureOfTheSessionBeforeIsNotTheNextOnes() {
        bridge.openTerminal("a", 1u)
        core.screen = picture
        core.onScreen = { bridge.openTerminal("b", 2u) }
        listener.screenChanged("a", 1u)
        assertEquals(Screen.Terminal("b", 2u), state.screen)
        assertNull(shownScreen)
        core.calls.clear()
        bridge.terminal.resize(50, 25)
        assertEquals(listOf("attach b 2 50x25"), core.calls)
        // And the new one's own picture still lands.
        core.screen = picture.copy(generation = 5u)
        listener.screenChanged("b", 2u)
        assertEquals(5uL, shownScreen?.generation)
    }

    /// The terminal's pictures come apart from the app's state: a frame
    /// moves only what the terminal reads, so the rest is not drawn again.
    @Test
    fun aNewPictureLeavesTheAppStateAsItWas() {
        showTerminal("a", 1u)
        val before = state
        core.screen = picture.copy(generation = 4u)
        listener.screenChanged("a", 1u)
        assertTrue(before === state)
        assertEquals(4uL, shownScreen?.generation)
    }

    /// The rows are the core's for every computer: its daemon's, or the
    /// defaults until they come (MB6); a new computer's are asked once.
    @Test
    fun settingsChangedKeepsRowsPerComputer() {
        val rows = listOf(ExtraKeyRow(listOf(ExtraKeyInfo("F1", null, KeyRole.ENGINE))))
        val other = listOf(ExtraKeyRow(listOf(ExtraKeyInfo("ESC", null, KeyRole.ENGINE))))
        core.extraKeys = rows
        listener.settingsChanged("a")
        core.extraKeys = other
        listener.settingsChanged("b")
        assertEquals(mapOf("a" to rows, "b" to other), state.extraKeys)
        core.computers = listOf(computer("a"), computer("c"))
        listener.computersChanged()
        assertEquals(mapOf("a" to rows, "c" to other), state.extraKeys)
    }

    /// Whether the microphone is offered is a field of the state, asked of
    /// the core when settings or computers move (D203), not while drawing.
    @Test
    fun whoHearsADictationFollowsTheSettings() {
        core.computers = listOf(computer("a"), computer("b"))
        listener.computersChanged()
        assertEquals(setOf("a", "b"), state.hearing)
        core.voice = false
        listener.settingsChanged("a")
        assertEquals(emptySet<String>(), state.hearing)
        core.voice = true
        listener.settingsChanged("b")
        assertEquals(setOf("a", "b"), state.hearing)
        core.computers = listOf(computer("a"))
        listener.computersChanged()
        assertEquals(setOf("a"), state.hearing)
    }

    /// Runs on and "All computers" are the core's answers, taken as they
    /// move (D255, D149): Kotlin does not count computers itself.
    @Test
    fun runsOnAndAllComputersAreTheCores() {
        core.computers = listOf(computer("a"), computer("b"))
        listener.computersChanged()
        assertTrue(state.allComputers)
        assertNull(state.runsOn)
        core.runsOn = RunsOn.Automatic
        listener.settingsChanged("b")
        assertEquals(RunsOn.Automatic, state.runsOn)
        core.computers = listOf(computer("a"))
        core.runsOn = null
        listener.computersChanged()
        assertFalse(state.allComputers)
        assertNull(state.runsOn)
    }

    @Test
    fun dictationDoesNotStartOnAComputerWithVoiceOff() {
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
        listener.notice("a", Notice.RENAME_REFUSED)
        assertEquals(Notice.RENAME_REFUSED, state.notice)
        bridge.noticeShown()
        assertNull(state.notice)
    }

    @Test
    fun dictationDoneShowsTheCoresNoticeAndKeepsWhatHadNowhereToGo() {
        val kept = mutableListOf<String>()
        bridge.keep = { kept += it }

        listener.dictationDone("a", 1u, "hello", delivered = true, notice = null, daemonOn = null)
        assertNull(state.notice)

        listener.dictationDone("a", 1u, "", delivered = false, notice = Notice.VOICE_NOTHING_HEARD, daemonOn = null)
        assertEquals(Notice.VOICE_NOTHING_HEARD, state.notice)

        listener.dictationDone("a", 1u, "hello", delivered = false, notice = Notice.VOICE_TERMINAL_GONE, daemonOn = null)
        assertEquals(Notice.VOICE_TERMINAL_GONE, state.notice)

        listener.dictationDone("a", 1u, "hello", delivered = false, notice = Notice.VOICE_TOO_LONG, daemonOn = null)
        assertEquals(Notice.VOICE_TOO_LONG, state.notice)

        // Whose daemon refused, when the core names it (D258): kept with
        // the notice, gone with it.
        listener.dictationDone("a", 1u, "", delivered = false, notice = Notice.VOICE_DISABLED, daemonOn = "laptop")
        assertEquals(Notice.VOICE_DISABLED to "laptop", state.notice to state.noticeOn)
        bridge.noticeShown()
        assertNull(state.noticeOn)

        // Only the text that had nowhere to go went to the clipboard.
        assertEquals(listOf("hello", "hello"), kept)
        assertNull(state.dictation)
    }

    // ------------------------------------------------------------ pairing

    @Test
    fun pairingOpensTheSessionsOfTheNewComputer() {
        onComputer("a")
        core.pair = { "h" }
        core.computers = core.computers + computer("h")
        core.sessions["h"] = listOf(shell)
        bridge.show(Screen.Pair)
        bridge.pair("molf://pair?…")
        assertFalse(state.pairing)
        assertNull(state.pairError)
        assertEquals(Screen.Home, state.screen)
        assertEquals(on("h"), state.current)
        assertEquals(on("h"), core.kept)
        assertEquals(listOf(shell), state.sessions["h"])
    }

    // ------------------------------------------------------------ the current computer (D149)

    /// Which computer stands is the core's rule (`Current::resolve`, layer
    /// 1); here: the bridge shows what the core answers and keeps it.
    @Test
    fun theKeptComputerIsCurrentFromTheStart() {
        core.computers = listOf(computer("a"), computer("b"))
        core.kept = on("b")
        core.wanted.clear()
        val bridge = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline, control = inline) { _, _ -> core }
        assertEquals(on("b"), bridge.state.value.current)
        assertEquals(listOf<Current?>(null), core.wanted)
        assertEquals(Screen.Home, bridge.state.value.screen)
    }

    @Test
    fun whatTheCoreAnswersIsShownAndKept() {
        core.computers = listOf(computer("a"), computer("b"))
        core.answer = { on("a") }
        val bridge = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline, control = inline) { _, _ -> core }
        assertEquals(on("a"), bridge.state.value.current)
        assertEquals(on("a"), core.kept)
    }

    /// D239: what an earlier build kept in its preferences is asked for
    /// once — the app reads it once and removes it.
    @Test
    fun theFormerlyKeptComputerIsAskedForOnce() {
        core.computers = listOf(computer("a"), computer("b"))
        core.wanted.clear()
        val bridge = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline, control = inline, formerCurrent = "b") { _, _ -> core }
        assertEquals(listOf<Current?>(on("b")), core.wanted)
        assertEquals(on("b"), bridge.state.value.current)
        assertEquals(on("b"), core.kept)
    }

    @Test
    fun nothingPairedMeansNoCurrent() {
        assertNull(state.current)
        assertEquals(Screen.Home, state.screen)
        assertFalse(bridge.back())
    }

    @Test
    fun choosingAComputerMakesItCurrentAndKeepsIt() {
        core.computers = listOf(computer("a"), computer("b"))
        core.sessions["b"] = listOf(shell)
        listener.computersChanged()
        assertEquals(on("a"), state.current)
        bridge.choose(on("b"))
        assertEquals(on("b"), state.current)
        assertEquals(on("b"), core.kept)
        assertEquals(listOf(shell), state.sessions["b"])
        // The choice is the core's to judge: what it answers is shown.
        core.answer = { on("a") }
        bridge.choose(on("x"))
        assertEquals(on("x"), core.wanted.last())
        assertEquals(on("a"), state.current)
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
        core.computers = listOf(computer("a"), computer("b"))
        val bridge = CoreBridge(NoStorage, "jvm", scope = pool, pty = inline, control = inline) { _, _ -> core }
        drainBackwards()
        assertEquals(on("a"), core.kept)
        bridge.choose(on("b"))
        bridge.choose(on("a"))
        bridge.choose(on("b"))
        bridge.choose(on("a"))
        drainBackwards()
        assertEquals(on("a"), bridge.state.value.current)
        assertEquals(on("a"), core.kept)
    }

    /// The computers moved: the core is asked again with what is shown.
    @Test
    fun forgettingTheCurrentComputerAsksTheCoreAgain() {
        core.computers = listOf(computer("a"), computer("b"))
        listener.computersChanged()
        bridge.choose(on("b"))
        core.computers = listOf(computer("a"))
        core.answer = { on("a") }
        listener.computersChanged()
        assertEquals(on("b"), core.wanted.last())
        assertEquals(on("a"), state.current)
        core.answer = { null }
        core.computers = emptyList()
        listener.computersChanged()
        assertNull(state.current)
    }

    @Test
    fun aNotificationOpensItsSessionOnItsComputer() {
        core.computers = listOf(computer("a"), computer("b"))
        listener.computersChanged()
        showTerminal("a", 1u)
        core.calls.clear()
        bridge.openFromNotification("b", 2u)
        assertEquals(on("b"), state.current)
        assertEquals(Screen.Terminal("b", 2u), state.screen)
        assertEquals(listOf("detach a 1", "sessions b", "markSeen b 2", "attach b 2 40x20"), core.calls)
        // Back lands among that computer's sessions.
        bridge.back()
        assertEquals(Screen.Home, state.screen)
        assertEquals(on("b"), state.current)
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
        assertNull(shownScreen)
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
        assertNull(bridge.frame.value)
        assertFalse(bridge.back())
        bridge.show(Screen.Pair)
        assertTrue(bridge.back())
        assertEquals(Screen.Home, state.screen)
    }

    // ------------------------------------------------------------ managing (MB-4)

    @Test
    fun newSessionSpawnsAtTheLastKnownSizeAndOpensIt() {
        core.spawn = { 7u }
        onComputer("a")
        bridge.newSession()
        assertEquals(listOf("spawn a 40x20", "markSeen a 7", "attach a 7 40x20"), core.calls)
        assertEquals(Screen.Terminal("a", 7u), state.screen)
    }

    /// The core told the person already (`Notice.SPAWN_FAILED`): the
    /// bridge adds nothing and stays.
    @Test
    fun newSessionThatFailsStays() {
        core.spawn = { throw CoreException.Failed("") }
        onComputer("a")
        bridge.newSession()
        assertNull(state.notice)
        assertEquals(Screen.Home, state.screen)
    }

    @Test
    fun renameAndPinGoToTheRowsComputerAndCloseTheirStep() {
        onComputer("a")
        bridge.showRename("a", 1u)
        assertEquals(SessionId("a", 1u), state.renaming)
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

    /// The person's changes reach the core in the order they were made,
    /// down a lane of their own: nothing of them is left to the shared
    /// pool, which runs what it is given in any order.
    @Test
    fun changesReachTheCoreInTheOrderMade() {
        val pooled = mutableListOf<Runnable>()
        val pool = CoroutineScope(Executor { pooled += it }.asCoroutineDispatcher())
        val lane = mutableListOf<Runnable>()
        val control = CoroutineScope(Executor { lane += it }.asCoroutineDispatcher())
        core.sessions["a"] = listOf(shell)
        core.computers = listOf(computer("a"))
        val bridge = CoreBridge(NoStorage, "jvm", scope = pool, pty = inline, control = control) { _, l ->
            listener = l
            core
        }
        core.stop = { _, _ -> Stop.Kill(4u) }
        listener.computersChanged()
        core.calls.clear()
        // Whatever the pool holds runs backwards, as it may.
        while (pooled.isNotEmpty()) pooled.reversed().also { pooled.clear() }.forEach { it.run() }

        bridge.rename("a", 2u, "x")
        bridge.rename("a", 2u, null)
        bridge.setPinned("a", 2u, true)
        bridge.reorder("a", 2u, 0, true)
        bridge.setVoiceComputer("a")
        bridge.askStop("a", 2u)
        bridge.forget("a")
        assertEquals(emptyList<Runnable>(), pooled)
        while (lane.isNotEmpty()) lane.toList().also { lane.clear() }.forEach { it.run() }
        assertEquals(
            listOf("rename a 2 x", "rename a 2 null", "setPinned a 2 true", "reorder a 2 0 true", "setVoiceComputer a", "stopSession a 2 4", "forget a"),
            core.calls,
        )
    }

    @Test
    fun reorderGoesToTheRowsComputer() {
        bridge.reorder("a", 1u, 2, true)
        assertEquals(listOf("reorder a 1 2 true"), core.calls)
    }

    /// Plan/remote.md, step 8: all computers at once while there are two,
    /// each one's sessions loaded; a new session there names its computer.
    @Test
    fun allComputersShowsEveryComputerAndAsksWhereANewSessionGoes() {
        core.computers = listOf(computer("a"), computer("b"))
        core.sessions["a"] = listOf(shell)
        core.sessions["b"] = listOf(agent)
        // Where a new session can go is the core's word (S5).
        core.targets = listOf("b")
        listener.computersChanged()
        bridge.choose(Current.All)
        assertEquals(Current.All, state.current)
        assertEquals(listOf("b"), state.targets)
        assertEquals(setOf("a", "b"), state.sessions.keys)
        core.spawn = { 9u }
        bridge.newSession()
        assertEquals("no computer named, none chosen", emptyList<String>(), core.calls.filter { it.startsWith("spawn") })
        bridge.newSession("b")
        assertEquals(Screen.Terminal("b", 9u), state.screen)
    }

    /// Whether Stop asks is the core's (`Sessions::stop`); the bridge
    /// asks the person on `Ask` and ends that incarnation on a yes.
    @Test
    fun stopAsksOnlyWhenTheCoreSaysSo() {
        core.sessions["a"] = listOf(agent, shell)
        core.stop = { _, id -> if (id == agent.id) Stop.Ask(3u) else Stop.Kill(1u) }
        onComputer("a")

        bridge.askStop("a", shell.id)
        assertEquals(listOf("stopSession a 2 1"), core.calls)
        assertNull(state.stopping)

        bridge.askStop("a", agent.id)
        assertEquals(Stopping(SessionId("a", agent.id), 3u), state.stopping)
        assertEquals(listOf("stopSession a 2 1"), core.calls)

        bridge.stopSession("a", agent.id, 3u)
        assertNull(state.stopping)
        assertEquals(listOf("stopSession a 2 1", "stopSession a 1 3"), core.calls)

        // Gone meanwhile: nothing to stop, nothing asked.
        core.stop = { _, _ -> null }
        bridge.askStop("a", 9u)
        assertNull(state.stopping)
        assertEquals(2, core.calls.size)
    }

    @Test
    fun stoppingTheSessionInFrontLeavesItsTerminal() {
        showTerminal("a", 1u)
        core.calls.clear()
        bridge.stopSession("a", 1u, 1u)
        assertEquals(listOf("detach a 1", "stopSession a 1 1"), core.calls)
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

        listener.dictationDone("a", 1u, "hello", delivered = true, notice = null, daemonOn = null)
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

    private val workstation = ComputerInfo("ab".repeat(32), "workstation", listOf("192.168.1.20:7337"), ComputerStatus(ComputerKind.CONNECTED, ComputerReason.CONNECTED, null), 2u, 1u, false, false, false)
    private val agent = SessionRow(1u, 1u, "fix the tests", "/home/me/molf", pinned = false, running = true, agent = AgentRow("claude", AgentDot.WAITING, seen = false))
    private val shell = SessionRow(2u, 1u, "~", "/home/me", pinned = false, running = true, agent = null)
    private val picture = ScreenSnapshot(3u, 40u, emptyList(), 0u, ScrollPosition(0u, 0f), CursorSnapshot(0u, 0u, 0u, false), 0u, 0u, 0u, 0u, 0u, false)

    private fun computer(id: String) = ComputerInfo(id, id, listOf("10.0.0.1:7337"), ComputerStatus(ComputerKind.CONNECTED, ComputerReason.CONNECTED, null), 0u, 0u, false, false, false)

    private fun on(id: String) = Current.Computer(id)

    /// `id` paired and current, with nothing asked of the core yet.
    private fun onComputer(id: String) {
        core.computers = core.computers.filter { it.id != id } + computer(id)
        listener.computersChanged()
        bridge.choose(on(id))
        core.calls.clear()
    }

    /// A terminal in front with its first screen already on it, on a computer
    /// whose voice setting the bridge has heard.
    private fun showTerminal(computer: String, session: ULong) {
        listener.settingsChanged(computer)
        bridge.openTerminal(computer, session)
        core.screen = picture
        listener.screenChanged(computer, session)
        assertEquals(picture, shownScreen)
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
    var computers: List<ComputerInfo> = emptyList()
    /// What the core keeps as shown, and what it was asked for.
    var kept: Current? = null
    val wanted = mutableListOf<Current?>()
    /// What it answers when asked what home shows: by default what was
    /// asked for, else what it keeps, else the first.
    var answer: (Current?) -> Current? = { w -> w ?: kept ?: computers.firstOrNull()?.let { Current.Computer(it.id) } }
    var targets: List<String> = emptyList()
    var stop: (String, ULong) -> Stop? = { _, _ -> null }
    val sessions = mutableMapOf<String, List<SessionRow>>()
    var screen: ScreenSnapshot? = null
    var extraKeys: List<ExtraKeyRow> = emptyList()
    var voice = true
    var pair: () -> String = { "computer" }
    var spawn: () -> ULong = { 1u }
    var level = 0f
    private var fed = 0

    override fun initLogging() {}
    override fun fingerprint(): String? = null
    override fun computers(): List<ComputerInfo> = computers
    override fun sessions(computer: String): List<SessionRow> {
        calls += "sessions $computer"
        return sessions[computer].orEmpty()
    }
    override fun pair(link: String): String = pair.invoke()
    override fun forget(computer: String) { calls += "forget $computer" }
    override fun start() { calls += "start" }
    override fun stop() { calls += "stop" }
    override fun background() { calls += "background" }
    override fun foreground() { calls += "foreground" }
    override fun networkChanged() { calls += "networkChanged" }
    override fun retryComputer(computer: String) { calls += "retryComputer $computer" }
    override fun spawn(computer: String, cols: UShort, rows: UShort): ULong {
        calls += "spawn $computer ${cols}x$rows"
        return spawn.invoke()
    }
    override fun rename(computer: String, session: ULong, name: String?) { calls += "rename $computer $session $name" }
    override fun setPinned(computer: String, session: ULong, pinned: Boolean) { calls += "setPinned $computer $session $pinned" }
    override fun reorder(computer: String, session: ULong, index: UInt, pinned: Boolean) { calls += "reorder $computer $session $index $pinned" }
    override fun stopOf(computer: String, session: ULong): Stop? = stop(computer, session)
    override fun stopSession(computer: String, session: ULong, incarnation: UInt) { calls += "stopSession $computer $session $incarnation" }
    override fun spawnTargets(): List<String> = targets
    override fun dictationStart(computer: String, session: ULong) { calls += "dictationStart $computer $session" }
    override fun dictationFeed(pcm: ByteArray): Float {
        calls += "dictationFeed"
        fed += 1
        return level
    }
    override fun dictationSeconds(): Float = fed * 0.1f
    override fun dictationDiscard() { calls += "dictationDiscard" }
    override fun dictationStop() { calls += "dictationStop" }
    override fun attach(computer: String, session: ULong, cols: UShort, rows: UShort) { calls += "attach $computer $session ${cols}x$rows" }
    override fun detach(computer: String, session: ULong) { calls += "detach $computer $session" }
    override fun resize(computer: String, session: ULong, cols: UShort, rows: UShort) { calls += "resize $computer $session ${cols}x$rows" }
    /// Runs while the picture is being read: what else happens meanwhile.
    var onScreen: (() -> Unit)? = null
    override fun screen(computer: String, session: ULong): ScreenSnapshot? {
        calls += "screen $computer $session"
        onScreen?.also { onScreen = null }?.invoke()
        return screen
    }
    override fun key(computer: String, session: ULong, key: String, mods: UByte, text: String?) { calls += "key $computer $session $key mods=$mods text=$text" }
    override fun text(computer: String, session: ULong, text: String) { calls += "text $computer $session $text" }
    override fun extraKey(computer: String, session: ULong, name: String, mods: UByte) { calls += "extraKey $computer $session $name mods=$mods" }
    override fun paste(computer: String, session: ULong, text: String) { calls += "paste $computer $session $text" }
    override fun scroll(computer: String, session: ULong, rows: Float, col: UShort, row: UShort): ScrollPosition? {
        calls += "scroll $computer $session $rows at $col,$row"
        return null
    }
    override fun scrollSettle(computer: String, session: ULong): ScrollPosition? {
        calls += "scrollSettle $computer $session"
        return null
    }
    override fun markSeen(computer: String, session: ULong) { calls += "markSeen $computer $session" }
    var selected: SelectionSnapshot? = null
    override fun selectWord(computer: String, session: ULong, col: Float, row: ULong): SelectionSnapshot? {
        calls += "selectWord $computer $session $col,$row"
        return selected
    }
    override fun selectExtend(computer: String, session: ULong, col: Float, row: ULong): SelectionSnapshot? {
        calls += "selectExtend $computer $session $col,$row"
        return selected
    }
    override fun selectHold(computer: String, session: ULong, end: Boolean): SelectionSnapshot? {
        calls += "selectHold $computer $session $end"
        return selected
    }
    override fun selectClear(computer: String, session: ULong) { calls += "selectClear $computer $session" }
    override fun selection(computer: String, session: ULong): SelectionSnapshot? = selected
    override fun selectionTake(computer: String, session: ULong): SelectionRead? {
        calls += "selectionTake $computer $session"
        return null
    }
    override fun selectionText(computer: String, session: ULong, read: SelectionRead): String? = null
    override fun extraKeys(computer: String): List<ExtraKeyRow> = extraKeys
    override fun dictationComputer(computer: String): String? = if (voice) computer else null
    override fun setVoiceComputer(computer: String?) { calls += "setVoiceComputer $computer" }
    var runsOn: RunsOn? = null
    override fun runsOn(): RunsOn? = runsOn
    override fun allStands(): Boolean = computers.size > 1
    override fun current(wanted: Current?): Current? {
        this.wanted += wanted
        return answer(wanted)
    }
    override fun setCurrent(current: Current) { kept = current }
}

/// Storage the scripted core never reads.
private object NoStorage : Storage {
    override fun load(): ByteArray? = null
    override fun save(bytes: ByteArray) {}
}
