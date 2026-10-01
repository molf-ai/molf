package molf.app.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import molf.app.R

/// The desktop's Ayu Dark, as the mockup has it. One theme: the phone is
/// looked at in the dark more often than not, and a light one is a knob
/// for later.
object Ayu {
    val bg = Color(0xFF0B0E14)
    val bar = Color(0xFF131721)
    val border = Color(0xFF232833)
    val row = Color(0xFF1A1F29)
    val key = Color(0xFF1A1F29)
    /// A held row, lifted over the list.
    val lifted = Color(0xFF1F2430)
    /// The dashed edge of an empty section while a row is carried.
    val zone = Color(0xFF3A4150)
    /// The circle behind the current computer's picture.
    val badge = Color(0xFF232B3A)
    val keyBorder = Color(0xFF2C323D)
    val text = Color(0xFFE6E1CF)
    val muted = Color(0xFF9BA0A8)
    val dim = Color(0xFF6C7380)
    val cwd = Color(0xFF8A909A)
    val accent = Color(0xFF59C2FF)
    val green = Color(0xFFAAD94C)
    val orange = Color(0xFFFFB454)
    val red = Color(0xFFF07178)
    val terminalText = Color(0xFFD5D2C8)
}

val PlexSans = FontFamily(
    Font(R.font.ibm_plex_sans_regular, FontWeight.Normal),
    Font(R.font.ibm_plex_sans_semibold, FontWeight.SemiBold),
)

val Lilex = FontFamily(
    Font(R.font.lilex_regular, FontWeight.Normal),
    Font(R.font.lilex_bold, FontWeight.Bold),
)

private val typography = Typography(
    titleMedium = TextStyle(fontFamily = PlexSans, fontWeight = FontWeight.SemiBold, fontSize = 15.sp, color = Ayu.text),
    bodyLarge = TextStyle(fontFamily = PlexSans, fontSize = 15.sp, color = Ayu.text),
    bodyMedium = TextStyle(fontFamily = PlexSans, fontSize = 13.sp, lineHeight = 19.sp, color = Ayu.muted),
    bodySmall = TextStyle(fontFamily = PlexSans, fontSize = 12.sp, color = Ayu.cwd),
    labelMedium = TextStyle(fontFamily = PlexSans, fontWeight = FontWeight.SemiBold, fontSize = 12.sp, color = Ayu.muted),
    labelSmall = TextStyle(fontFamily = Lilex, fontSize = 13.sp, color = Ayu.text),
)

/// The theme, and the background under everything: a screen drawn alone
/// — in a screenshot test — is on Ayu's ground, not on white.
@Composable
fun MolfTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = darkColorScheme(
            background = Ayu.bg,
            surface = Ayu.bg,
            surfaceVariant = Ayu.row,
            primary = Ayu.accent,
            onPrimary = Color(0xFF1F2430),
            onBackground = Ayu.text,
            onSurface = Ayu.text,
            onSurfaceVariant = Ayu.muted,
            outline = Ayu.keyBorder,
            error = Ayu.red,
        ),
        typography = typography,
    ) {
        androidx.compose.material3.Surface(color = Ayu.bg, contentColor = Ayu.text, content = content)
    }
}
