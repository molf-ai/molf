package molf.app.ui

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.NotFoundException
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer
import java.util.concurrent.Executors
import kotlinx.coroutines.launch
import molf.app.PairError
import molf.app.R

/// The Pair a host screen (mockup 5): the camera over the whole
/// screen under the bar, looking for the QR, with the viewfinder's
/// brackets in the middle and, over the picture at the bottom, how to get
/// a code and a button for a pasted link. `camera` is off in the JVM
/// screenshots, where there is none. Whole, not in a box: the preview is
/// a surface of its own that the box's corners could not clip, and a
/// bigger picture reads a code from further away.
@Composable
fun PairScreen(
    pairing: Boolean,
    error: PairError?,
    onBack: () -> Unit,
    onLink: (String) -> Unit,
    camera: Boolean = true,
) {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    Box(Modifier.fillMaxSize().background(Ayu.bg).testTag("pair-screen")) {
        Column(Modifier.fillMaxSize()) {
            TopBar {
                IconButton(onClick = onBack, modifier = Modifier.testTag("back")) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back), tint = Ayu.text)
                }
                Text(stringResource(R.string.pair_a_host), style = MaterialTheme.typography.titleMedium)
            }
            Box(Modifier.weight(1f).fillMaxWidth()) {
                if (camera) Scanner(onLink = onLink)
                Box(Modifier.size(250.dp).align(Alignment.Center)) { Corners() }
                Column(
                    Modifier
                        .fillMaxWidth()
                        .align(Alignment.BottomCenter)
                        .background(Ayu.bg.copy(alpha = 0.82f))
                        .padding(horizontal = 32.dp, vertical = 20.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Text(stringResource(R.string.scan_hint), style = MaterialTheme.typography.bodyLarge, textAlign = TextAlign.Center)
                    Spacer(Modifier.height(8.dp))
                    Text(stringResource(R.string.scan_how), style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
                    if (pairing) {
                        Spacer(Modifier.height(16.dp))
                        Text(stringResource(R.string.pairing), style = MaterialTheme.typography.bodyMedium, color = Ayu.accent, modifier = Modifier.testTag("pairing"))
                    }
                    if (error != null) {
                        Spacer(Modifier.height(16.dp))
                        val text = when (error) {
                            PairError.NotALink -> R.string.pair_not_a_link
                            PairError.Unreachable -> R.string.pair_unreachable
                            PairError.Refused -> R.string.pair_refused
                            PairError.Failed -> R.string.pair_failed
                        }
                        Text(stringResource(text), style = MaterialTheme.typography.bodyMedium, color = Ayu.red, textAlign = TextAlign.Center, modifier = Modifier.testTag("pair-error"))
                    }
                    Spacer(Modifier.height(20.dp))
                    OutlinedButton(
                        onClick = { scope.launch { clipboard.text()?.let(onLink) } },
                        enabled = !pairing,
                        modifier = Modifier.fillMaxWidth().height(44.dp).testTag("paste"),
                        shape = RoundedCornerShape(6.dp),
                        colors = ButtonDefaults.outlinedButtonColors(containerColor = Ayu.key, contentColor = Ayu.text),
                    ) {
                        Text(stringResource(R.string.paste_link), style = MaterialTheme.typography.bodyLarge)
                    }
                }
            }
        }
    }
}

/// The four accent brackets of the viewfinder: two sides of each corner,
/// as the mockup draws them. A guide for the eye only — the code is read
/// from the whole frame.
@Composable
private fun Corners() {
    androidx.compose.foundation.Canvas(Modifier.fillMaxSize()) {
        val arm = 36.dp.toPx()
        val stroke = 2.dp.toPx()
        val radius = 8.dp.toPx()
        val w = size.width
        val h = size.height
        fun bracket(x: Float, y: Float, dx: Float, dy: Float) {
            val path = androidx.compose.ui.graphics.Path().apply {
                moveTo(x, y + dy * arm)
                lineTo(x, y + dy * radius)
                quadraticTo(x, y, x + dx * radius, y)
                lineTo(x + dx * arm, y)
            }
            drawPath(path, Ayu.accent, style = androidx.compose.ui.graphics.drawscope.Stroke(width = stroke))
        }
        bracket(0f, 0f, 1f, 1f)
        bracket(w, 0f, -1f, 1f)
        bracket(0f, h, 1f, -1f)
        bracket(w, h, -1f, -1f)
    }
}

/// CameraX preview with a ZXing analyser on the frames; the first link
/// decoded is handed on once. Without the permission, a button asks
/// for it.
@Composable
private fun Scanner(onLink: (String) -> Unit) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current
    var granted by remember {
        mutableStateOf(ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED)
    }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted = it }
    if (!granted) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.padding(24.dp)) {
                Text(stringResource(R.string.camera_off), style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
                Spacer(Modifier.height(12.dp))
                Button(onClick = { ask.launch(Manifest.permission.CAMERA) }) { Text(stringResource(R.string.camera_allow)) }
            }
        }
        return
    }
    val executor = remember { Executors.newSingleThreadExecutor() }
    val reader = remember {
        MultiFormatReader().apply { setHints(mapOf(DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE))) }
    }
    var delivered by remember { mutableStateOf(false) }
    AndroidView(
        factory = { ctx ->
            PreviewView(ctx).also { view ->
                val provider = ProcessCameraProvider.getInstance(ctx)
                provider.addListener({
                    val cameraProvider = provider.get()
                    val preview = Preview.Builder().build().also { it.surfaceProvider = view.surfaceProvider }
                    val analysis = ImageAnalysis.Builder()
                        .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                        .build()
                    analysis.setAnalyzer(executor) { image ->
                        val link = if (delivered) null else decode(reader, image)
                        image.close()
                        if (link != null && !delivered && link.startsWith("molf://pair")) {
                            delivered = true
                            view.post { onLink(link) }
                        }
                    }
                    cameraProvider.unbindAll()
                    cameraProvider.bindToLifecycle(lifecycle, CameraSelector.DEFAULT_BACK_CAMERA, preview, analysis)
                }, ContextCompat.getMainExecutor(ctx))
            }
        },
        modifier = Modifier.fillMaxSize(),
    )
}

private fun decode(reader: MultiFormatReader, image: ImageProxy): String? {
    val plane = image.planes[0]
    val buffer = plane.buffer
    val bytes = ByteArray(buffer.remaining()).also { buffer.get(it) }
    val source = PlanarYUVLuminanceSource(bytes, plane.rowStride, image.height, 0, 0, image.width, image.height, false)
    return try {
        reader.decodeWithState(BinaryBitmap(HybridBinarizer(source))).text
    } catch (_: NotFoundException) {
        null
    } finally {
        reader.reset()
    }
}
