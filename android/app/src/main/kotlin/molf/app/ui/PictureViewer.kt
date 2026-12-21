package molf.app.ui

import android.graphics.Bitmap
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import kotlin.math.roundToInt
import molf.app.R
import molf.core.PictureRect
import molf.core.ViewedPicture
import molf.core.ViewedWhat

/// What the viewer tells the model. Where the picture lies is the core's
/// arithmetic, the same as the window's viewer (`molf_client::images::view`):
/// each gesture is handed over, and the answer is where the whole picture
/// lies now — `null` while it cannot be laid out yet.
interface ViewerActions {
    fun resized(width: Float, height: Float): PictureRect?
    /// A pinch: `factor` closer around the fingers' middle.
    fun zoomed(factor: Float, x: Float, y: Float): PictureRect?
    fun panned(dx: Float, dy: Float): PictureRect?
    /// A double tap: fitted, or the picture's own size at the finger.
    fun toggled(x: Float, y: Float): PictureRect?
}

/// The viewer as the app shows it: in a window of its own over the
/// terminal's, the whole screen. Drawn in the terminal's window it left
/// the terminal live under it — the keyboard stayed up and typed into the
/// session, the first Back only hid it, and a screen reader read the
/// terminal through the picture. A window of its own has the focus, the
/// Back and the reader to itself; the keyboard, which is the terminal's,
/// is sent away as it opens.
@Composable
fun PictureViewerWindow(
    viewed: ViewedPicture,
    pictures: (ULong) -> Bitmap?,
    actions: ViewerActions,
    onBack: () -> Unit,
) {
    val keyboard = LocalSoftwareKeyboardController.current
    LaunchedEffect(Unit) { keyboard?.hide() }
    Dialog(
        onDismissRequest = onBack,
        // As wide as the screen, and under the system's bars as the
        // terminal is: the ground is the theme's from edge to edge.
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        // Nothing of the terminal shows around the viewer to be dimmed.
        val window = (LocalView.current.parent as? DialogWindowProvider)?.window
        SideEffect { window?.setDimAmount(0f) }
        Box(Modifier.fillMaxSize().semantics { testTagsAsResourceId = true }) {
            PictureViewer(viewed, pictures, actions, onBack)
        }
    }
}

/// The copy last drawn as Compose draws it: wrapped once, not at every
/// frame of a pinch.
private class Wrapped {
    private var of: Bitmap? = null
    private var image: ImageBitmap? = null

    fun image(bitmap: Bitmap): ImageBitmap {
        image?.takeIf { of === bitmap }?.let { return it }
        return bitmap.asImageBitmap().also {
            of = bitmap
            image = it
        }
    }
}

/// A picture of the terminal opened to be looked at alone:
/// whole and centred on the theme's ground as it opens; a pinch zooms, a
/// drag moves it while it is larger than the screen, a double tap goes
/// between fitted and closer. Back closes it. While the picture — or a
/// more detailed copy for the zoom — is on its way, the same frame and
/// bar as in the terminal say so.
@Composable
fun PictureViewer(
    viewed: ViewedPicture?,
    pictures: (ULong) -> Bitmap?,
    actions: ViewerActions,
    onBack: () -> Unit,
) {
    var size by remember { mutableStateOf(IntSize.Zero) }
    var at by remember { mutableStateOf<PictureRect?>(null) }
    val wrapped = remember { Wrapped() }
    val here = viewed?.what as? ViewedWhat.Here
    // Laid out when there is what to lay out, and again when the screen
    // turns: the core fits a picture that was fitted and keeps the zoom of
    // one that was not.
    // The size this pass was composed with: read inside, a later one would be
    // laid out twice, by this effect and by its own.
    val laid = size
    LaunchedEffect(laid, here?.width, here?.height) {
        if (laid != IntSize.Zero) at = actions.resized(laid.width.toFloat(), laid.height.toFloat())
    }
    val description = stringResource(R.string.picture_viewer)
    Box(
        Modifier
            .fillMaxSize()
            .background(Ayu.bg)
            .onSizeChanged { size = it }
            .pointerInput(Unit) {
                detectTransformGestures { centroid, pan, zoom, _ ->
                    if (zoom != 1f) actions.zoomed(zoom, centroid.x, centroid.y)?.let { at = it }
                    if (pan != Offset.Zero) actions.panned(pan.x, pan.y)?.let { at = it }
                }
            }
            .pointerInput(Unit) {
                detectTapGestures(onDoubleTap = { point -> actions.toggled(point.x, point.y)?.let { at = it } })
            }
            .semantics { contentDescription = description }
            .testTag("picture-viewer"),
    ) {
        val what = viewed?.what
        Canvas(Modifier.fillMaxSize()) {
            // A square in the middle for a picture whose shape is not
            // known yet, or never will be.
            val side = minOf(this.size.width, this.size.height) * 0.6f
            val corner = Offset((this.size.width - side) / 2f, (this.size.height - side) / 2f)
            val line = Stroke(1.dp.toPx())
            when (what) {
                is ViewedWhat.Here -> {
                    val rect = at ?: return@Canvas
                    // Asked for as the frame is drawn: a copy let go a
                    // moment ago is not there, and is not drawn.
                    val bitmap = pictures(what.picture) ?: return@Canvas
                    // Each edge to its own pixel: a width rounded apart
                    // from its corner makes the far edge tremble by a
                    // pixel as the picture is dragged.
                    val (left, top) = rect.x.roundToInt() to rect.y.roundToInt()
                    val (right, bottom) = (rect.x + rect.width).roundToInt() to (rect.y + rect.height).roundToInt()
                    drawImage(
                        wrapped.image(bitmap),
                        dstOffset = IntOffset(left, top),
                        dstSize = IntSize((right - left).coerceAtLeast(1), (bottom - top).coerceAtLeast(1)),
                        // Its pixels are countable once they are large.
                        filterQuality = if (rect.width > what.width.toFloat() * 3f) FilterQuality.None else FilterQuality.Low,
                    )
                }
                is ViewedWhat.Coming -> {
                    drawRect(Ayu.border.copy(alpha = 0.4f), corner, Size(side, side))
                    drawRect(Ayu.border, corner, Size(side, side), style = line)
                    what.part?.let { part ->
                        val thick = 2.dp.toPx()
                        drawRect(Ayu.dim, Offset(corner.x, corner.y + side - thick), Size(side * part.coerceIn(0f, 1f), thick))
                    }
                }
                is ViewedWhat.Unusable -> drawRect(Ayu.border, corner, Size(side, side), style = line)
                null -> {}
            }
            // A more detailed copy is on its way for this zoom: a bar along
            // the bottom edge, over the copy drawn meanwhile.
            viewed?.finer?.let { part ->
                val thick = 2.dp.toPx()
                drawRect(Ayu.dim, Offset(0f, this.size.height - thick), Size(this.size.width * part.coerceIn(0f, 1f), thick))
            }
        }
        if (what is ViewedWhat.Unusable) {
            Text(
                stringResource(R.string.picture_unusable),
                style = MaterialTheme.typography.bodySmall,
                color = Ayu.muted,
                modifier = Modifier.align(Alignment.Center).testTag("picture-unusable"),
            )
        }
        // Clear of the system's bars: the viewer is under them.
        IconButton(onClick = onBack, modifier = Modifier.windowInsetsPadding(WindowInsets.safeDrawing).padding(4.dp).testTag("picture-back")) {
            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back), tint = Ayu.text)
        }
    }
}
