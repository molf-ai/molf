package molf.app

import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.click
import androidx.compose.ui.test.down
import androidx.compose.ui.test.moveBy
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.up
import org.junit.Assert.assertEquals
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.github.takahirom.roborazzi.captureRoboImage
import molf.app.ui.HomeScreen
import molf.app.ui.MolfTheme
import molf.app.ui.PairScreen
import molf.app.ui.SessionMenu
import androidx.compose.runtime.Composable
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.padding
import androidx.compose.ui.unit.dp
import androidx.compose.ui.test.performCustomAccessibilityActionWithLabel
import com.github.takahirom.roborazzi.captureScreenRoboImage
import org.junit.Assert.assertTrue
import molf.app.ui.TerminalActions
import molf.app.ui.TerminalScreen
import molf.core.CursorSnapshot
import molf.core.RowSnapshot
import molf.core.ScreenSnapshot
import molf.core.ScrollPosition
import molf.core.SelectionSnapshot
import molf.core.SpanSnapshot
import molf.core.AgentDot
import molf.core.AgentRow
import molf.core.Current
import molf.core.defaultExtraKeys
import molf.core.ComputerInfo
import molf.core.RunsOn
import molf.core.ComputerAction
import molf.core.ComputerKind
import molf.core.ComputerReason
import molf.core.ComputerStatus
import molf.core.SessionRow
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/// Layer 2 (spec/mobile.md, "Окружение и слои проверок"): every screen of the mockup, drawn
/// on the JVM and compared with the reference image in `screenshots/`.
/// The screens take their state as values, so no daemon is needed here.
@RunWith(AndroidJUnit4::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w390dp-h844dp-xxhdpi")
class ScreensTest {
    @get:Rule
    val compose = createComposeRule()

    init {
        molf.app.ui.TerminalView.magnifying = false
    }

    /// How a computer stands, as the core says it (D254, D260): the screens
    /// only draw it.
    private val connected = ComputerStatus(ComputerKind.CONNECTED, ComputerReason.CONNECTED, null)
    private val away = ComputerStatus(ComputerKind.NOT_CONNECTED, ComputerReason.AWAY, ComputerAction.TRY_AGAIN)
    private val connecting = ComputerStatus(ComputerKind.NOT_CONNECTED, ComputerReason.CONNECTING, null)
    private val notPaired = ComputerStatus(ComputerKind.ACTION_NEEDED, ComputerReason.NOT_PAIRED, ComputerAction.PAIR_AGAIN)

    private val workstation = ComputerInfo(
        id = "ab".repeat(32),
        name = "workstation",
        addrs = listOf("192.168.1.20:7337", "100.64.3.7:7337"),
        status = connected,
        sessions = 5u,
        waiting = 1u,
        voice = false,
        voiceComputer = false,
        hears = false,
    )
    private val mac = ComputerInfo(
        id = "cd".repeat(32),
        name = "mac",
        addrs = listOf("100.88.14.2:7337"),
        status = away,
        sessions = 0u,
        waiting = 0u,
        voice = false,
        voiceComputer = false,
        hears = false,
    )

    private val laptop2 = ComputerInfo(
        id = "ef".repeat(32),
        name = "laptop",
        addrs = listOf("100.88.14.2:7337"),
        status = connected,
        sessions = 3u,
        waiting = 1u,
        voice = false,
        voiceComputer = false,
        hears = false,
    )
    private val homeRows = listOf(
        SessionRow(1u, 1u, "fix the tests", "/home/me/projects/molf", pinned = true, running = true, agent = AgentRow("claude", AgentDot.WAITING, seen = false)),
        SessionRow(2u, 1u, "nixos", "/home/me/nixos", pinned = false, running = true, agent = AgentRow("claude", AgentDot.WORKING, seen = false)),
        SessionRow(3u, 1u, "review voice plan", "/home/me/projects/molf", pinned = false, running = true, agent = AgentRow("codex", AgentDot.DONE, seen = false)),
        SessionRow(4u, 1u, "build", "/home/me/projects/molf", pinned = false, running = true, agent = null),
        SessionRow(5u, 1u, "~", "/home/me", pinned = false, running = true, agent = null),
    )
    /// The rows a computer shows before its daemon's: daemon.jsonc's, from
    /// the core (MB6).
    private val defaultKeys = defaultExtraKeys()
    private val noMenu = SessionMenu(onRename = {}, onPin = { _, _ -> }, onResetName = {}, onStop = {})

    @Composable
    private fun Home(
        computers: List<ComputerInfo> = listOf(workstation),
        current: ComputerInfo? = computers.firstOrNull(),
        sessions: List<SessionRow> = homeRows,
        onChoose: (Current) -> Unit = {},
        onOpen: (SessionRow) -> Unit = {},
        menu: SessionMenu = noMenu,
        onReorder: (SessionRow, Int, Boolean) -> Unit = { _, _, _ -> },
        sheetUp: Boolean = false,
        all: Boolean = false,
        sessionsOf: (String) -> List<SessionRow> = { emptyList() },
        onRetry: (String) -> Unit = {},
        onPair: () -> Unit = {},
        /// The core's rule (D149), which the screen is given, not asked.
        allComputers: Boolean = computers.size > 1,
    ) = MolfTheme {
        HomeScreen(
            computers = computers, current = current, sessions = sessions, onChoose = onChoose, onPair = onPair, onLink = {}, onForget = {},
            onNew = {}, onOpen = { _, row -> onOpen(row) }, menuFor = { menu },
            onReorder = { _, row, index, pinned -> onReorder(row, index, pinned) }, all = all, sessionsOf = sessionsOf,
            sheetUp = sheetUp, onRetry = onRetry, allComputers = allComputers,
        )
    }

    /// Nothing paired: what the phone is for and how to pair, the camera
    /// only behind a button (D149).
    @Test
    fun connect() {
        compose.setContent { Home(computers = emptyList()) }
        compose.onNodeWithText("Connect your computer").assertIsDisplayed()
        compose.onNodeWithTag("scan").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/connect.png")
    }

    /// One computer: its name and address in the bar, its sessions; the
    /// bar holds the switch and "+", no ⋮ (D150).
    @Test
    fun home() {
        compose.setContent { Home() }
        compose.onNodeWithText("workstation").assertIsDisplayed()
        compose.onNodeWithText("192.168.1.20").assertIsDisplayed()
        compose.onNodeWithTag("switch-computer").assertIsDisplayed()
        compose.onAllNodesWithTag("more").assertCountEquals(0)
        compose.onRoot().captureRoboImage("screenshots/home.png")
    }

    /// Out of reach: the bar says the kind, Not connected, not in the
    /// attention colour; under it why, with Try again — the window's
    /// action, a try now (D250, D260).
    @Test
    fun homeOffline() {
        val offline = workstation.copy(status = away)
        val retried = mutableListOf<String>()
        compose.setContent { Home(computers = listOf(offline), onRetry = { retried += it }) }
        compose.onNodeWithTag("computer-line", useUnmergedTree = true).assertTextEquals("Not connected")
        compose.onNodeWithText("molf can't reach workstation.").assertIsDisplayed()
        compose.onNodeWithTag("line-action").assertTextEquals("Try again")
        compose.onRoot().captureRoboImage("screenshots/home-offline.png")
        compose.onNodeWithTag("line-action").performClick()
        assertEquals(listOf(offline.id), retried)
    }

    /// A try under way: the same kind, Not connected, and under it what
    /// is going on — nothing to do but wait (D260).
    @Test
    fun homeConnecting() {
        compose.setContent { Home(computers = listOf(workstation.copy(status = connecting))) }
        compose.onNodeWithTag("computer-line", useUnmergedTree = true).assertTextEquals("Not connected")
        compose.onNodeWithText("Connecting to workstation…").assertIsDisplayed()
        compose.onAllNodesWithTag("line-action").assertCountEquals(0)
        compose.onRoot().captureRoboImage("screenshots/home-connecting.png")
    }

    /// The computer no longer lets this phone in (D250): Action needed, in
    /// the attention colour; why, and Pair again (D260).
    @Test
    fun homeNotPaired() {
        val refused = workstation.copy(status = notPaired)
        var paired = 0
        compose.setContent { Home(computers = listOf(refused), onPair = { paired++ }) }
        compose.onNodeWithTag("computer-line", useUnmergedTree = true).assertTextEquals("Action needed")
        compose.onNodeWithText("workstation no longer lets this phone in.").assertIsDisplayed()
        compose.onNodeWithTag("line-action").assertTextEquals("Pair again")
        compose.onRoot().captureRoboImage("screenshots/home-not-paired.png")
        compose.onNodeWithTag("line-action").performClick()
        assertEquals(1, paired)
    }

    /// Several: the name drops the list, and another computer's agent
    /// waiting is the line under it, in words.
    @Test
    fun homeSeveral() {
        compose.setContent { Home(computers = listOf(workstation, laptop2, mac)) }
        compose.onNodeWithText("laptop is waiting for you").assertIsDisplayed()
        compose.onNodeWithTag("switch-computer").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/home-several.png")
    }

    /// The list of computers: the current one on top, the others with
    /// their state in words, Pair last; a pick switches.
    @Test
    fun homeComputers() {
        val chosen = mutableListOf<Current>()
        compose.setContent { Home(computers = listOf(workstation, laptop2, mac), onChoose = { chosen += it }, sheetUp = true) }
        compose.onNodeWithTag("current-computer").assertIsDisplayed()
        compose.onNodeWithText("Waiting for you · 3 sessions").assertIsDisplayed()
        compose.onNodeWithText("Not connected").assertIsDisplayed()
        captureScreenRoboImage("screenshots/home-computers.png")
        compose.onNodeWithText("Waiting for you · 3 sessions").performClick()
        compose.waitForIdle()
        assertEquals(listOf<Current>(Current.Computer(laptop2.id)), chosen)
        compose.onAllNodesWithTag("computers").assertCountEquals(0)
    }

    /// With one computer the name opens the list too: the computer and
    /// Pair a computer.
    /// Plan/remote.md, step 8: every computer's sessions, a section each,
    /// the pinned rows over a thin line; an unreachable one dimmed.
    @Test
    fun homeAll() {
        compose.setContent {
            Home(
                computers = listOf(workstation, laptop2, mac),
                current = null,
                all = true,
                sessionsOf = { id ->
                    when (id) {
                        workstation.id -> homeRows.take(3)
                        laptop2.id -> homeRows.drop(3)
                        else -> listOf(homeRows[1].copy(id = 9u, pinned = false))
                    }
                },
            )
        }
        compose.onRoot().captureRoboImage("screenshots/home-all.png")
    }

    /// "All computers" heads the sheet while there are two; the current
    /// one's ⋮ holds Forget and nothing of the phone's own choices (D214).
    @Test
    fun homeComputersWithAll() {
        compose.setContent { Home(computers = listOf(workstation.copy(voiceComputer = true), laptop2), sheetUp = true) }
        compose.onNodeWithTag("all-computers").assertExists()
        compose.onNodeWithTag("computer-more").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("forget").assertExists()
        compose.onAllNodesWithTag("use-for-voice").assertCountEquals(0)
        captureScreenRoboImage("screenshots/home-computers-all.png")
    }

    /// D214, D255: which computer hears the phone is the phone's setting —
    /// ⋮ in home's bar, Settings, Dictation, Runs on — while dictation is
    /// on in two computers or more: said in words, chosen in a dialog of
    /// Automatic and the computers.
    @Test
    fun settingsRunsOn() {
        var picked: String? = "unset"
        val hearing = listOf(workstation.copy(voice = true, hears = true), laptop2.copy(voice = true, hears = true, voiceComputer = true))
        compose.setContent {
            MolfTheme {
                molf.app.ui.SettingsScreen(
                    computers = hearing,
                    runsOn = RunsOn.There("laptop"),
                    onBack = {},
                    onVoiceComputer = { picked = it },
                )
            }
        }
        compose.onNodeWithText("laptop").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/settings.png")
        compose.onNodeWithTag("runs-on").performClick()
        compose.waitForIdle()
        captureScreenRoboImage("screenshots/settings-runs-on.png")
        compose.onNodeWithTag("runs-on-automatic").performClick()
        compose.waitForIdle()
        org.junit.Assert.assertEquals(null, picked)
    }

    /// D255: dictation on in one computer — nothing to choose, no row; the
    /// page says when there will be.
    @Test
    fun settingsWithOneComputerThatHears() {
        compose.setContent {
            MolfTheme {
                molf.app.ui.SettingsScreen(
                    computers = listOf(workstation.copy(voice = true, hears = true), laptop2),
                    runsOn = null,
                    onBack = {},
                    onVoiceComputer = {},
                )
            }
        }
        compose.onAllNodesWithTag("runs-on").assertCountEquals(0)
        compose.onNodeWithTag("runs-on-none").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/settings-one.png")
    }

    /// D258: a notice about a daemon in the window's words — with one
    /// computer it names none, with several it says whose.
    @Composable
    private fun DaemonNotices(daemonOn: String?) = MolfTheme {
        androidx.compose.foundation.layout.Column(
            androidx.compose.ui.Modifier.background(molf.app.ui.Ayu.bg).padding(16.dp),
            verticalArrangement = androidx.compose.foundation.layout.Arrangement.spacedBy(12.dp),
        ) {
            for (notice in listOf(molf.core.Notice.VOICE_NO_API_KEY, molf.core.Notice.VOICE_DISABLED)) {
                androidx.compose.material3.Text(noticeWords(notice, daemonOn), color = molf.app.ui.Ayu.text)
            }
        }
    }

    @Test
    fun daemonNoticesWithOneComputer() {
        compose.setContent { DaemonNotices(null) }
        compose.onNodeWithText("Voice input is off: set “voice.enabled” in daemon.json.").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/notice-daemon-one.png")
    }

    @Test
    fun daemonNoticesWithTwoComputers() {
        compose.setContent { DaemonNotices("laptop") }
        compose.onNodeWithText("Voice input is off on laptop: set “voice.enabled” in its daemon.json.").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/notice-daemon-two.png")
    }

    /// D214, D246: the window's sentences under Runs on, as the core picks
    /// them — the chosen computer out of reach is not "dictation off
    /// there".
    @Test
    fun settingsRunsOnAwayOrOff() {
        var runsOn by mutableStateOf<RunsOn>(RunsOn.Away("laptop"))
        compose.setContent {
            MolfTheme {
                molf.app.ui.SettingsScreen(computers = listOf(workstation, laptop2), runsOn = runsOn, onBack = {}, onVoiceComputer = {})
            }
        }
        compose.onNodeWithText("Dictation runs on laptop, and molf can't reach it now.").assertIsDisplayed()
        runsOn = RunsOn.Off("laptop")
        compose.waitForIdle()
        compose.onNodeWithText("Dictation runs on laptop, and it is off there.").assertIsDisplayed()
        runsOn = RunsOn.Automatic
        compose.waitForIdle()
        compose.onNodeWithText("Automatic: the computer of the session, or the first one that can hear").assertIsDisplayed()
    }

    @Test
    fun homeMoreLeadsToSettings() {
        var opened = false
        compose.setContent {
            MolfTheme {
                HomeScreen(
                    computers = listOf(workstation), current = workstation, sessions = homeRows, onChoose = {}, onPair = {}, onLink = {},
                    onForget = {}, onNew = {}, onOpen = { _, _ -> }, menuFor = { noMenu }, onReorder = { _, _, _, _ -> },
                    onSettings = { opened = true },
                )
            }
        }
        compose.onNodeWithTag("home-more").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("open-settings").performClick()
        org.junit.Assert.assertTrue(opened)
    }

    @Test
    fun homeSwitchOpensTheComputersWithOne() {
        compose.setContent { Home() }
        compose.onAllNodesWithTag("computers").assertCountEquals(0)
        compose.onNodeWithTag("switch-computer").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("current-computer").assertIsDisplayed()
        compose.onNodeWithTag("sheet-pair").assertIsDisplayed()
        compose.onAllNodesWithTag("computer").assertCountEquals(0)
        captureScreenRoboImage("screenshots/home-computers-one.png")
    }

    /// Forget waits behind the current one's ⋮, and asks.
    @Test
    fun homeForgetAsks() {
        val forgotten = mutableListOf<String>()
        compose.setContent {
            MolfTheme {
                HomeScreen(
                    computers = listOf(workstation, laptop2), current = workstation, sessions = homeRows, onChoose = {}, onPair = {}, onLink = {},
                    onForget = { forgotten += it }, onNew = {}, onOpen = { _, _ -> }, menuFor = { noMenu },
                    onReorder = { _, _, _, _ -> }, sheetUp = true,
                )
            }
        }
        compose.onNodeWithTag("computer-more").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("forget").performClick()
        compose.waitForIdle()
        compose.onNodeWithText("Forget workstation?").assertIsDisplayed()
        captureScreenRoboImage("screenshots/home-forget.png")
        assertEquals(emptyList<String>(), forgotten)
        compose.onNodeWithTag("forget-ok").performClick()
        compose.waitForIdle()
        assertEquals(listOf(workstation.id), forgotten)
    }

    private val reorderRows = listOf(
        SessionRow(1u, 1u, "fix the tests", "/home/me/projects/molf", pinned = true, running = true, agent = null),
        SessionRow(2u, 1u, "nixos", "/home/me/nixos", pinned = false, running = true, agent = null),
        SessionRow(3u, 1u, "review voice plan", "/home/me/projects/molf", pinned = false, running = true, agent = null),
        SessionRow(4u, 1u, "build", "/home/me/projects/molf", pinned = false, running = true, agent = null),
    )

    /// A tap opens; ⋮ drops the session's menu, the same four items
    /// everywhere (D149).
    @Test
    fun homeRowTapAndMenu() {
        val opened = mutableListOf<String>()
        val renamed = mutableListOf<String>()
        val menu = SessionMenu(onRename = { renamed += it.name }, onPin = { _, _ -> }, onResetName = {}, onStop = {})
        compose.setContent { Home(sessions = reorderRows, onOpen = { opened += it.name }, menu = menu) }
        compose.onNodeWithText("nixos").performClick()
        assertEquals(listOf("nixos"), opened)
        compose.onAllNodesWithTag("session-more")[3].performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("action-stop").assertIsDisplayed()
        compose.onNodeWithText("Pin").assertIsDisplayed()
        captureScreenRoboImage("screenshots/session-menu.png")
        compose.onNodeWithTag("action-rename").performClick()
        assertEquals(listOf("build"), renamed)
        assertEquals(listOf("nixos"), opened)
    }

    /// Held, a row lifts and follows the finger: "build" up past two rows
    /// lands second and loose; released, it opens nothing. A long press
    /// without a move sends nothing.
    @Test
    fun homeRowHeldMoves() {
        val opened = mutableListOf<String>()
        val moves = mutableListOf<Triple<String, Int, Boolean>>()
        compose.setContent {
            Home(sessions = reorderRows, onOpen = { opened += it.name }, onReorder = { row, index, pinned -> moves += Triple(row.name, index, pinned) })
        }
        compose.onNodeWithText("review voice plan").performTouchInput { longClick() }
        compose.waitForIdle()
        assertEquals(emptyList<Triple<String, Int, Boolean>>(), moves)
        val rowHeight = compose.onAllNodesWithTag("session")[0].fetchSemanticsNode().size.height
        compose.onNodeWithText("build").performTouchInput {
            down(center)
            advanceEventTime(viewConfiguration.longPressTimeoutMillis + 100)
            moveBy(Offset(0f, -rowHeight * 0.6f))
            moveBy(Offset(0f, -rowHeight * 0.6f))
        }
        compose.onRoot().captureRoboImage("screenshots/session-held.png")
        compose.onNodeWithText("build").performTouchInput {
            moveBy(Offset(0f, -rowHeight * 0.6f))
            moveBy(Offset(0f, -rowHeight * 0.6f))
            up()
        }
        compose.waitForIdle()
        assertEquals(emptyList<String>(), opened)
        assertEquals(listOf(Triple("build", 1, false)), moves)
    }

    /// Over the Sessions heading a loose row becomes pinned, in place.
    @Test
    fun homeRowHeldIntoPinned() {
        val moves = mutableListOf<Triple<String, Int, Boolean>>()
        compose.setContent { Home(sessions = reorderRows, onReorder = { row, index, pinned -> moves += Triple(row.name, index, pinned) }) }
        val rowHeight = compose.onAllNodesWithTag("session")[0].fetchSemanticsNode().size.height
        compose.onNodeWithText("nixos").performTouchInput {
            down(center)
            advanceEventTime(viewConfiguration.longPressTimeoutMillis + 100)
            moveBy(Offset(0f, -rowHeight * 0.4f))
            moveBy(Offset(0f, -rowHeight * 0.4f))
            up()
        }
        compose.waitForIdle()
        assertEquals(listOf(Triple("nixos", 1, true)), moves)
    }

    /// Every session pinned: there is no Sessions heading to drop on, and
    /// the last pinned row carried below the rest still comes out loose
    /// and stays on screen.
    @Test
    fun homeRowHeldOutOfPinnedWhenAllArePinned() {
        val both = listOf(
            SessionRow(1u, 1u, "alpha", "/home/me", pinned = true, running = true, agent = null),
            SessionRow(2u, 1u, "beta", "/home/me", pinned = true, running = true, agent = null),
        )
        val moves = mutableListOf<Triple<String, Int, Boolean>>()
        compose.setContent { Home(sessions = both, onReorder = { row, index, pinned -> moves += Triple(row.name, index, pinned) }) }
        val rowHeight = compose.onAllNodesWithTag("session")[0].fetchSemanticsNode().size.height
        compose.onNodeWithText("beta").performTouchInput {
            down(center)
            advanceEventTime(viewConfiguration.longPressTimeoutMillis + 100)
            moveBy(Offset(0f, rowHeight * 0.4f))
            moveBy(Offset(0f, rowHeight * 0.4f))
            moveBy(Offset(0f, rowHeight * 0.4f))
        }
        compose.onRoot().captureRoboImage("screenshots/session-held-out-of-pinned.png")
        compose.onNodeWithText("beta").assertIsDisplayed()
        compose.onNodeWithText("Drop here to unpin").assertDoesNotExist()
        compose.onNodeWithText("beta").performTouchInput { up() }
        compose.waitForIdle()
        assertEquals(listOf(Triple("beta", 1, false)), moves)
        compose.onNodeWithText("beta").assertIsDisplayed()
        compose.onNodeWithText("Sessions").assertIsDisplayed()
    }

    /// Nothing pinned: no Pinned at rest; held, a dashed Pinned slot opens
    /// at the top, and "build" carried into it lands first and pinned.
    @Test
    fun homeRowHeldIntoEmptyPinned() {
        val loose = reorderRows.map { it.copy(pinned = false) }
        val moves = mutableListOf<Triple<String, Int, Boolean>>()
        compose.setContent { Home(sessions = loose, onReorder = { row, index, pinned -> moves += Triple(row.name, index, pinned) }) }
        compose.onNodeWithText("Pinned").assertDoesNotExist()
        compose.onNodeWithText("Drop here to pin").assertDoesNotExist()
        val rowHeight = compose.onAllNodesWithTag("session")[0].fetchSemanticsNode().size.height
        compose.onNodeWithText("build").performTouchInput {
            down(center)
            advanceEventTime(viewConfiguration.longPressTimeoutMillis + 100)
            moveBy(Offset(0f, -2f))
        }
        compose.waitForIdle()
        compose.onNodeWithText("Drop here to pin").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/session-held-empty-pinned.png")
        // A frame between steps: the list judges the next slot only once
        // the layout shows the last one.
        repeat(8) {
            compose.onNodeWithText("build").performTouchInput { moveBy(Offset(0f, -rowHeight * 0.5f)) }
            compose.waitForIdle()
        }
        compose.onNodeWithText("Drop here to pin").assertDoesNotExist()
        compose.onNodeWithText("build").performTouchInput { up() }
        compose.waitForIdle()
        assertEquals(listOf(Triple("build", 0, true)), moves)
    }

    /// Picked up at the top of the list with nothing pinned, the first row
    /// stays loose until it is carried up: the slot opening above does
    /// not swallow it.
    @Test
    fun homeTopRowHeldStaysLoose() {
        val loose = reorderRows.map { it.copy(pinned = false) }
        val moves = mutableListOf<Triple<String, Int, Boolean>>()
        compose.setContent { Home(sessions = loose, onReorder = { row, index, pinned -> moves += Triple(row.name, index, pinned) }) }
        compose.onNodeWithText("fix the tests").performTouchInput {
            down(center)
            advanceEventTime(viewConfiguration.longPressTimeoutMillis + 100)
            moveBy(Offset(0f, 4f))
            moveBy(Offset(0f, 4f))
            up()
        }
        compose.waitForIdle()
        assertEquals(emptyList<Triple<String, Int, Boolean>>(), moves)
    }

    /// A row held at the bottom edge scrolls the list and takes the slots
    /// that come into view.
    @Test
    fun homeRowHeldAtTheEdgeScrolls() {
        val many = (1..30).map { SessionRow(it.toULong(), 1u, "row $it", "/home/me", pinned = false, running = true, agent = null) }
        val moves = mutableListOf<Triple<String, Int, Boolean>>()
        compose.setContent { Home(sessions = many, onReorder = { row, index, pinned -> moves += Triple(row.name, index, pinned) }) }
        val listBottom = compose.onRoot().fetchSemanticsNode().size.height
        val start = compose.onNodeWithText("row 1").fetchSemanticsNode().positionInRoot.y
        compose.onNodeWithText("row 1").performTouchInput {
            down(center)
            advanceEventTime(viewConfiguration.longPressTimeoutMillis + 100)
            moveBy(Offset(0f, 10f))
            moveBy(Offset(0f, (listBottom - start) - center.y - 10f))
        }
        compose.mainClock.advanceTimeBy(3000)
        compose.onNodeWithText("row 1").performTouchInput { up() }
        compose.waitForIdle()
        assertEquals(1, moves.size)
        assertTrue("landed at ${moves[0].second}", moves[0].second > 14)
    }

    /// TalkBack moves a row a step at a time; the first loose one up is
    /// pinned in place.
    @OptIn(androidx.compose.ui.test.ExperimentalTestApi::class)
    @Test
    fun homeRowAccessibilityMoves() {
        val moves = mutableListOf<Triple<String, Int, Boolean>>()
        compose.setContent { Home(sessions = reorderRows, onReorder = { row, index, pinned -> moves += Triple(row.name, index, pinned) }) }
        compose.onAllNodesWithTag("session")[1].performCustomAccessibilityActionWithLabel("Move up")
        compose.onAllNodesWithTag("session")[3].performCustomAccessibilityActionWithLabel("Move up")
        compose.onAllNodesWithTag("session")[0].performCustomAccessibilityActionWithLabel("Move down")
        assertEquals(listOf(Triple("nixos", 1, true), Triple("build", 2, false), Triple("fix the tests", 0, false)), moves)
    }

    private fun row(vararg spans: SpanSnapshot) = RowSnapshot(spans.toList())
    private fun plain(text: String, fg: UInt? = null) = SpanSnapshot(text, fg, null, 0u, 0u)

    private val terminal = ScreenSnapshot(
        generation = 3u,
        cols = 40u,
        rows = listOf(
            row(plain("running 212 tests", 0x6C7380u)),
            row(plain("test reconnect::backoff_caps ...... "), plain("ok", 0xAAD94Cu)),
            row(plain("test pair::secret_is_single_use ... "), plain("ok", 0xAAD94Cu)),
            row(plain("test pair::unknown_cert_refused ... "), plain("FAILED", 0xF07178u)),
            row(),
            row(plain("● ", 0x59C2FFu), plain("The handshake accepts an unknown")),
            row(plain("  cert while no pairing window is")),
            row(plain("  open.")),
            row(),
            row(plain("  Edit "), plain("molf-daemon/src/remote.rs", 0x59C2FFu), plain("?")),
            row(plain("❯ 1. Yes", 0xFFB454u)),
            row(plain("  2. Yes, and don't ask again")),
            row(plain("  3. No, tell me what to do instead")),
            row(),
        ),
        firstRow = 86u,
        position = ScrollPosition(86u, 0f),
        cursor = CursorSnapshot(0u, 13u, 0u, false),
        fg = 0xD5D2C8u,
        bg = 0x0B0E14u,
        scrollTotal = 100u,
        scrollOffset = 86u,
        scrollLen = 14u,
        mouse = false,
    )
    private val fixing = SessionRow(1u, 1u, "fix the tests", "/home/me/projects/molf", pinned = true, running = true, agent = AgentRow("claude", AgentDot.WAITING, seen = false))
    private val noActions = object : TerminalActions {
        override fun resize(cols: Int, rows: Int) {}
        override fun text(text: String) {}
        override fun key(key: String, mods: Int, text: String?) {}
        override fun extraKey(name: String, mods: Int) {}
        override fun paste(text: String) {}
        override fun scroll(rows: Float, col: Int, row: Int): ScrollPosition? = null
        override fun settle(): ScrollPosition? = null
        override fun selectWord(col: Float, row: ULong): SelectionSnapshot? = null
        override fun selectExtend(col: Float, row: ULong): SelectionSnapshot? = null
        override fun selectHold(end: Boolean): SelectionSnapshot? = null
        override fun selectClear() {}
        override fun selection(): SelectionSnapshot? = null
        override fun copy(done: (String?) -> Unit) = done(null)
    }

    /// A core that selects what it is told to: the path on row 95 for any
    /// long press, and remembers what the view asked.
    private class Selecting : TerminalActions {
        val asked = mutableListOf<String>()
        var held: SelectionSnapshot? = null
        override fun resize(cols: Int, rows: Int) {}
        override fun text(text: String) {}
        override fun key(key: String, mods: Int, text: String?) {}
        override fun extraKey(name: String, mods: Int) {}
        override fun paste(text: String) {}
        override fun scroll(rows: Float, col: Int, row: Int): ScrollPosition? = null
        override fun settle(): ScrollPosition? = null
        override fun selectWord(col: Float, row: ULong): SelectionSnapshot? {
            asked += "word ${col.toInt()} $row"
            held = SelectionSnapshot(95u, 7u, 95u, 31u)
            return held
        }
        override fun selectExtend(col: Float, row: ULong): SelectionSnapshot? = held
        override fun selectHold(end: Boolean): SelectionSnapshot? = held
        override fun selectClear() {
            asked += "clear"
            held = null
        }
        override fun selection(): SelectionSnapshot? = held
        override fun copy(done: (String?) -> Unit) = done(null)
    }

    /// T5 on the phone: a long press on the path asks the core for the word
    /// at that cell of that absolute row; the selection is drawn over the
    /// text, and a tap beside it ends it without the keyboard.
    @Test
    fun terminalSelected() {
        val actions = Selecting()
        compose.setContent {
            MolfTheme { TerminalScreen(menu = noMenu, session = fixing, screen = terminal, extraKeys = defaultKeys, actions = actions, onBack = {}, textLine = false, onTextLine = {}) }
        }
        compose.waitForIdle()
        val view = compose.onNodeWithTag("terminal")
        // The cell of `daemon` in row 9 of the picture — absolute row 95.
        // The view's own measure: `M` wide, 1.05 of the font's spacing high.
        val paint = android.graphics.Paint().apply {
            val context = androidx.test.core.app.ApplicationProvider.getApplicationContext<android.content.Context>()
            typeface = androidx.core.content.res.ResourcesCompat.getFont(context, R.font.lilex_regular)
            textSize = 13f * context.resources.displayMetrics.scaledDensity
        }
        val cell = paint.measureText("M")
        val height = kotlin.math.floor(paint.fontSpacing * 1.05f)
        // The platform's gesture detector times the long press on the main
        // looper, which the compose clock does not move: held by hand.
        view.performTouchInput { down(Offset(12.5f * cell, 9.5f * height)) }
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(1))
        view.performTouchInput { up() }
        compose.waitForIdle()
        assertEquals("word 12 95", actions.asked.firstOrNull())
        captureScreenRoboImage("screenshots/terminal-selected.png")
        view.performTouchInput { click(Offset(20f * cell, 2.5f * height)) }
        compose.waitForIdle()
        assertEquals(listOf("word 12 95", "clear"), actions.asked)
    }

    @Test
    fun terminal() {
        compose.setContent {
            MolfTheme { TerminalScreen(menu = noMenu, session = fixing, screen = terminal, extraKeys = defaultKeys, actions = noActions, onBack = {}, textLine = false, onTextLine = {}) }
        }
        compose.onNodeWithTag("key-ESC").assertIsDisplayed()
        compose.onNodeWithText("Waiting for you").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/terminal.png")
    }

    /// V8: a computer with voice off has no microphone key; the text line stays.
    @Test
    fun terminalWithoutVoice() {
        compose.setContent {
            MolfTheme {
                TerminalScreen(menu = noMenu, session = fixing, screen = terminal, extraKeys = defaultKeys, actions = noActions, onBack = {}, textLine = false, onTextLine = {}, voice = false)
            }
        }
        compose.onNodeWithTag("text-line-key").assertIsDisplayed()
        compose.onNodeWithTag("mic").assertDoesNotExist()
    }

    @Test
    fun terminalDictating() {
        compose.setContent {
            MolfTheme {
                TerminalScreen(menu = noMenu, 
                    session = fixing, screen = terminal, extraKeys = defaultKeys, actions = noActions, onBack = {},
                    textLine = false, onTextLine = {}, dictation = Dictation("ab".repeat(32), 1u, seconds = 7f, level = 0.6f),
                )
            }
        }
        compose.onNodeWithTag("recording").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/terminal-dictating.png")
    }

    @Test
    fun terminalTextLine() {
        var screen by androidx.compose.runtime.mutableStateOf(terminal)
        compose.setContent {
            MolfTheme { TerminalScreen(menu = noMenu, session = fixing, screen = screen, extraKeys = defaultKeys, actions = noActions, onBack = {}, textLine = true, onTextLine = {}) }
        }
        compose.onNodeWithTag("text-line").assertIsDisplayed()
        // Opened means typed in: the field has the keyboard, and a new
        // copy of the screen — an agent sends them without pause — does not
        // hand it back to the terminal.
        compose.onNodeWithTag("text-line").assertIsFocused()
        repeat(3) {
            screen = screen.copy(generation = screen.generation + 1u)
            compose.waitForIdle()
        }
        compose.onNodeWithTag("text-line").assertIsFocused()
        compose.onRoot().captureRoboImage("screenshots/terminal-text-line.png")
    }

    @Test
    fun pair() {
        compose.setContent { MolfTheme { PairScreen(pairing = false, error = null, onBack = {}, onLink = {}, camera = false) } }
        compose.onNodeWithTag("paste").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/pair.png")
    }

    @Test
    fun pairRefused() {
        compose.setContent { MolfTheme { PairScreen(pairing = false, error = PairError.Refused, onBack = {}, onLink = {}, camera = false) } }
        compose.onNodeWithTag("pair-error").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/pair-refused.png")
    }
}
