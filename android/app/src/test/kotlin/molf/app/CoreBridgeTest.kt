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
import molf.core.CellSize
import molf.core.Grid
import molf.core.CoreException
import molf.core.CoreInterface
import molf.core.RunsOn
import molf.core.CursorSnapshot
import molf.core.ExtraKeyInfo
import molf.core.KeyRole
import molf.core.ExtraKeyRow
import molf.core.HostInfo
import molf.core.HostKind
import molf.core.HostReason
import molf.core.HostStatus
import molf.core.Listener
import molf.core.ActivityAct
import molf.core.ActivityEntry
import molf.core.ActivityKind
import molf.core.ActivityWhat
import molf.core.RefusedCall
import molf.core.VoiceTrouble
import molf.core.ScreenSnapshot
import molf.core.ScrollPosition
import molf.core.SelectionRead
import molf.core.SelectionSnapshot
import molf.core.SessionMark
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
    private val bridge = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline, control = inline, filesLane = inline, decoding = inline) { _, l ->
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
            return f.screen.takeIf { f.host == shown.host && f.session == shown.session }
        }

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
        core.hosts = listOf(workstation, host("a"), host("b"))
        core.sessions["a"] = listOf(shell)
        listener.sessionsChanged("a")
        core.sessions["b"] = listOf(agent)
        listener.sessionsChanged("b")
        // The workstation, current as the first paired, has its list too.
        assertEquals(mapOf(workstation.id to emptyList(), "a" to listOf(shell), "b" to listOf(agent)), state.sessions)
        assertEquals(workstation.id, state.current)
        // A host not paired keeps no list.
        core.sessions["x"] = listOf(shell)
        listener.sessionsChanged("x")
        assertFalse("x" in state.sessions)
    }

    /// Forgotten and paired again: its list is asked for anew, not the one
    /// it had before shown again (and kept from being asked for).
    @Test
    fun aHostPairedAgainShowsItsFreshList() {
        core.hosts = listOf(host("a"), host("b"))
        core.sessions["b"] = listOf(shell)
        val rows = listOf(ExtraKeyRow(listOf(ExtraKeyInfo("F1", null, KeyRole.ENGINE, null))))
        core.extraKeys = rows
        listener.settingsChanged("b")
        listener.hostsChanged()
        bridge.choose("b")
        assertEquals(listOf(shell), state.sessions["b"])
        assertEquals(rows, state.extraKeys["b"])

        core.hosts = listOf(host("a"))
        core.answer = { "a" }
        listener.hostsChanged()
        assertEquals(setOf("a"), state.sessions.keys)
        assertEquals(setOf("a"), state.extraKeys.keys)
        core.answer = { it }

        core.sessions["b"] = listOf(agent)
        core.hosts = listOf(host("a"), host("b"))
        listener.hostsChanged()
        bridge.choose("b")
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
        // Another host losing a session of the same number is not ours.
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
        bridge.terminal.resize(50, 25, 22f, 49f)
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

    /// The rows are the core's for every host: its daemon's, or the
    /// defaults until they come (MB6); a new host's are asked once.
    @Test
    fun settingsChangedKeepsRowsPerHost() {
        val rows = listOf(ExtraKeyRow(listOf(ExtraKeyInfo("F1", null, KeyRole.ENGINE, null))))
        val other = listOf(ExtraKeyRow(listOf(ExtraKeyInfo("ESC", null, KeyRole.ENGINE, null))))
        core.extraKeys = rows
        listener.settingsChanged("a")
        core.extraKeys = other
        listener.settingsChanged("b")
        assertEquals(mapOf("a" to rows, "b" to other), state.extraKeys)
        core.hosts = listOf(host("a"), host("c"))
        listener.hostsChanged()
        assertEquals(mapOf("a" to rows, "c" to other), state.extraKeys)
    }

    /// Whether the microphone is offered is a field of the state, asked of
    /// the core when settings or hosts move (D203), not while drawing.
    @Test
    fun whoHearsADictationFollowsTheSettings() {
        core.hosts = listOf(host("a"), host("b"))
        listener.hostsChanged()
        assertEquals(setOf("a", "b"), state.hearing)
        core.voice = false
        listener.settingsChanged("a")
        assertEquals(emptySet<String>(), state.hearing)
        core.voice = true
        listener.settingsChanged("b")
        assertEquals(setOf("a", "b"), state.hearing)
        core.hosts = listOf(host("a"))
        listener.hostsChanged()
        assertEquals(setOf("a"), state.hearing)
    }

    /// Runs on is the core's answer, taken as it moves (D255): Kotlin
    /// does not count hosts itself.
    @Test
    fun runsOnIsTheCores() {
        core.hosts = listOf(host("a"), host("b"))
        listener.hostsChanged()
        assertNull(state.runsOn)
        core.runsOn = RunsOn.Automatic
        listener.settingsChanged("b")
        assertEquals(RunsOn.Automatic, state.runsOn)
        core.hosts = listOf(host("a"))
        core.runsOn = null
        listener.hostsChanged()
        assertNull(state.runsOn)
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

    /// D157: with several computers the subtext is the session's computer;
    /// a program's title it pushes out opens the expanded text. With one,
    /// the subtext is the program's title.
    @Test
    fun aNoteNamesItsComputerWhileThereAreSeveral() {
        val context = RuntimeEnvironment.getApplication()
        org.robolectric.Shadows.shadowOf(context).grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        bridge.notifier = Notifier(context)
        val manager = org.robolectric.Shadows.shadowOf(context.getSystemService(android.app.NotificationManager::class.java))
        fun posted(): android.os.Bundle = manager.allNotifications.single().extras

        val waiting = AgentRow("claude-code", AgentDot.WAITING, need = null, message = null, seen = false)
        listener.attention("a", 1u, "fix the tests", "studio", waiting, null)
        assertEquals("studio", posted().getCharSequence(android.app.Notification.EXTRA_SUB_TEXT))
        assertEquals("Waiting for you", posted().getCharSequence(android.app.Notification.EXTRA_TEXT).toString())
        bridge.notifier?.retract("a", 1u)

        val build = molf.core.NoticeRow(title = "cargo", body = "Build finished")
        listener.attention("a", 1u, "fix the tests", "studio", null, build)
        assertEquals("studio", posted().getCharSequence(android.app.Notification.EXTRA_SUB_TEXT))
        assertEquals("Build finished", posted().getCharSequence(android.app.Notification.EXTRA_TEXT).toString())
        assertEquals("cargo\nBuild finished", posted().getCharSequence(android.app.Notification.EXTRA_BIG_TEXT).toString())
        bridge.notifier?.retract("a", 1u)

        listener.attention("a", 1u, "fix the tests", null, null, build)
        assertEquals("cargo", posted().getCharSequence(android.app.Notification.EXTRA_SUB_TEXT))
        assertEquals("Build finished", posted().getCharSequence(android.app.Notification.EXTRA_BIG_TEXT).toString())
    }

    private fun entry(seq: ULong, kind: ActivityKind, what: ActivityWhat, acts: List<ActivityAct> = emptyList()) =
        ActivityEntry(seq, kind, what, "a", "laptop", null, null, 0u, null, acts)

    /// A toast waits in the queue until its Snackbar is asked for (D342).
    @Test
    fun toastsQueueUntilShown() {
        val renamed = entry(1u, ActivityKind.FAILURE, ActivityWhat.Refused(RefusedCall.RENAME))
        val heard = entry(2u, ActivityKind.NOTE, ActivityWhat.Voice(VoiceTrouble.NOTHING_HEARD))
        listener.toast(renamed)
        listener.toast(heard)
        assertEquals(listOf(renamed, heard), state.toasts)
        bridge.toastShown(renamed)
        assertEquals(listOf(heard), state.toasts)
    }

    /// The list is told from several threads: one older than the list
    /// taken is dropped.
    @Test
    fun anOlderActivityListIsDropped() {
        val failed = entry(3u, ActivityKind.FAILURE, ActivityWhat.NotSent("shot.png", false), listOf(ActivityAct.RETRY, ActivityAct.DISMISS))
        listener.activityChanged(2u, listOf(failed))
        listener.activityChanged(1u, emptyList())
        assertEquals(listOf(failed), state.activity)
        listener.activityChanged(3u, emptyList())
        assertEquals(emptyList<ActivityEntry>(), state.activity)
    }

    /// A button of an entry is the core's act on it; Pair again is the
    /// pairing screen.
    @Test
    fun anEntrysButtonIsTheCoresAct() {
        val failed = entry(3u, ActivityKind.FAILURE, ActivityWhat.NotSent("shot.png", false), listOf(ActivityAct.RETRY))
        bridge.act(failed, ActivityAct.RETRY)
        assertEquals("act 3 RETRY", core.calls.last())
        val notPaired = entry(4u, ActivityKind.ACTION, ActivityWhat.Host(HostReason.NOT_PAIRED), listOf(ActivityAct.PAIR_AGAIN))
        bridge.act(notPaired, ActivityAct.PAIR_AGAIN)
        assertEquals(Screen.Pair, state.screen)
        assertFalse(core.calls.any { it.startsWith("act 4") })
    }

    @Test
    fun dictationDoneKeepsWhatHadNowhereToGo() {
        val kept = mutableListOf<String>()
        bridge.keep = { kept += it }
        listener.dictationDone("a", 1u, "hello", delivered = true)
        listener.dictationDone("a", 1u, "", delivered = false)
        listener.dictationDone("a", 1u, "hello", delivered = false)
        // Only the text that had nowhere to go went to the clipboard.
        assertEquals(listOf("hello"), kept)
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
        assertEquals("h", core.kept)
        assertEquals(listOf(shell), state.sessions["h"])
    }

    // ------------------------------------------------------------ the current host (D149)

    /// Which host stands is the core's rule (`types::current`, layer
    /// 1); here: the bridge shows what the core answers and keeps it.
    @Test
    fun theKeptHostIsCurrentFromTheStart() {
        core.hosts = listOf(host("a"), host("b"))
        core.kept = "b"
        core.wanted.clear()
        val bridge = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline, control = inline) { _, _ -> core }
        assertEquals("b", bridge.state.value.current)
        assertEquals(listOf<String?>(null), core.wanted)
        assertEquals(Screen.Home, bridge.state.value.screen)
    }

    @Test
    fun whatTheCoreAnswersIsShownAndKept() {
        core.hosts = listOf(host("a"), host("b"))
        core.answer = { "a" }
        val bridge = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline, control = inline) { _, _ -> core }
        assertEquals("a", bridge.state.value.current)
        assertEquals("a", core.kept)
    }

    @Test
    fun nothingPairedMeansNoCurrent() {
        assertNull(state.current)
        assertEquals(Screen.Home, state.screen)
        assertFalse(bridge.back())
    }

    @Test
    fun choosingAHostMakesItCurrentAndKeepsIt() {
        core.hosts = listOf(host("a"), host("b"))
        core.sessions["b"] = listOf(shell)
        listener.hostsChanged()
        assertEquals("a", state.current)
        bridge.choose("b")
        assertEquals("b", state.current)
        assertEquals("b", core.kept)
        assertEquals(listOf(shell), state.sessions["b"])
        // The choice is the core's to judge: what it answers is shown.
        core.answer = { "a" }
        bridge.choose("x")
        assertEquals("x", core.wanted.last())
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
        val bridge = CoreBridge(NoStorage, "jvm", scope = pool, pty = inline, control = inline) { _, _ -> core }
        drainBackwards()
        assertEquals("a", core.kept)
        bridge.choose("b")
        bridge.choose("a")
        bridge.choose("b")
        bridge.choose("a")
        drainBackwards()
        assertEquals("a", bridge.state.value.current)
        assertEquals("a", core.kept)
    }

    /// The hosts moved: the core is asked again with what is shown.
    @Test
    fun forgettingTheCurrentHostAsksTheCoreAgain() {
        core.hosts = listOf(host("a"), host("b"))
        listener.hostsChanged()
        bridge.choose("b")
        core.hosts = listOf(host("a"))
        core.answer = { "a" }
        listener.hostsChanged()
        assertEquals("b", core.wanted.last())
        assertEquals("a", state.current)
        core.answer = { null }
        core.hosts = emptyList()
        listener.hostsChanged()
        assertNull(state.current)
    }

    @Test
    fun aNotificationOpensItsSessionOnItsHost() {
        core.hosts = listOf(host("a"), host("b"))
        listener.hostsChanged()
        showTerminal("a", 1u)
        core.calls.clear()
        bridge.openFromNotification("b", 2u)
        assertEquals("b", state.current)
        assertEquals(Screen.Terminal("b", 2u), state.screen)
        assertEquals(listOf("detach a 1", "sessions b", "markSeen b 2", "attach b 2 40x20"), core.calls)
        // Back lands among that host's sessions.
        bridge.back()
        assertEquals(Screen.Home, state.screen)
        assertEquals("b", state.current)
        // A host no longer paired: nothing opens.
        bridge.openFromNotification("x", 1u)
        assertEquals(Screen.Home, state.screen)
    }

    // ------------------------------------------------------------ files (D315)

    private fun file(name: String, bytes: String) = Outgoing(name, bytes.length.toLong()) { bytes.byteInputStream() }

    /// Story 7: shared to molf, the sheet asks; the session picked opens,
    /// and the batch goes to the core whole — it sends, pastes and retries
    /// (D343). Each file is read from the start every time it is opened.
    @Test
    fun sharedFilesGoToThePickedSessionAsOneBatch() {
        core.hosts = listOf(host("a"))
        listener.hostsChanged()
        bridge.share(listOf(file("one.png", "11"), file("two.png", "222")))
        assertEquals(2, state.sharing?.size)
        core.calls.clear()
        bridge.shareTo("a", 3u)
        assertNull(state.sharing)
        assertEquals(Screen.Terminal("a", 3u), state.screen)
        assertEquals(SessionId("a", 3u), state.lastOpened)
        assertEquals("sendFiles a 3 one.png two.png", core.calls.single { it.startsWith("sendFiles") })
        assertEquals(listOf("11", "222"), core.batch.map { core.drain(it) })
        assertEquals("a retry reads it again", "11", core.drain(core.batch[0]))
    }

    /// A provider that would not say the size is read whole first; one
    /// that cannot be opened says so to the core.
    @Test
    fun aFileOfUnknownSizeIsReadWholeAndAnUnreadableOneSaysSo() {
        val unknown = OutgoingSource(Outgoing("x.bin", -1) { "abc".byteInputStream() })
        assertEquals(3uL, unknown.open())
        val gone = OutgoingSource(Outgoing("y.bin", 5) { null })
        assertNull(gone.open())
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
        bridge.terminal.resize(52, 21, 22f, 49f)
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
        bridge.terminal.resize(60, 30, 22f, 49f)
        core.screen = picture
        listener.screenChanged("a", 1u)
        bridge.terminal.resize(61, 31, 22f, 49f)
        assertEquals(listOf("attach a 1 60x30", "screen a 1", "resize a 1 61x31"), core.calls)
    }

    /// D364: what a cell of the view measures goes with how many fit —
    /// the session's pictures are sized by it while the typing comes from
    /// the phone — and a terminal opened before any view measured itself
    /// says no cell at all.
    @Test
    fun theViewsCellGoesWithItsSize() {
        bridge.openTerminal("a", 1u)
        assertEquals(Grid(40u, 20u, null), core.grid)
        bridge.terminal.resize(47, 19, 21.6f, 49f)
        assertEquals(Grid(47u, 19u, CellSize(21.6f, 49f)), core.grid)
        core.screen = picture
        listener.screenChanged("a", 1u)
        bridge.terminal.resize(47, 30, 21.6f, 49f)
        assertEquals(Grid(47u, 30u, CellSize(21.6f, 49f)), core.grid)
        // The next terminal opens at what the last view measured.
        bridge.back()
        bridge.openTerminal("a", 2u)
        assertEquals(Grid(47u, 30u, CellSize(21.6f, 49f)), core.grid)
    }

    // ------------------------------------------------------------ pictures (MB15)

    private fun png(width: Int, height: Int): ByteArray {
        val bitmap = android.graphics.Bitmap.createBitmap(width, height, android.graphics.Bitmap.Config.ARGB_8888)
        bitmap.eraseColor(android.graphics.Color.rgb(0x59, 0xC2, 0xFF))
        val out = java.io.ByteArrayOutputStream()
        bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, out)
        return out.toByteArray()
    }

    /// A picture the core hands over is decoded as coarsely as it says,
    /// kept under the copy's number, and the core hears what it weighs;
    /// dropped, its bitmap is freed at once.
    @Test
    fun aPictureThatArrivesIsDecodedReducedAndFreedWhenDropped() {
        listener.pictureArrived(7u, png(8, 4), 2u)
        val copy = bridge.pictures[7u]!!
        assertEquals(4 to 2, copy.width to copy.height)
        assertEquals(listOf("pictureDecoded 7 ${copy.allocationByteCount}"), core.calls)
        assertEquals(android.graphics.Color.rgb(0x59, 0xC2, 0xFF), copy.getPixel(0, 0))
        listener.pictureDropped(7u)
        assertNull(bridge.pictures[7u])
        assertTrue(copy.isRecycled)
        // One nobody holds: nothing to free, and nothing breaks.
        listener.pictureDropped(7u)
    }

    @Test
    fun whatIsNoPictureIsSaidSoAndNotKept() {
        listener.pictureArrived(8u, "not a png".toByteArray(), 1u)
        assertEquals(listOf("pictureUndecodable 8"), core.calls)
        assertNull(bridge.pictures[8u])
    }

    /// The switch in Settings: shown as chosen at once, and the core keeps
    /// it and carries it out.
    @Test
    fun theSwitchForPicturesIsShownAtOnceAndKeptByTheCore() {
        assertTrue(state.showImages)
        bridge.setShowImages(false)
        assertFalse(state.showImages)
        assertEquals(listOf("setShowImages false"), core.calls)
    }

    /// A copy is among the held ones before the core hears it was made:
    /// the frame the core's word leads to cannot come before its bitmap.
    @Test
    fun aCopyIsHeldBeforeTheCoreHearsOfIt() {
        var heldWhenTold: android.graphics.Bitmap? = null
        val core = object : CoreInterface by this.core {
            override fun pictureDecoded(picture: ULong, bytes: ULong) {
                heldWhenTold = pictures?.get(picture)
            }
            var pictures: Pictures? = null
        }
        // Decoded on a thread of its own, as in the app, with a main
        // thread that never gets to run what is posted to it.
        val pool = java.util.concurrent.Executors.newSingleThreadExecutor()
        val pictures = Pictures(CoroutineScope(pool.asCoroutineDispatcher()), onMain = {})
        core.pictures = pictures
        pictures.arrived(core, 7u, png(8, 4), 1u)
        pool.shutdown()
        assertTrue(pool.awaitTermination(10, java.util.concurrent.TimeUnit.SECONDS))
        assertTrue(heldWhenTold != null)
    }

    /// The core says a picture of `session` is opened, as it does after
    /// `pictureView`.
    private fun opened(host: String, session: ULong, at: molf.core.PictureRect? = null) {
        core.viewed = molf.core.ViewedPicture(host, session, 5u, molf.core.ViewedWhat.Here(9u, 200u, 100u), null, at)
        listener.pictureViewChanged()
    }

    /// MB16: a tap on a picture tells the core, and the viewer is there
    /// when the core says so — what it draws is the core's word; Back
    /// closes the viewer and leaves the terminal; a gesture is answered
    /// with where the picture lies.
    @Test
    fun aPictureOpensInTheViewerAndBackClosesIt() {
        showTerminal("a", 1u)
        core.calls.clear()
        bridge.terminal.viewPicture(5u)
        assertEquals(listOf("pictureView a 1 5"), core.calls)
        assertNull("the core has not said so yet", bridge.viewed.value)
        val at = molf.core.PictureRect(0f, 10f, 100f, 50f)
        opened("a", 1u, at)
        assertEquals(core.viewed, bridge.viewed.value)
        assertEquals(at, bridge.viewer.zoomed(2f, 50f, 25f))
        core.calls.clear()
        assertTrue(bridge.back())
        assertEquals(Screen.Terminal("a", 1u), state.screen)
        assertEquals(listOf("pictureViewClosed"), core.calls)
        listener.pictureViewChanged()
        assertNull(bridge.viewed.value)
    }

    /// Whether a picture is opened is the core's word alone: it closes the
    /// viewer itself when the picture's daemon started anew, and then
    /// there is none here either — and Back is the terminal's again.
    @Test
    fun theViewerGoesWhenTheCoreClosesIt() {
        showTerminal("a", 1u)
        opened("a", 1u)
        core.viewed = null
        listener.pictureViewChanged()
        assertNull(bridge.viewed.value)
        core.calls.clear()
        assertTrue(bridge.back())
        assertEquals(Screen.Home, state.screen)
        assertEquals(listOf("detach a 1"), core.calls)
    }

    /// The viewer is over the terminal it was opened from: another screen
    /// in front by any way — a notification's session here — closes it,
    /// and one the core opens after its terminal left is closed as it is
    /// heard of.
    @Test
    fun anotherScreenInFrontClosesTheViewer() {
        core.hosts = listOf(host("a"))
        listener.hostsChanged()
        showTerminal("a", 1u)
        opened("a", 1u)
        core.calls.clear()
        bridge.openFromNotification("a", 2u)
        assertTrue("${core.calls}", "pictureViewClosed" in core.calls)
        listener.pictureViewChanged()
        assertNull(bridge.viewed.value)

        // The tap went to the core, and its answer came after the screen
        // had changed.
        core.calls.clear()
        opened("a", 1u)
        assertEquals(listOf("pictureViewClosed"), core.calls)
    }

    @Test
    fun memoryAskedBackIsTheCoresToFree() {
        bridge.memoryTrimmed()
        assertEquals(listOf("memoryTrimmed"), core.calls)
    }

    @Test
    fun aPhoneThatShowsNoPicturesStartsThatWay() {
        val core = ScriptedCore().apply { imagesShown = false }
        val bridge = CoreBridge(NoStorage, "jvm", scope = inline, pty = inline, control = inline) { _, _ -> core }
        assertFalse(bridge.state.value.showImages)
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
        onHost("a")
        bridge.newSession()
        assertEquals(listOf("spawn a 40x20", "markSeen a 7", "attach a 7 40x20"), core.calls)
        assertEquals(Screen.Terminal("a", 7u), state.screen)
    }

    /// The core told the person already (a toast of the refusal): the
    /// bridge adds nothing and stays.
    @Test
    fun newSessionThatFailsStays() {
        core.spawn = { throw CoreException.Failed("") }
        onHost("a")
        bridge.newSession()
        assertEquals(emptyList<ActivityEntry>(), state.toasts)
        assertEquals(Screen.Home, state.screen)
    }

    @Test
    fun renameGoesToTheRowsHostAndClosesItsStep() {
        onHost("a")
        bridge.showRename("a", 1u)
        assertEquals(SessionId("a", 1u), state.renaming)
        bridge.dismissDialog()
        assertNull(state.renaming)
        bridge.showRename("a", 1u)
        bridge.rename("a", 1u, "x")
        assertNull(state.renaming)
        bridge.rename("a", 1u, null)
        // A row of another host, as the list of all shows it.
        bridge.rename("b", 3u, "y")
        assertEquals(listOf("rename a 1 x", "rename a 1 null", "rename b 3 y"), core.calls)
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
        core.hosts = listOf(host("a"))
        val bridge = CoreBridge(NoStorage, "jvm", scope = pool, pty = inline, control = control) { _, l ->
            listener = l
            core
        }
        listener.hostsChanged()
        core.calls.clear()
        // Whatever the pool holds runs backwards, as it may.
        while (pooled.isNotEmpty()) pooled.reversed().also { pooled.clear() }.forEach { it.run() }

        bridge.rename("a", 2u, "x")
        bridge.rename("a", 2u, null)
        bridge.reorder("a", 2u, 0)
        bridge.setVoiceHost("a")
        bridge.askStop("a", 2u)
        bridge.forget("a")
        assertEquals(emptyList<Runnable>(), pooled)
        while (lane.isNotEmpty()) lane.toList().also { lane.clear() }.forEach { it.run() }
        assertEquals(
            listOf("rename a 2 x", "rename a 2 null", "reorder a 2 0", "setVoiceHost a", "stop a 2", "forget a"),
            core.calls,
        )
    }

    @Test
    fun reorderGoesToTheRowsHost() {
        bridge.reorder("a", 1u, 2)
        assertEquals(listOf("reorder a 1 2"), core.calls)
    }

    /// Whether Stop asks is the daemon's (D302): the bridge only sends it,
    /// asks the person when the core comes back with a program, and ends
    /// that incarnation on a yes.
    @Test
    fun stopAsksOnlyWhenTheCoreComesBack() {
        core.sessions["a"] = listOf(agent, shell)
        onHost("a")

        bridge.askStop("a", shell.id)
        assertEquals(listOf("stop a 2"), core.calls)
        assertNull(state.stopping)

        listener.stopAsked("a", agent.id, 3u, "vim")
        assertEquals(Stopping(SessionId("a", agent.id), 3u, "vim"), state.stopping)

        bridge.stopSession("a", agent.id, 3u)
        assertNull(state.stopping)
        assertEquals(listOf("stop a 2", "stopSession a 1 3"), core.calls)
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

        listener.dictationDone("a", 1u, "hello", delivered = true)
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

    private val workstation = HostInfo("ab".repeat(32), "workstation", listOf("192.168.1.20:7337"), HostStatus(HostKind.CONNECTED, HostReason.CONNECTED, null), 2u, 1u, false, false, false)
    private val agent = SessionRow(1u, 1u, "fix the tests", "/home/me/molf", running = true, agent = AgentRow("claude-code", AgentDot.WAITING, need = null, message = null, seen = false), mark = SessionMark.WAITING)
    private val shell = SessionRow(2u, 1u, "~", "/home/me", running = true, agent = null, mark = null)
    private val picture = ScreenSnapshot(3u, 40u, emptyList(), 0u, ScrollPosition(0u, 0f), CursorSnapshot(0u, 0u, 0u, false), 0u, 0u, 0u, 0u, 0u, false, emptyList())

    private fun host(id: String) = HostInfo(id, id, listOf("10.0.0.1:7337"), HostStatus(HostKind.CONNECTED, HostReason.CONNECTED, null), 0u, 0u, false, false, false)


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
    var hosts: List<HostInfo> = emptyList()
    /// What the core keeps as shown, and what it was asked for.
    var kept: String? = null
    val wanted = mutableListOf<String?>()
    /// What it answers when asked what home shows: by default what was
    /// asked for, else what it keeps, else the first.
    var answer: (String?) -> String? = { w -> w ?: kept ?: hosts.firstOrNull()?.id }
    val sessions = mutableMapOf<String, List<SessionRow>>()
    var screen: ScreenSnapshot? = null
    var extraKeys: List<ExtraKeyRow> = emptyList()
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
    override fun background() { calls += "background" }
    override fun foreground() { calls += "foreground" }
    override fun networkChanged() { calls += "networkChanged" }
    override fun retryHost(host: String) { calls += "retryHost $host" }
    override fun spawn(host: String, cols: UShort, rows: UShort): ULong {
        calls += "spawn $host ${cols}x$rows"
        return spawn.invoke()
    }
    override fun rename(host: String, session: ULong, name: String?) { calls += "rename $host $session $name" }
    override fun reorder(host: String, session: ULong, index: UInt) { calls += "reorder $host $session $index" }
    override fun stop(host: String, session: ULong) { calls += "stop $host $session" }
    override fun stopSession(host: String, session: ULong, incarnation: UInt) { calls += "stopSession $host $session $incarnation" }
    override fun dictationStart(host: String, session: ULong) { calls += "dictationStart $host $session" }
    override fun dictationFeed(pcm: ByteArray): Float {
        calls += "dictationFeed"
        fed += 1
        return level
    }
    override fun dictationSeconds(): Float = fed * 0.1f
    override fun dictationDiscard() { calls += "dictationDiscard" }
    override fun dictationStop() { calls += "dictationStop" }
    /// The grid of the last attach or resize, whole: the calls say only
    /// its cells.
    var grid: Grid? = null
    override fun attach(host: String, session: ULong, grid: Grid) {
        this.grid = grid
        calls += "attach $host $session ${grid.cols}x${grid.rows}"
    }
    override fun detach(host: String, session: ULong) { calls += "detach $host $session" }
    override fun resize(host: String, session: ULong, grid: Grid) {
        this.grid = grid
        calls += "resize $host $session ${grid.cols}x${grid.rows}"
    }
    override fun pictureDecoded(picture: ULong, bytes: ULong) { calls += "pictureDecoded $picture $bytes" }
    override fun pictureUndecodable(picture: ULong) { calls += "pictureUndecodable $picture" }
    override fun memoryTrimmed() { calls += "memoryTrimmed" }
    var pictureAt: ULong? = null
    override fun pictureAt(host: String, session: ULong, col: Float, row: ULong, down: Float): ULong? = pictureAt
    /// What the viewer draws, as the script has it now.
    var viewed: molf.core.ViewedPicture? = null
    override fun pictureView(host: String, session: ULong, image: ULong) { calls += "pictureView $host $session $image" }
    override fun pictureViewResized(width: Float, height: Float): molf.core.ViewedPicture? {
        calls += "pictureViewResized ${width}x$height"
        return viewed
    }
    override fun pictureViewZoomed(factor: Float, x: Float, y: Float): molf.core.ViewedPicture? {
        calls += "pictureViewZoomed $factor at $x,$y"
        return viewed
    }
    override fun pictureViewPanned(dx: Float, dy: Float): molf.core.ViewedPicture? {
        calls += "pictureViewPanned $dx,$dy"
        return viewed
    }
    override fun pictureViewToggled(x: Float, y: Float): molf.core.ViewedPicture? {
        calls += "pictureViewToggled $x,$y"
        return viewed
    }
    override fun pictureViewClosed() {
        calls += "pictureViewClosed"
        viewed = null
    }
    override fun pictureViewed(): molf.core.ViewedPicture? = viewed
    var imagesShown = true
    override fun showImages(): Boolean = imagesShown
    override fun setShowImages(show: Boolean) { calls += "setShowImages $show" }
    /// Runs while the picture is being read: what else happens meanwhile.
    var onScreen: (() -> Unit)? = null
    override fun screen(host: String, session: ULong): ScreenSnapshot? {
        calls += "screen $host $session"
        onScreen?.also { onScreen = null }?.invoke()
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
    override fun tap(host: String, session: ULong, col: UShort, row: UShort): Boolean {
        calls += "tap $host $session at $col,$row"
        return false
    }
    override fun linkAt(host: String, session: ULong, col: Float, row: ULong): String? = null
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
    override fun extraKeys(host: String): List<ExtraKeyRow> = extraKeys
    override fun dictationHost(host: String): String? = if (voice) host else null
    override fun setVoiceHost(host: String?) { calls += "setVoiceHost $host" }
    var runsOn: RunsOn? = null
    override fun runsOn(): RunsOn? = runsOn
    override fun current(wanted: String?): String? {
        this.wanted += wanted
        return answer(wanted)
    }
    override fun setCurrent(host: String) { kept = host }
    /// The last batch handed over.
    var batch: List<molf.core.OutgoingFile> = emptyList()
    /// A file as the core reads it: opened, read in pieces, closed.
    fun drain(file: molf.core.OutgoingFile): String {
        file.open() ?: return ""
        val out = java.io.ByteArrayOutputStream()
        while (true) {
            val piece = file.read(4u)
            if (piece.isEmpty()) break
            out.write(piece)
        }
        file.finished()
        return out.toString()
    }
    override fun sendFiles(host: String, session: ULong, files: List<molf.core.OutgoingFile>) {
        calls += "sendFiles $host $session ${files.joinToString(" ") { it.name() }}"
        batch = files
    }
    var activity: List<ActivityEntry> = emptyList()
    override fun activity(): List<ActivityEntry> = activity
    override fun act(seq: ULong, act: ActivityAct) { calls += "act $seq $act" }
}

/// Storage the scripted core never reads.
private object NoStorage : Storage {
    override fun load(): ByteArray? = null
    override fun save(bytes: ByteArray) {}
}
