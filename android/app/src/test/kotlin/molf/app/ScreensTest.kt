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
import molf.app.ui.SessionsScreen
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
        compose.setContent { MolfTheme { SessionsScreen(host = workstation, sessions = rows, onBack = {}, onOpen = {}) } }
        compose.onNodeWithText("fix the tests").assertIsDisplayed()
        compose.onRoot().captureRoboImage("screenshots/sessions.png")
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
