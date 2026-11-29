package molf.app

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Handler
import android.os.Looper
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import molf.core.CoreInterface

/// The phone's copies of the pictures its terminals draw (MB15, D364).
///
/// Which pictures there are, which to ask a daemon for and which to keep
/// is the core's. Here is what only Android can do: turn the PNG a picture
/// travelled as into a bitmap, and free it. A copy is known to both sides
/// by the number the core gave it; the core says when one arrived and when
/// one is not needed any more, and hears back what a copy weighs.
///
/// A bitmap is put among the held ones by the thread that decoded it,
/// before the core hears of it: whatever frame the core's word then leads
/// to finds it there, however the main thread orders its work. It is read
/// by the terminal as it draws, and taken out and recycled on that same
/// main thread — a bitmap recycled under a frame that draws it is a crash.
class Pictures(
    /// Where a PNG is decoded: megabytes of pixels, never on the thread
    /// that draws nor on the core's, which told of it.
    private val decoding: CoroutineScope,
    private val onMain: (() -> Unit) -> Unit = ::onMainThread,
) {
    private val held = java.util.concurrent.ConcurrentHashMap<ULong, Bitmap>()

    /// The copy a frame draws; on the main thread.
    operator fun get(picture: ULong): Bitmap? = held[picture]

    /// The core handed over `png`, to be kept as copy `picture` with each
    /// side reduced by `reduction`. Called on a thread of the core's.
    fun arrived(core: CoreInterface, picture: ULong, png: ByteArray, reduction: UInt) {
        decoding.launch {
            val bitmap = decode(png, reduction.toInt())
            if (bitmap == null) {
                core.pictureUndecodable(picture)
                return@launch
            }
            // There before the core hears of it: the screen the core then
            // says to draw finds its picture. Should the core not want it
            // after all, it says so next, and that comes after this.
            held[picture] = bitmap
            core.pictureDecoded(picture, bitmap.allocationByteCount.toULong())
        }
    }

    /// No screen names the copy any more. Its memory goes back now, not
    /// when the collector gets to it: a bitmap's pixels are outside the
    /// heap it counts.
    fun dropped(picture: ULong) = onMain { held.remove(picture)?.recycle() }

    companion object {
        /// The PNG as a bitmap, every `reduction`th pixel of it each way:
        /// the platform's own decoder reduces while it reads, so the
        /// picture at its full size never exists here. `null` when it is
        /// no picture, or there is no memory for it.
        internal fun decode(png: ByteArray, reduction: Int): Bitmap? {
            val options = BitmapFactory.Options().apply { inSampleSize = reduction }
            return try {
                BitmapFactory.decodeByteArray(png, 0, png.size, options)
            } catch (e: OutOfMemoryError) {
                null
            }
        }

        private val main by lazy { Handler(Looper.getMainLooper()) }

        private fun onMainThread(block: () -> Unit) {
            if (Looper.myLooper() == Looper.getMainLooper()) block() else main.post(block)
        }
    }
}
