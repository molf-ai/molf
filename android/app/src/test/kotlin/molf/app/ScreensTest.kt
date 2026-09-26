package molf.app

import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.assertTextContains
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.github.takahirom.roborazzi.captureRoboImage
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/// Layer 2 (plan/mobile.md, "Проверки"): every screen of the mockup, drawn
/// on the JVM and compared with the reference image in `screenshots/`. The
/// core is the real one, loaded as the host's `.so` through JNA.
@RunWith(AndroidJUnit4::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xxhdpi")
class ScreensTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun hello() {
        compose.setContent { App() }
        compose.onNodeWithTag("hello").assertTextContains("molf core", substring = true)
        compose.onRoot().captureRoboImage("screenshots/hello.png")
    }
}
