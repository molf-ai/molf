package molf.app

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import java.io.File

/// The microphone as the daemon wants it (V3): PCM s16le, mono, 16 kHz,
/// in chunks of a tenth of a second. A debug build takes the recording
/// from `dictation.raw` in the app's files directory when that file
/// exists — the emulator's microphone is not to be relied on, and the
/// live layer puts a fixture there with `run-as` instead.
class Recorder(private val context: Context, private val onChunk: (ByteArray) -> Unit) {
    private var thread: Thread? = null
    @Volatile private var running = false

    fun start() {
        running = true
        val fixture = File(context.filesDir, "dictation.raw")
        thread = Thread({
            if (BuildConfig.DEBUG && fixture.exists()) feedFile(fixture) else feedMicrophone()
        }, "recorder").also { it.start() }
    }

    fun stop() {
        running = false
        thread?.join(1000)
        thread = null
    }

    @SuppressLint("MissingPermission")
    private fun feedMicrophone() {
        val minimum = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val record = AudioRecord(MediaRecorder.AudioSource.MIC, RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(minimum, CHUNK * 4))
        if (record.state != AudioRecord.STATE_INITIALIZED) return
        record.startRecording()
        val buffer = ByteArray(CHUNK)
        try {
            while (running) {
                val read = record.read(buffer, 0, buffer.size)
                if (read > 0) onChunk(buffer.copyOf(read))
            }
        } finally {
            record.stop()
            record.release()
        }
    }

    /// The fixture at the microphone's pace, then silence until stopped:
    /// the person still presses the button, as with a real recording.
    private fun feedFile(file: File) {
        val bytes = file.readBytes()
        var at = 0
        while (running) {
            val end = minOf(at + CHUNK, bytes.size)
            onChunk(if (at < end) bytes.copyOfRange(at, end) else ByteArray(CHUNK))
            at = end
            Thread.sleep(100)
        }
    }

    private companion object {
        const val RATE = 16_000
        /// A tenth of a second of 16-bit mono at 16 kHz.
        const val CHUNK = 3200
    }
}
