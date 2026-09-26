package molf.app

import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.assertIsDisplayed
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.github.takahirom.roborazzi.captureRoboImage
import molf.app.ui.HostsScreen
import molf.app.ui.MolfTheme
import molf.app.ui.PairScreen
import molf.app.ui.SessionActionsSheet
import molf.app.ui.SessionsScreen
import molf.app.ui.DefaultExtraKeys
import molf.app.ui.TerminalActions
import molf.app.ui.TerminalScreen
import molf.core.CursorSnapshot
import molf.core.RowSnapshot
import molf.core.ScreenSnapshot
import molf.core.SpanSnapshot
import molf.core.AgentDot
import molf.core.AgentRow
import molf.core.HostInfo
import molf.core.HostState
import molf.core.SessionRow
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/// Layer 2 (plan/mobile.md, "Проверки"): every screen of the mockup, drawn
/// on the JVM and compared with the reference image in `screenshots/`.
/// The screens take their state as values, so no daemon is needed here.
@RunWith(AndroidJUnit4::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w390dp-h844dp-xxhdpi")
class ScreensTest {
    @get:Rule
    val compose = createComposeRule()

    private val workstation = HostInfo(
        id = "ab".repeat(32),
        name = "workstation",
        addrs = listOf("192.168.1.20:7337", "100.64.3.7:7337"),
        state = HostState.CONNECTED,
        sessions = 5u,
        waiting = 1u,
    )
    private val laptop = HostInfo(
        id = "cd".repeat(32),
        name = "laptop",
        addrs = listOf("100.88.14.2:7337"),
        state = HostState.OFFLINE,
        sessions = 0u,
        waiting = 0u,
    )

    @Test
    fun hosts() {
        compose.setContent { MolfTheme { HostsScreen(hosts = listOf(workstation, laptop), onOpen = {}, onPair = {}, onForget = {}) } }
        compose.onNodeWithText("workstation").assertIsDisplayed()
        compose.onNodeWithText("100.88.14.2 · unreachable, retrying").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/hosts.png")
    }

    @Test
    fun hostsEmpty() {
        compose.setContent { MolfTheme { HostsScreen(hosts = emptyList(), onOpen = {}, onPair = {}, onForget = {}) } }
        compose.onNodeWithTag("pair").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/hosts-empty.png")
    }

    @Test
    fun sessions() {
        val rows = listOf(
            SessionRow(1u, 1u, "fix the tests", "/home/me/projects/molf", pinned = true, running = true, agent = AgentRow("claude", AgentDot.WAITING, seen = false)),
            SessionRow(2u, 1u, "nixos", "/home/me/nixos", pinned = false, running = true, agent = AgentRow("claude", AgentDot.WORKING, seen = false)),
            SessionRow(3u, 1u, "review voice plan", "/home/me/projects/molf", pinned = false, running = true, agent = AgentRow("codex", AgentDot.DONE, seen = false)),
            SessionRow(4u, 1u, "build", "/home/me/projects/molf", pinned = false, running = true, agent = null),
            SessionRow(5u, 1u, "~", "/home/me", pinned = false, running = true, agent = null),
        )
        compose.setContent { MolfTheme { SessionsScreen(host = workstation, sessions = rows, onBack = {}, onOpen = {}, onNew = {}, onActions = {}) } }
        compose.onNodeWithText("fix the tests").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/sessions.png")
    }

    @Test
    fun sessionActions() {
        val build = SessionRow(4u, 1u, "build", "/home/me/projects/molf", pinned = false, running = true, agent = null)
        compose.setContent {
            MolfTheme {
                androidx.compose.foundation.layout.Box {
                    SessionsScreen(host = workstation, sessions = listOf(build), onBack = {}, onOpen = {}, onNew = {}, onActions = {})
                    SessionActionsSheet(session = build, onDismiss = {}, onRename = {}, onPin = {}, onResetName = {}, onStop = {})
                }
            }
        }
        compose.onNodeWithTag("action-stop").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/session-actions.png")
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
        override fun paste(text: String) {}
        override fun scroll(rows: Int) {}
    }

    @Test
    fun terminal() {
        compose.setContent {
            MolfTheme { TerminalScreen(session = fixing, screen = terminal, extraKeys = DefaultExtraKeys, actions = noActions, onBack = {}, textLine = false, onTextLine = {}) }
        }
        compose.onNodeWithTag("key-ESC").assertIsDisplayed()
        compose.onNodeWithText("Waiting for you").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/terminal.png")
    }

    @Test
    fun terminalDictating() {
        compose.setContent {
            MolfTheme {
                TerminalScreen(
                    session = fixing, screen = terminal, extraKeys = DefaultExtraKeys, actions = noActions, onBack = {},
                    textLine = false, onTextLine = {}, dictation = Dictation("ab".repeat(32), 1u, seconds = 7f, level = 0.6f),
                )
            }
        }
        compose.onNodeWithTag("recording").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/terminal-dictating.png")
    }

    @Test
    fun terminalTextLine() {
        compose.setContent {
            MolfTheme { TerminalScreen(session = fixing, screen = terminal, extraKeys = DefaultExtraKeys, actions = noActions, onBack = {}, textLine = true, onTextLine = {}) }
        }
        compose.onNodeWithTag("text-line").assertIsDisplayed()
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
