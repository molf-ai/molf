package molf.app.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Typeface
import android.text.InputType
import android.view.GestureDetector
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.OverScroller
import androidx.core.content.res.ResourcesCompat
import molf.app.R
import molf.core.ScreenSnapshot
import molf.core.ScrollPosition
import kotlin.math.floor

/// The terminal (MB2, MB6): draws the core's copy of the screen run by run
/// on a Canvas, and hands the keyboard straight to the pty. There is no
/// engine here — the daemon sent cells, this view paints them — and no
/// text field: the input connection is `TYPE_NULL`, so the keyboard
/// suggests nothing and holds no composing text, like Termux's.
class TerminalView(context: Context) : View(context) {
    interface Host {
        /// The view fits this many cells now; the pty follows (MB3).
        fun onResize(cols: Int, rows: Int)
        fun onText(text: String)
        /// A key by the engine's name with modifier bits (1 shift, 2 ctrl, 4 alt).
        fun onKey(key: String, mods: Int, text: String?)
        /// Rows — any fraction of one — negative for older, and the cell
        /// under the finger: a program with the mouse gets the swipe as its
        /// wheel there (D107). Otherwise the answer is where the picture is
        /// now (T7), `null` while it is the program's.
        fun onScroll(rows: Float, col: Int, row: Int): ScrollPosition?
        /// The finger is off and nothing carries the picture on.
        fun onSettle(): ScrollPosition?
        /// CTRL or ALT held from the rows for the next key, and released.
        fun takeStickyMods(): Int
    }

    var host: Host? = null

    /// The cursor of the terminal a dictation goes to is red (V5).
    var cursorRed: Boolean = false
        set(value) {
            if (field != value) {
                field = value
                invalidate()
            }
        }

    private val text = Paint(Paint.ANTI_ALIAS_FLAG or Paint.SUBPIXEL_TEXT_FLAG).apply {
        typeface = ResourcesCompat.getFont(context, R.font.lilex_regular)
        textSize = 13f * resources.displayMetrics.scaledDensity
    }
    private val bold = ResourcesCompat.getFont(context, R.font.lilex_bold) ?: Typeface.MONOSPACE
    private val regular = text.typeface
    private val fill = Paint()
    private val cellWidth: Float = text.measureText("M")
    private val cellHeight: Float = floor(text.fontSpacing * 1.05f)
    private val baseline: Float = -text.fontMetrics.ascent + (cellHeight - (text.fontMetrics.descent - text.fontMetrics.ascent)) / 2f
    private var cols = 0
    private var rows = 0
    private var screen: ScreenSnapshot? = null

    /// Where the picture is (T7). The core moves it the moment a finger
    /// does, and this view draws that at once rather than waiting for the
    /// next copy of the screen: a copy is a recomposition away, and while
    /// the finger is down it would bring a position a frame old.
    private var position: ScrollPosition? = null
    private var touching = false
    private val fling = OverScroller(context)
    private var flingY = 0

    private val flingStep = object : Runnable {
        override fun run() {
            if (!fling.computeScrollOffset()) return settle()
            val dy = fling.currY - flingY
            flingY = fling.currY
            val before = position
            if (dy != 0) moveBy(dy.toFloat(), lastX, lastY)
            // Against an end of history the picture stops, and so does the
            // fling; a program's wheel has no end to tell of.
            if (dy != 0 && before != null && position == before) {
                fling.forceFinished(true)
                return settle()
            }
            postOnAnimation(this)
        }
    }
    private var lastX = 0f
    private var lastY = 0f

    private fun moveBy(pixels: Float, x: Float, y: Float) {
        val col = (x / cellWidth).toInt().coerceIn(0, maxOf(0, cols - 1))
        val row = (y / cellHeight).toInt().coerceIn(0, maxOf(0, rows - 1))
        val moved = host?.onScroll(pixels / cellHeight, col, row) ?: return
        if (moved != position) {
            position = moved
            invalidate()
        }
    }

    private fun settle() {
        val rest = host?.onSettle() ?: return
        if (rest != position) {
            position = rest
            invalidate()
        }
    }

    private val gestures = GestureDetector(context, object : GestureDetector.SimpleOnGestureListener() {
        override fun onDown(e: MotionEvent): Boolean {
            fling.forceFinished(true)
            removeCallbacks(flingStep)
            touching = true
            return true
        }

        override fun onSingleTapUp(e: MotionEvent): Boolean {
            takeFocus()
            val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
            imm.showSoftInput(this@TerminalView, 0)
            return true
        }

        override fun onScroll(e1: MotionEvent?, e2: MotionEvent, distanceX: Float, distanceY: Float): Boolean {
            // A finger dragging down shows older rows: the history scrolls up.
            lastX = e2.x
            lastY = e2.y
            moveBy(distanceY, e2.x, e2.y)
            return true
        }

        override fun onFling(e1: MotionEvent?, e2: MotionEvent, velocityX: Float, velocityY: Float): Boolean {
            // The platform's own deceleration, as every list on the phone
            // has it: the picture is where the finger threw it.
            flingY = 0
            fling.fling(0, 0, 0, (-velocityY).toInt(), 0, 0, Int.MIN_VALUE / 2, Int.MAX_VALUE / 2)
            postOnAnimation(flingStep)
            return true
        }
    })

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES
    }

    /// The keyboard's target is this view. Hosted by Compose, a plain
    /// `requestFocus` can be refused by the holder; the parent is asked
    /// for the child's focus as well, and the outcome is logged, because a
    /// terminal nobody can type into is the bug to see first.
    fun takeFocus() {
        val ok = requestFocus()
        if (!isFocused) (parent as? android.view.ViewGroup)?.requestChildFocus(this, this)
        android.util.Log.i("molf", "terminal focus requested=$ok focused=$isFocused")
    }

    /// The daemon's picture, whole. The accessibility description is the
    /// screen's text: what a reader — or `uiautomator` in the live layer
    /// — sees of the terminal.
    fun show(snapshot: ScreenSnapshot) {
        screen = snapshot
        if (!touching && fling.isFinished) position = snapshot.position
        contentDescription = viewport(snapshot).joinToString("\n") { row -> row.spans.joinToString("") { it.text }.trimEnd() }
        invalidate()
    }

    /// The daemon's viewport among the rows the snapshot holds.
    private fun viewport(snapshot: ScreenSnapshot) =
        snapshot.rows.drop((snapshot.scrollOffset - snapshot.firstRow).toInt()).take(snapshot.scrollLen.toInt())

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        val newCols = maxOf(1, floor(w / cellWidth).toInt())
        val newRows = maxOf(1, floor(h / cellHeight).toInt())
        if (newCols != cols || newRows != rows) {
            cols = newCols
            rows = newRows
            host?.onResize(cols, rows)
        }
    }

    fun cells(): Pair<Int, Int> = cols to rows

    override fun onDraw(canvas: Canvas) {
        val screen = screen
        // "Default" is the phone's own colour (spec/mobile.md, "Цвета"):
        // the daemon's defaults are whatever theme a window last set, or
        // none, and the phone never sends its own palette.
        val background = Color.rgb(0x0B, 0x0E, 0x14)
        val defaultFg = Color.rgb(0xD5, 0xD2, 0xC8)
        // The view's own rectangle, not the canvas's clip: hosted in
        // Compose, a `drawColor` painted over the bar on the JVM.
        fill.color = background
        canvas.drawRect(0f, 0f, width.toFloat(), height.toFloat(), fill)
        if (screen == null) return
        val at = position ?: screen.position
        // The picture is drawn from the row at its top edge, shifted up by
        // the part of it already scrolled past; one row more than fits
        // fills the gap that leaves at the bottom.
        val shift = at.fraction * cellHeight
        for (line in 0..rows) {
            val index = (at.top.toLong() + line - screen.firstRow.toLong()).toInt()
            val row = screen.rows.getOrNull(index) ?: continue
            val top = line * cellHeight - shift
            var col = 0
            for (span in row.spans) {
                val width = when (span.cells.toInt()) {
                    0 -> span.text.codePointCount(0, span.text.length)
                    1 -> span.text.codePointCount(0, span.text.length) * 2
                    2 -> 1
                    else -> 2
                }
                val left = col * cellWidth
                span.bg?.let {
                    fill.color = rgb(it)
                    canvas.drawRect(left, top, left + width * cellWidth, top + cellHeight, fill)
                }
                text.color = span.fg?.let { rgb(it) } ?: defaultFg
                text.typeface = if (span.attrs.toInt() and 1 != 0) bold else regular
                text.alpha = if (span.attrs.toInt() and 16 != 0) 140 else 255
                text.isUnderlineText = span.attrs.toInt() and 4 != 0
                text.isStrikeThruText = span.attrs.toInt() and 8 != 0
                when (span.cells.toInt()) {
                    0 -> canvas.drawText(span.text, left, top + baseline, text)
                    1 -> {
                        // Wide: each character sits in two columns.
                        var x = left
                        var i = 0
                        while (i < span.text.length) {
                            val cp = span.text.codePointAt(i)
                            val n = Character.charCount(cp)
                            canvas.drawText(span.text, i, i + n, x, top + baseline, text)
                            x += 2 * cellWidth
                            i += n
                        }
                    }
                    else -> canvas.drawText(span.text, left, top + baseline, text)
                }
                col += width
            }
        }
        screen.cursor?.let { cursor ->
            val absolute = screen.scrollOffset.toLong() + cursor.row.toLong()
            val line = absolute - at.top.toLong()
            if (line < 0 || line > rows) return@let
            val left = cursor.col.toInt() * cellWidth
            val top = line * cellHeight - shift
            fill.color = if (cursorRed) Color.rgb(0xF0, 0x71, 0x78) else defaultFg
            when (cursor.shape.toInt()) {
                2 -> canvas.drawRect(left, top, left + 2f, top + cellHeight, fill)
                3 -> canvas.drawRect(left, top + cellHeight - 2f, left + cellWidth, top + cellHeight, fill)
                else -> {
                    canvas.drawRect(left, top, left + cellWidth, top + cellHeight, fill)
                    val under = cellAt(screen, cursor.col.toInt(), (absolute - screen.firstRow.toLong()).toInt())
                    if (under != null) {
                        text.color = background
                        text.typeface = regular
                        text.alpha = 255
                        text.isUnderlineText = false
                        text.isStrikeThruText = false
                        canvas.drawText(under, left, top + baseline, text)
                    }
                }
            }
        }
    }

    private fun cellAt(screen: ScreenSnapshot, col: Int, row: Int): String? {
        val line = screen.rows.getOrNull(row) ?: return null
        var at = 0
        for (span in line.spans) {
            val perCell = if (span.cells.toInt() == 1 || span.cells.toInt() == 3) 2 else 1
            if (span.cells.toInt() >= 2) {
                if (col == at) return span.text
                at += perCell
                continue
            }
            var i = 0
            while (i < span.text.length) {
                val n = Character.charCount(span.text.codePointAt(i))
                if (col == at) return span.text.substring(i, i + n)
                at += perCell
                i += n
            }
        }
        return null
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val handled = gestures.onTouchEvent(event)
        if (event.actionMasked == MotionEvent.ACTION_UP || event.actionMasked == MotionEvent.ACTION_CANCEL) {
            touching = false
            // A fling started on this very event carries the picture on and
            // settles it itself.
            if (fling.isFinished) settle()
        }
        return handled || super.onTouchEvent(event)
    }

    override fun onCheckIsTextEditor(): Boolean = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.inputType = InputType.TYPE_NULL
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_NONE
        return object : BaseInputConnection(this, false) {
            override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
                val committed = text?.toString()?.takeIf { it.isNotEmpty() } ?: return true
                val sticky = host?.takeStickyMods() ?: 0
                if (sticky != 0 && committed.codePointCount(0, committed.length) == 1) {
                    host?.onKey(committed.lowercase(), sticky, committed)
                } else {
                    host?.onText(committed)
                }
                return true
            }

            override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
                repeat(beforeLength) { host?.onKey("backspace", 0, null) }
                return true
            }

            override fun sendKeyEvent(event: KeyEvent): Boolean {
                if (event.action == KeyEvent.ACTION_DOWN) dispatchKey(event)
                return true
            }
        }
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode == KeyEvent.KEYCODE_BACK) return super.onKeyDown(keyCode, event)
        return dispatchKey(event) || super.onKeyDown(keyCode, event)
    }

    /// A key event — from a hardware keyboard, `adb shell input`, or the
    /// soft keyboard's own key events — as the engine names it.
    private fun dispatchKey(event: KeyEvent): Boolean {
        val sticky = host?.takeStickyMods() ?: 0
        val mods = (if (event.isShiftPressed) 1 else 0) or (if (event.isCtrlPressed) 2 else 0) or (if (event.isAltPressed) 4 else 0) or sticky
        val named = when (event.keyCode) {
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> "enter"
            KeyEvent.KEYCODE_DEL -> "backspace"
            KeyEvent.KEYCODE_FORWARD_DEL -> "delete"
            KeyEvent.KEYCODE_TAB -> "tab"
            KeyEvent.KEYCODE_ESCAPE -> "escape"
            KeyEvent.KEYCODE_DPAD_UP -> "up"
            KeyEvent.KEYCODE_DPAD_DOWN -> "down"
            KeyEvent.KEYCODE_DPAD_LEFT -> "left"
            KeyEvent.KEYCODE_DPAD_RIGHT -> "right"
            KeyEvent.KEYCODE_MOVE_HOME -> "home"
            KeyEvent.KEYCODE_MOVE_END -> "end"
            KeyEvent.KEYCODE_PAGE_UP -> "pageup"
            KeyEvent.KEYCODE_PAGE_DOWN -> "pagedown"
            KeyEvent.KEYCODE_SPACE -> "space"
            else -> null
        }
        if (named != null) {
            host?.onKey(named, mods, if (named == "space") " " else null)
            return true
        }
        val unicode = event.unicodeChar
        if (unicode != 0 && !Character.isISOControl(unicode)) {
            val char = String(Character.toChars(unicode))
            if (mods and 6 != 0) host?.onKey(char.lowercase(), mods, char) else host?.onText(char)
            return true
        }
        return false
    }

    private fun rgb(value: UInt): Int = Color.rgb(((value shr 16) and 0xFFu).toInt(), ((value shr 8) and 0xFFu).toInt(), (value and 0xFFu).toInt())
}
