package molf.app

import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.click
import androidx.compose.ui.test.doubleClick
import androidx.compose.ui.test.swipeDown
import androidx.compose.ui.test.swipeUp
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
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import molf.core.PictureLayer
import molf.core.PictureRect
import molf.core.PictureSnapshot
import molf.core.PictureWhat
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
import molf.core.defaultExtraKeys
import molf.core.HostInfo
import molf.core.RunsOn
import molf.core.HostAction
import molf.core.HostKind
import molf.core.HostReason
import molf.core.HostStatus
import molf.core.SessionMark
import molf.core.SessionRow
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/// Layer 2 (spec/mobile.md, "Окружение и слои проверок"): every screen of
/// the mockup, drawn on the JVM and compared with the reference image in
/// `screenshots/`.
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

    /// How a host stands, as the core says it (D254, D260): the screens
    /// only draw it.
    private val connected = HostStatus(HostKind.CONNECTED, HostReason.CONNECTED, null)
    private val away = HostStatus(HostKind.NOT_CONNECTED, HostReason.AWAY, HostAction.TRY_AGAIN)
    private val connecting = HostStatus(HostKind.NOT_CONNECTED, HostReason.CONNECTING, null)
    private val notPaired = HostStatus(HostKind.ACTION_NEEDED, HostReason.NOT_PAIRED, HostAction.PAIR_AGAIN)

    private val workstation = HostInfo(
        id = "ab".repeat(32),
        name = "workstation",
        addrs = listOf("192.168.1.20:7337", "100.64.3.7:7337"),
        status = connected,
        sessions = 5u,
        waiting = 1u,
        voice = false,
        voiceHost = false,
        hears = false,
    )
    private val mac = HostInfo(
        id = "cd".repeat(32),
        name = "mac",
        addrs = listOf("100.88.14.2:7337"),
        status = away,
        sessions = 0u,
        waiting = 0u,
        voice = false,
        voiceHost = false,
        hears = false,
    )

    private val laptop2 = HostInfo(
        id = "ef".repeat(32),
        name = "laptop",
        addrs = listOf("100.88.14.2:7337"),
        status = connected,
        sessions = 3u,
        waiting = 1u,
        voice = false,
        voiceHost = false,
        hears = false,
    )
    private val homeRows = listOf(
        SessionRow(1u, 1u, "fix the tests", "/home/me/projects/molf", running = true, agent = AgentRow("claude-code", AgentDot.WAITING, need = null, message = null, seen = false), mark = SessionMark.WAITING),
        SessionRow(2u, 1u, "nixos", "/home/me/nixos", running = true, agent = AgentRow("claude-code", AgentDot.WORKING, need = null, message = null, seen = false), mark = SessionMark.WORKING),
        SessionRow(3u, 1u, "review voice plan", "/home/me/projects/molf", running = true, agent = AgentRow("codex", AgentDot.DONE, need = null, message = null, seen = false), mark = SessionMark.DONE),
        SessionRow(4u, 1u, "build", "/home/me/projects/molf", running = true, agent = null, mark = null),
        SessionRow(5u, 1u, "~", "/home/me", running = true, agent = null, mark = null),
    )
    /// The rows a host shows before its daemon's: daemon.jsonc's, from
    /// the core (MB6).
    private val defaultKeys = defaultExtraKeys()
    private val noMenu = SessionMenu(onRename = {}, onResetName = {}, onStop = {})

    @Composable
    private fun Home(
        hosts: List<HostInfo> = listOf(workstation),
        current: HostInfo? = hosts.firstOrNull(),
        sessions: List<SessionRow> = homeRows,
        onChoose: (String) -> Unit = {},
        onOpen: (SessionRow) -> Unit = {},
        menu: SessionMenu = noMenu,
        onReorder: (SessionRow, Int) -> Unit = { _, _ -> },
        sheetUp: Boolean = false,
        onRetry: (String) -> Unit = {},
        onPair: () -> Unit = {},
    ) = MolfTheme {
        HomeScreen(
            hosts = hosts, current = current, sessions = sessions, onChoose = onChoose, onPair = onPair, onLink = {}, onForget = {},
            onNew = {}, onOpen = { _, row -> onOpen(row) }, menuFor = { menu },
            onReorder = { _, row, index -> onReorder(row, index) },
            sheetUp = sheetUp, onRetry = onRetry,
        )
    }

    /// Nothing paired: what the phone is for and how to pair, the camera
    /// only behind a button (D149).
    @Test
    fun connect() {
        compose.setContent { Home(hosts = emptyList()) }
        compose.onNodeWithText("Connect your host").assertIsDisplayed()
        compose.onNodeWithTag("scan").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/connect.png")
    }

    /// One host: its name and address in the bar, its sessions; the
    /// name is the switch (D150).
    @Test
    fun home() {
        compose.setContent { Home() }
        compose.onNodeWithText("workstation").assertIsDisplayed()
        compose.onNodeWithText("192.168.1.20").assertIsDisplayed()
        compose.onNodeWithTag("switch-host").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/home.png")
    }

    /// Out of reach past the first seconds (D342): the bar says the kind,
    /// Not connected, not in the attention colour; the screen is the
    /// matter — why, Try now, and a way to another computer.
    @Test
    fun homeOffline() {
        val offline = workstation.copy(status = away)
        val retried = mutableListOf<String>()
        compose.setContent { Home(hosts = listOf(offline), onRetry = { retried += it }) }
        compose.onNodeWithTag("host-line", useUnmergedTree = true).assertTextEquals("Not connected")
        compose.onNodeWithTag("host-empty-title").assertTextEquals("Can't reach workstation")
        compose.onNodeWithTag("host-empty-action").assertTextEquals("Try now")
        compose.onNodeWithTag("host-empty-choose").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/home-offline.png")
        compose.onNodeWithTag("host-empty-action").performClick()
        assertEquals(listOf(offline.id), retried)
    }

    /// A lost link's first seconds: only "Connecting…" under the name, as
    /// a messenger says it; the list stays, dimmed (D342).
    @Test
    fun homeConnecting() {
        compose.setContent { Home(hosts = listOf(workstation.copy(status = connecting))) }
        compose.onNodeWithTag("host-line", useUnmergedTree = true).assertTextEquals("Connecting…")
        compose.onAllNodesWithTag("host-empty").assertCountEquals(0)
        compose.onRoot().captureRoboImage("screenshots/home-connecting.png")
    }

    /// The host no longer lets this phone in (D250): Action needed, in
    /// the attention colour; the screen says so, with Pair again (D342).
    @Test
    fun homeNotPaired() {
        val refused = workstation.copy(status = notPaired)
        var paired = 0
        compose.setContent { Home(hosts = listOf(refused), onPair = { paired++ }) }
        compose.onNodeWithTag("host-line", useUnmergedTree = true).assertTextEquals("Action needed")
        compose.onNodeWithTag("host-empty-title").assertTextEquals("workstation doesn't let this phone in")
        compose.onNodeWithTag("host-empty-action").assertTextEquals("Pair again")
        compose.onRoot().captureRoboImage("screenshots/home-not-paired.png")
        compose.onNodeWithTag("host-empty-action").performClick()
        assertEquals(1, paired)
    }

    /// Several: the name drops the list, and another host's agent
    /// waiting is the line under it, in words.
    @Test
    fun homeSeveral() {
        compose.setContent { Home(hosts = listOf(workstation, laptop2, mac)) }
        compose.onNodeWithText("laptop is waiting for you").assertIsDisplayed()
        compose.onNodeWithTag("switch-host").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/home-several.png")
    }

    /// The list of hosts: the current one on top, the others with
    /// their state in words, Pair last; a pick switches.
    @Test
    fun homeHosts() {
        val chosen = mutableListOf<String>()
        compose.setContent { Home(hosts = listOf(workstation, laptop2, mac), onChoose = { chosen += it }, sheetUp = true) }
        compose.onNodeWithTag("current-host").assertIsDisplayed()
        compose.onNodeWithText("Waiting for you · 3 sessions").assertIsDisplayed()
        compose.onNodeWithText("Not connected").assertIsDisplayed()
        captureScreenRoboImage("screenshots/home-hosts.png")
        compose.onNodeWithText("Waiting for you · 3 sessions").performClick()
        compose.waitForIdle()
        assertEquals(listOf(laptop2.id), chosen)
        compose.onAllNodesWithTag("hosts").assertCountEquals(0)
    }

    /// The current one's ⋮ holds Forget and nothing of the phone's own
    /// choices (D214).
    @Test
    fun homeHostsMore() {
        compose.setContent { Home(hosts = listOf(workstation.copy(voiceHost = true), laptop2), sheetUp = true) }
        compose.onNodeWithTag("host-more").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("forget").assertExists()
        compose.onAllNodesWithTag("use-for-voice").assertCountEquals(0)
        captureScreenRoboImage("screenshots/home-hosts-more.png")
    }

    /// D214, D255: which host hears the phone is the phone's setting —
    /// ⋮ in home's bar, Settings, Dictation, Runs on — while dictation is
    /// on in two hosts or more: said in words, chosen in a dialog of
    /// Automatic and the hosts.
    @Test
    fun settingsRunsOn() {
        var picked: String? = "unset"
        val hearing = listOf(workstation.copy(voice = true, hears = true), laptop2.copy(voice = true, hears = true, voiceHost = true))
        compose.setContent {
            MolfTheme {
                molf.app.ui.SettingsScreen(
                    hosts = hearing,
                    runsOn = RunsOn.There("laptop"),
                    onBack = {},
                    onVoiceHost = { picked = it },
                    showImages = true,
                    onShowImages = {},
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

    /// D255: dictation on in one host — nothing to choose, no row; the
    /// page says when there will be.
    @Test
    fun settingsWithOneHostThatHears() {
        compose.setContent {
            MolfTheme {
                molf.app.ui.SettingsScreen(
                    hosts = listOf(workstation.copy(voice = true, hears = true), laptop2),
                    runsOn = null,
                    onBack = {},
                    onVoiceHost = {},
                    showImages = true,
                    onShowImages = {},
                )
            }
        }
        compose.onAllNodesWithTag("runs-on").assertCountEquals(0)
        compose.onNodeWithTag("runs-on-none").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/settings-one.png")
    }

    /// D258: a notice about a daemon in the window's words — with one
    /// host it names none, with several it says whose.
    @Composable
    private fun DaemonNotices(daemonOn: String?) = MolfTheme {
        androidx.compose.foundation.layout.Column(
            androidx.compose.ui.Modifier.background(molf.app.ui.Ayu.bg).padding(16.dp),
            verticalArrangement = androidx.compose.foundation.layout.Arrangement.spacedBy(12.dp),
        ) {
            for (trouble in listOf(molf.core.VoiceTrouble.NO_API_KEY, molf.core.VoiceTrouble.DISABLED)) {
                androidx.compose.material3.Text(molf.app.ui.voiceWords(trouble, daemonOn), color = molf.app.ui.Ayu.text)
            }
        }
    }

    @Test
    fun daemonNoticesWithOneHost() {
        compose.setContent { DaemonNotices(null) }
        compose.onNodeWithText("Voice input is off: set “voice.enabled” in daemon.json.").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/notice-daemon-one.png")
    }

    @Test
    fun daemonNoticesWithTwoHosts() {
        compose.setContent { DaemonNotices("laptop") }
        compose.onNodeWithText("Voice input is off on laptop: set “voice.enabled” in its daemon.json.").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/notice-daemon-two.png")
    }

    /// D214, D246: the window's sentences under Runs on, as the core picks
    /// them — the chosen host out of reach is not "dictation off
    /// there".
    @Test
    fun settingsRunsOnAwayOrOff() {
        var runsOn by mutableStateOf<RunsOn>(RunsOn.Away("laptop"))
        compose.setContent {
            MolfTheme {
                molf.app.ui.SettingsScreen(hosts = listOf(workstation, laptop2), runsOn = runsOn, onBack = {}, onVoiceHost = {}, showImages = true, onShowImages = {})
            }
        }
        compose.onNodeWithText("Dictation runs on laptop, and molf can't reach it now.").assertIsDisplayed()
        runsOn = RunsOn.Off("laptop")
        compose.waitForIdle()
        compose.onNodeWithText("Dictation runs on laptop, and it is off there.").assertIsDisplayed()
        runsOn = RunsOn.Automatic
        compose.waitForIdle()
        compose.onNodeWithText("Automatic: the host of the session, or the first one that can hear").assertIsDisplayed()
    }

    /// MB15: whether the phone's terminals show pictures is the phone's
    /// switch, on until turned off; the whole row turns it.
    @Test
    fun settingsShowImagesIsASwitch() {
        var shown by mutableStateOf(true)
        compose.setContent {
            MolfTheme {
                molf.app.ui.SettingsScreen(
                    hosts = listOf(workstation),
                    runsOn = null,
                    onBack = {},
                    onVoiceHost = {},
                    showImages = shown,
                    onShowImages = { shown = it },
                )
            }
        }
        compose.onNodeWithTag("show-images").assertIsOn()
        compose.onNodeWithText("Show images").performClick()
        compose.waitForIdle()
        assertEquals(false, shown)
        compose.onNodeWithTag("show-images").assertIsOff()
        compose.onRoot().captureRoboImage("screenshots/settings-images-off.png")
    }

    @Test
    fun homeMoreLeadsToSettings() {
        var opened = false
        compose.setContent {
            MolfTheme {
                HomeScreen(
                    hosts = listOf(workstation), current = workstation, sessions = homeRows, onChoose = {}, onPair = {}, onLink = {},
                    onForget = {}, onNew = {}, onOpen = { _, _ -> }, menuFor = { noMenu }, onReorder = { _, _, _ -> },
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
    fun homeSwitchOpensTheHostsWithOne() {
        compose.setContent { Home() }
        compose.onAllNodesWithTag("hosts").assertCountEquals(0)
        compose.onNodeWithTag("switch-host").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("current-host").assertIsDisplayed()
        compose.onNodeWithTag("sheet-pair").assertIsDisplayed()
        compose.onAllNodesWithTag("host").assertCountEquals(0)
        captureScreenRoboImage("screenshots/home-hosts-one.png")
    }

    /// Forget waits behind the current one's ⋮, and asks.
    @Test
    fun homeForgetAsks() {
        val forgotten = mutableListOf<String>()
        compose.setContent {
            MolfTheme {
                HomeScreen(
                    hosts = listOf(workstation, laptop2), current = workstation, sessions = homeRows, onChoose = {}, onPair = {}, onLink = {},
                    onForget = { forgotten += it }, onNew = {}, onOpen = { _, _ -> }, menuFor = { noMenu },
                    onReorder = { _, _, _ -> }, sheetUp = true,
                )
            }
        }
        compose.onNodeWithTag("host-more").performClick()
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
        SessionRow(1u, 1u, "fix the tests", "/home/me/projects/molf", running = true, agent = null, mark = null),
        SessionRow(2u, 1u, "nixos", "/home/me/nixos", running = true, agent = null, mark = null),
        SessionRow(3u, 1u, "review voice plan", "/home/me/projects/molf", running = true, agent = null, mark = null),
        SessionRow(4u, 1u, "build", "/home/me/projects/molf", running = true, agent = null, mark = null),
    )

    /// A tap opens; ⋮ drops the session's menu, the same items everywhere
    /// (D149).
    @Test
    fun homeRowTapAndMenu() {
        val opened = mutableListOf<String>()
        val renamed = mutableListOf<String>()
        val menu = SessionMenu(onRename = { renamed += it.name }, onResetName = {}, onStop = {})
        compose.setContent { Home(sessions = reorderRows, onOpen = { opened += it.name }, menu = menu) }
        compose.onNodeWithText("nixos").performClick()
        assertEquals(listOf("nixos"), opened)
        compose.onAllNodesWithTag("session-more")[3].performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("action-stop").assertIsDisplayed()
        captureScreenRoboImage("screenshots/session-menu.png")
        compose.onNodeWithTag("action-rename").performClick()
        assertEquals(listOf("build"), renamed)
        assertEquals(listOf("nixos"), opened)
    }

    /// Held, a row lifts and follows the finger: "build" up past two rows
    /// lands second; released, it opens nothing. A long press
    /// without a move sends nothing.
    @Test
    fun homeRowHeldMoves() {
        val opened = mutableListOf<String>()
        val moves = mutableListOf<Pair<String, Int>>()
        compose.setContent {
            Home(sessions = reorderRows, onOpen = { opened += it.name }, onReorder = { row, index -> moves += Pair(row.name, index) })
        }
        compose.onNodeWithText("review voice plan").performTouchInput { longClick() }
        compose.waitForIdle()
        assertEquals(emptyList<Pair<String, Int>>(), moves)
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
        assertEquals(listOf(Pair("build", 1)), moves)
    }

    /// The top row held and barely moved stays where it is: nothing is
    /// sent.
    @Test
    fun homeTopRowHeldStaysPut() {
        val moves = mutableListOf<Pair<String, Int>>()
        compose.setContent { Home(sessions = reorderRows, onReorder = { row, index -> moves += Pair(row.name, index) }) }
        compose.onNodeWithText("fix the tests").performTouchInput {
            down(center)
            advanceEventTime(viewConfiguration.longPressTimeoutMillis + 100)
            moveBy(Offset(0f, 4f))
            moveBy(Offset(0f, 4f))
            up()
        }
        compose.waitForIdle()
        assertEquals(emptyList<Pair<String, Int>>(), moves)
    }

    /// A row held at the bottom edge scrolls the list and takes the slots
    /// that come into view. The top row starts in the top band, where the
    /// list cannot go, and is carried to the bottom in one move: the
    /// scrolling must start again there (with "in a band" as the key it
    /// did not, and the row landed at 12).
    @Test
    fun homeRowHeldAtTheEdgeScrolls() {
        val many = (1..30).map { SessionRow(it.toULong(), 1u, "row $it", "/home/me", running = true, agent = null, mark = null) }
        val moves = mutableListOf<Pair<String, Int>>()
        compose.setContent { Home(sessions = many, onReorder = { row, index -> moves += Pair(row.name, index) }) }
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

    /// TalkBack moves a row a step at a time.
    @OptIn(androidx.compose.ui.test.ExperimentalTestApi::class)
    @Test
    fun homeRowAccessibilityMoves() {
        val moves = mutableListOf<Pair<String, Int>>()
        compose.setContent { Home(sessions = reorderRows, onReorder = { row, index -> moves += Pair(row.name, index) }) }
        compose.onAllNodesWithTag("session")[1].performCustomAccessibilityActionWithLabel("Move up")
        compose.onAllNodesWithTag("session")[3].performCustomAccessibilityActionWithLabel("Move up")
        compose.onAllNodesWithTag("session")[0].performCustomAccessibilityActionWithLabel("Move down")
        assertEquals(listOf(Pair("nixos", 0), Pair("build", 2), Pair("fix the tests", 1)), moves)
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
        pictures = emptyList(),
    )
    private val fixing = SessionRow(1u, 1u, "fix the tests", "/home/me/projects/molf", running = true, agent = AgentRow("claude-code", AgentDot.WAITING, need = null, message = null, seen = false), mark = SessionMark.WAITING)
    private val noActions = object : TerminalActions {
        override fun resize(cols: Int, rows: Int, cellWidth: Float, cellHeight: Float) {}
        override fun text(text: String) {}
        override fun key(key: String, mods: Int, text: String?) {}
        override fun extraKey(name: String, mods: Int) {}
        override fun paste(text: String) {}
        override fun scroll(rows: Float, col: Int, row: Int): ScrollPosition? = null
        override fun settle(): ScrollPosition? = null
        override fun tap(col: Int, row: Int): Boolean = false
        override fun linkAt(col: Float, row: ULong): String? = null
        override fun pictureAt(col: Float, row: ULong, down: Float): ULong? = null
        override fun viewPicture(image: ULong) {}
        override fun selectWord(col: Float, row: ULong): SelectionSnapshot? = null
        override fun selectExtend(col: Float, row: ULong): SelectionSnapshot? = null
        override fun selectHold(end: Boolean): SelectionSnapshot? = null
        override fun selectClear() {}
        override fun selection(): SelectionSnapshot? = null
        override fun copy(done: (String?) -> Unit) = done(null)
    }

    /// A core that selects what it is told to: the path on row 95 for any
    /// long press, and remembers what the view asked.
    private class Selecting(
        private val mouse: Boolean = false,
        private val link: String? = null,
        private val picture: ULong? = null,
    ) : TerminalActions {
        val asked = mutableListOf<String>()
        var held: SelectionSnapshot? = null
        override fun resize(cols: Int, rows: Int, cellWidth: Float, cellHeight: Float) {}
        override fun text(text: String) {}
        override fun key(key: String, mods: Int, text: String?) {}
        override fun extraKey(name: String, mods: Int) {
            asked += "key $name"
        }
        override fun paste(text: String) {}
        override fun scroll(rows: Float, col: Int, row: Int): ScrollPosition? = null
        override fun settle(): ScrollPosition? = null
        override fun tap(col: Int, row: Int): Boolean {
            asked += "tap $col $row"
            return mouse
        }
        override fun linkAt(col: Float, row: ULong): String? = link
        override fun pictureAt(col: Float, row: ULong, down: Float): ULong? = picture
        override fun viewPicture(image: ULong) {
            asked += "view $image"
        }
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

    /// MB12: a tap is a finger that did not move, asked of the core by its
    /// cell; a swipe is never a tap. The keyboard has its key in the rows,
    /// and HOME, swiped up from ←, goes as the key.
    @Test
    fun terminalTapIsTheProgramsClick() {
        val actions = Selecting(mouse = true)
        compose.setContent {
            MolfTheme { TerminalScreen(menu = noMenu, session = fixing, screen = terminal, extraKeys = defaultKeys, actions = actions, onBack = {}, textLine = false, onTextLine = {}) }
        }
        val view = compose.onNodeWithTag("terminal")
        val paint = android.graphics.Paint().apply {
            val context = androidx.test.core.app.ApplicationProvider.getApplicationContext<android.content.Context>()
            typeface = androidx.core.content.res.ResourcesCompat.getFont(context, R.font.lilex_regular)
            textSize = 13f * context.resources.displayMetrics.scaledDensity
        }
        val cell = paint.measureText("M")
        val height = kotlin.math.floor(paint.fontSpacing * 1.05f)
        view.performTouchInput { click(Offset(5.5f * cell, 3.5f * height)) }
        compose.waitForIdle()
        assertEquals(listOf("tap 5 3"), actions.asked)
        view.performTouchInput { swipeDown(startY = 2f * height, endY = 8f * height) }
        compose.waitForIdle()
        assertEquals(listOf("tap 5 3"), actions.asked)
        compose.onNodeWithTag("key-KEYBOARD").assertIsDisplayed()
        compose.onNodeWithTag("key-LEFT").performTouchInput { swipeUp() }
        compose.waitForIdle()
        assertEquals(listOf("tap 5 3", "key HOME"), actions.asked)
    }

    /// T8: a tap on a link opens it with the phone's own handler, and the
    /// program, though it has the mouse, hears no click.
    @Test
    fun terminalTapOpensALink() {
        val actions = Selecting(mouse = true, link = "https://example.com")
        compose.setContent {
            MolfTheme { TerminalScreen(menu = noMenu, session = fixing, screen = terminal, extraKeys = defaultKeys, actions = actions, onBack = {}, textLine = false, onTextLine = {}) }
        }
        compose.onNodeWithTag("terminal").performTouchInput { click(Offset(40f, 40f)) }
        compose.waitForIdle()
        assertEquals(emptyList<String>(), actions.asked)
        val app = androidx.test.core.app.ApplicationProvider.getApplicationContext<android.app.Application>()
        val started = org.robolectric.Shadows.shadowOf(app).nextStartedActivity
        assertEquals(android.content.Intent.ACTION_VIEW, started?.action)
        assertEquals("https://example.com", started?.dataString)
    }

    /// D365: a picture is a link to itself. A tap on one opens it — and the
    /// program, though it has the mouse, hears no click, nor does the
    /// keyboard come up; a link drawn over a picture is the link.
    @Test
    fun terminalTapOpensAPicture() {
        val actions = Selecting(mouse = true, picture = 5u)
        compose.setContent {
            MolfTheme { TerminalScreen(menu = noMenu, session = fixing, screen = terminal, extraKeys = defaultKeys, actions = actions, onBack = {}, textLine = false, onTextLine = {}) }
        }
        compose.onNodeWithTag("terminal").performTouchInput { click(Offset(40f, 40f)) }
        compose.waitForIdle()
        assertEquals(listOf("view 5"), actions.asked)
    }

    @Test
    fun terminalTapOnALinkOverAPictureOpensTheLink() {
        val actions = Selecting(link = "https://example.com", picture = 5u)
        compose.setContent {
            MolfTheme { TerminalScreen(menu = noMenu, session = fixing, screen = terminal, extraKeys = defaultKeys, actions = actions, onBack = {}, textLine = false, onTextLine = {}) }
        }
        compose.onNodeWithTag("terminal").performTouchInput { click(Offset(40f, 40f)) }
        compose.waitForIdle()
        assertEquals(emptyList<String>(), actions.asked)
    }

    /// The viewer's gestures as the test hears them, and where it says the
    /// picture lies.
    private class Viewing(var at: PictureRect?) : molf.app.ui.ViewerActions {
        val asked = mutableListOf<String>()
        override fun resized(width: Float, height: Float): PictureRect? {
            asked += "resized ${width.toInt()}x${height.toInt()}"
            return at
        }
        override fun zoomed(factor: Float, x: Float, y: Float): PictureRect? {
            asked += "zoomed"
            return at
        }
        override fun panned(dx: Float, dy: Float): PictureRect? {
            asked += "panned"
            return at
        }
        override fun toggled(x: Float, y: Float): PictureRect? {
            asked += "toggled ${x.toInt()},${y.toInt()}"
            return at
        }
    }

    /// MB16: a picture opened to be looked at alone — on the theme's
    /// ground, where the core laid it, with a bar along the bottom while a
    /// more detailed copy comes. The viewer says its size, a double tap
    /// and a drag go to the core, and the arrow closes it.
    @Test
    fun pictureViewer() {
        val copy = quarters()
        val actions = Viewing(PictureRect(0f, 681f, 1170f, 1170f))
        var closed = false
        compose.setContent {
            MolfTheme {
                molf.app.ui.PictureViewer(
                    viewed = molf.core.ViewedPicture("a", 1u, 5u, molf.core.ViewedWhat.Here(1u, 100u, 100u), 0.4f, null),
                    pictures = { picture -> copy.takeIf { picture == 1uL } },
                    actions = actions,
                    onBack = { closed = true },
                )
            }
        }
        compose.waitForIdle()
        assertEquals(listOf("resized 1170x2532"), actions.asked)
        compose.onRoot().captureRoboImage("screenshots/picture-viewer.png")
        compose.onNodeWithTag("picture-viewer").performTouchInput { doubleClick(Offset(300f, 900f)) }
        compose.waitForIdle()
        compose.onNodeWithTag("picture-viewer").performTouchInput { swipeDown() }
        compose.waitForIdle()
        assertTrue("${actions.asked}", actions.asked.containsAll(listOf("toggled 300,900", "panned")))
        compose.onNodeWithTag("picture-back").performClick()
        assertTrue(closed)
    }

    /// A picture still on its way is a frame with its bar; one that cannot
    /// be shown says so.
    @Test
    fun pictureViewerWithoutItsPicture() {
        var viewed by mutableStateOf(molf.core.ViewedPicture("a", 1u, 5u, molf.core.ViewedWhat.Coming(0.4f), null, null))
        compose.setContent {
            MolfTheme { molf.app.ui.PictureViewer(viewed = viewed, pictures = { null }, actions = Viewing(null), onBack = {}) }
        }
        compose.onNodeWithTag("picture-unusable").assertDoesNotExist()
        viewed = viewed.copy(what = molf.core.ViewedWhat.Unusable)
        compose.waitForIdle()
        compose.onNodeWithText("This image can't be shown.").assertIsDisplayed()
    }

    @Test
    fun terminal() {
        compose.setContent {
            MolfTheme { TerminalScreen(menu = noMenu, session = fixing, screen = terminal, extraKeys = defaultKeys, actions = noActions, onBack = {}, textLine = false, onTextLine = {}) }
        }
        compose.onNodeWithTag("key-ESC").assertIsDisplayed()
        compose.onNodeWithText("fix the tests").assertIsDisplayed()
        compose.onNodeWithText("Waiting for you").assertDoesNotExist()
        compose.onRoot().captureRoboImage("screenshots/terminal.png")
    }

    /// A picture of a hundred pixels a side that tells its corners and its
    /// middle apart: four quarters of plain colour, the lower right one
    /// half transparent, and a white square in the middle.
    private fun quarters(): android.graphics.Bitmap {
        val bitmap = android.graphics.Bitmap.createBitmap(100, 100, android.graphics.Bitmap.Config.ARGB_8888)
        val canvas = android.graphics.Canvas(bitmap)
        val paint = android.graphics.Paint()
        fun quarter(x: Float, y: Float, color: Int) {
            paint.color = color
            canvas.drawRect(x, y, x + 50f, y + 50f, paint)
        }
        quarter(0f, 0f, android.graphics.Color.rgb(0xF0, 0x71, 0x78))
        quarter(50f, 0f, android.graphics.Color.rgb(0xAA, 0xD9, 0x4C))
        quarter(0f, 50f, android.graphics.Color.rgb(0x59, 0xC2, 0xFF))
        quarter(50f, 50f, android.graphics.Color.argb(0x80, 0xFF, 0xB4, 0x54))
        paint.color = android.graphics.Color.WHITE
        canvas.drawRect(40f, 40f, 60f, 60f, paint)
        return bitmap
    }

    /// MB15, T16: the pictures of a screen, where the core placed them and
    /// in kitty's three layers. Top to bottom, on a screen scrolled half a
    /// row up — the pictures with the rows:
    /// - under the cells' backgrounds: the green row's own background
    ///   covers the picture, the rows without one let it through;
    /// - under the text: the text is read over it;
    /// - over the text: it hides the text, and its half transparent
    ///   quarter lets some through;
    /// - a part of a picture: the white square of its middle, enlarged,
    ///   and nothing of it beyond the rectangle shown;
    /// - one on its way, four tenths of it here: a frame, a pale fill, a
    ///   bar; and one the phone cannot draw: the frame alone;
    /// - one that begins above the first row, cut at the view's edge.
    @Test
    fun terminalPictures() {
        val copy = quarters()
        fun at(x: Float, y: Float, width: Float, height: Float) = PictureRect(x, y, width, height)
        fun here(layer: PictureLayer, cells: PictureRect) = PictureSnapshot(layer, cells, PictureWhat.Here(1u, cells, cells))
        val middle = at(700f, 500f, 200f, 200f)
        val screen = terminal.copy(
            rows = terminal.rows.mapIndexed { index, row ->
                if (index == 2) RowSnapshot(listOf(SpanSnapshot("test pair::secret_is_single_use ... ok", null, 0x2D4A1Eu, 0u, 0u))) else row
            },
            position = ScrollPosition(86u, 0.5f),
            pictures = listOf(
                here(PictureLayer.BELOW_BACKGROUND, at(40f, 40f, 300f, 150f)),
                here(PictureLayer.BELOW_TEXT, at(500f, 220f, 300f, 150f)),
                here(PictureLayer.OVER_TEXT, at(100f, 420f, 240f, 240f)),
                // The middle fifth of the picture over two hundred pixels:
                // all of it would lie over a thousand.
                PictureSnapshot(PictureLayer.OVER_TEXT, middle, PictureWhat.Here(1u, middle, at(300f, 100f, 1000f, 1000f))),
                PictureSnapshot(PictureLayer.BELOW_TEXT, at(100f, 720f, 400f, 200f), PictureWhat.Coming(0.4f)),
                PictureSnapshot(PictureLayer.BELOW_TEXT, at(600f, 720f, 300f, 200f), PictureWhat.Unusable),
                here(PictureLayer.OVER_TEXT, at(900f, -60f, 120f, 120f)),
            ),
        )
        compose.setContent {
            MolfTheme {
                TerminalScreen(
                    menu = noMenu, session = fixing, screen = screen, extraKeys = defaultKeys, actions = noActions, onBack = {},
                    textLine = false, onTextLine = {}, pictures = { picture -> copy.takeIf { picture == 1uL } },
                )
            }
        }
        compose.onNodeWithTag("terminal").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/terminal-pictures.png")
    }

    /// A picture the core names and the phone no longer holds — let go a
    /// moment ago — draws nothing, and nothing breaks: the next copy of
    /// the screen will not name it.
    @Test
    fun terminalWithAPictureLetGoDrawsTheTextAlone() {
        val cells = PictureRect(100f, 100f, 300f, 300f)
        val screen = terminal.copy(pictures = listOf(PictureSnapshot(PictureLayer.OVER_TEXT, cells, PictureWhat.Here(9u, cells, cells))))
        compose.setContent {
            MolfTheme { TerminalScreen(menu = noMenu, session = fixing, screen = screen, extraKeys = defaultKeys, actions = noActions, onBack = {}, textLine = false, onTextLine = {}) }
        }
        compose.onRoot().captureRoboImage("screenshots/terminal.png")
    }

    /// V8: a host with voice off has no microphone key; the text line stays.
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

    // ------------------------------------------------------------ files (D315)

    /// Story 7: the sheet lists the sessions it was handed, and a tap picks
    /// one; what was shared is named with its size.
    @Test
    fun theSendToSheetPicksASession() {
        val picked = mutableListOf<ULong>()
        val file = Outgoing("Screenshot_20261108.png", 1_234_567) { null }
        compose.setContent {
            MolfTheme {
                molf.app.ui.SendToSheet(listOf(file), "rednite", homeRows.take(2), onPick = { picked += it.id }, onDismiss = {})
            }
        }
        compose.onNodeWithText("Screenshot_20261108.png · 1.2 MB").assertExists()
        compose.onNodeWithText("nixos").performClick()
        assertEquals(listOf(2uL), picked)
    }

    // ------------------------------------------------------------ activity (D342)

    private fun entry(
        seq: ULong,
        kind: molf.core.ActivityKind,
        what: molf.core.ActivityWhat,
        acts: List<molf.core.ActivityAct>,
        done: ULong = 0u,
        total: ULong? = null,
    ) = molf.core.ActivityEntry(seq, kind, what, "h", "rednite", 1u, "api refactor", done, total, acts)

    private val sendingEntry = entry(
        2u,
        molf.core.ActivityKind.PROGRESS,
        molf.core.ActivityWhat.Sending("video.mp4", 1u),
        listOf(molf.core.ActivityAct.STOP),
        done = 1_200_000u,
        total = 3_400_000u,
    )
    private val failedEntry = entry(
        3u,
        molf.core.ActivityKind.FAILURE,
        molf.core.ActivityWhat.NotSent("shot.png", false),
        listOf(molf.core.ActivityAct.RETRY, molf.core.ActivityAct.DISMISS),
    )

    /// The icon is there only with a task or a failure; a host's own
    /// standing does not light it — the host says it itself.
    @Test
    fun theActivityIconShowsOnlyForTasksAndFailures() {
        val hostEntry = entry(1u, molf.core.ActivityKind.NOTE, molf.core.ActivityWhat.Host(HostReason.AWAY), listOf(molf.core.ActivityAct.TRY_AGAIN))
        var entries by androidx.compose.runtime.mutableStateOf(listOf(hostEntry))
        compose.setContent { MolfTheme { molf.app.ui.ActivityButton(entries) {} } }
        compose.onAllNodesWithTag("activity").assertCountEquals(0)
        entries = listOf(sendingEntry, hostEntry)
        compose.onNodeWithTag("activity").assertIsDisplayed()
    }

    /// The sheet: a task with its bar, megabytes and Stop; a failure with
    /// Retry and a cross; each button acts on its own entry.
    @Test
    fun theActivitySheetListsTasksAndFailuresWithTheirActions() {
        val acted = mutableListOf<Pair<ULong, molf.core.ActivityAct>>()
        compose.setContent {
            MolfTheme {
                molf.app.ui.ActivitySheet(listOf(failedEntry, sendingEntry), several = false, onAct = { e, a -> acted += e.seq to a }, onDismiss = {})
            }
        }
        compose.onNodeWithText("Couldn't send shot.png to rednite.").assertExists()
        compose.onNodeWithText("Sending video.mp4").assertExists()
        compose.onNodeWithText("1.2 of 3.4 MB").assertExists()
        compose.onAllNodesWithText("rednite · api refactor").assertCountEquals(2)
        compose.onNodeWithText("Retry").performClick()
        compose.onNodeWithText("Stop").performClick()
        compose.onNodeWithTag("activity-dismiss").performClick()
        assertEquals(
            listOf(3uL to molf.core.ActivityAct.RETRY, 2uL to molf.core.ActivityAct.STOP, 3uL to molf.core.ActivityAct.DISMISS),
            acted,
        )
    }

}
