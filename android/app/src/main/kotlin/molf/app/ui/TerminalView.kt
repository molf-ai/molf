package molf.app.ui

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Typeface
import android.net.Uri
import android.text.InputType
import android.util.Log
import android.view.ActionMode
import android.view.GestureDetector
import android.view.HapticFeedbackConstants
import android.view.KeyEvent
import android.view.Menu
import android.view.MenuItem
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.Magnifier
import android.widget.OverScroller
import androidx.compose.ui.graphics.toArgb
import androidx.core.content.res.ResourcesCompat
import molf.app.BuildConfig
import molf.app.R
import molf.core.PictureLayer
import molf.core.PictureRect
import molf.core.PictureWhat
import molf.core.RowSnapshot
import molf.core.ScreenSnapshot
import molf.core.ScrollPosition
import molf.core.SelectionSnapshot
import kotlin.math.floor

/// The terminal (MB2, MB6): draws the core's copy of the screen run by run
/// on a Canvas, and hands the keyboard straight to the pty. There is no
/// engine here — the daemon sent cells, this view paints them — and no
/// text field: the input connection is `TYPE_NULL`, so the keyboard
/// suggests nothing and holds no composing text, like Termux's.
class TerminalView(context: Context) : View(context) {
    interface Host {
        /// The view fits this many cells now, each this many pixels; the
        /// pty follows (MB3), and the session's pictures are sized by the
        /// cell while the typing comes from here (D364).
        fun onResize(cols: Int, rows: Int, cellWidth: Float, cellHeight: Float)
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
        /// A tap on the cell (`col`, `row`) of the screen; `true` when it
        /// was the program's click (it has the mouse, D107), which leaves
        /// the keyboard as it was (MB12).
        fun onTap(col: Int, row: Int): Boolean
        /// The address of the link at `col` cells — fractional — on the
        /// absolute row `row`, if the phone may open it (T8).
        fun linkAt(col: Float, row: ULong): String?
        /// The picture drawn there, if any (MB16) — `down` of a cell from
        /// the top of the row: a picture ends where its pixels do, not
        /// with its row — and a tap that opens it.
        fun pictureAt(col: Float, row: ULong, down: Float): ULong?
        fun onViewPicture(image: ULong)
        /// CTRL or ALT held from the rows for the next key, and released.
        fun takeStickyMods(): Int
        /// A long press at `col` cells — fractional — on the absolute row
        /// `row`: the word there. The answers of these are the selection
        /// now, `null` for none (T5).
        fun onSelectWord(col: Float, row: ULong): SelectionSnapshot?
        /// The finger that selects moved: by words after a long press, by
        /// cells after `onSelectHold`.
        fun onSelectExtend(col: Float, row: ULong): SelectionSnapshot?
        /// A handle picked up; `end` is the later one.
        fun onSelectHold(end: Boolean): SelectionSnapshot?
        fun onSelectClear()
        /// The selection as the core has it now.
        fun selection(): SelectionSnapshot?
        /// The selection ends, and its text, read by the daemon, goes to
        /// `done` on any thread; `null` when there is nothing to copy.
        fun onCopy(done: (String?) -> Unit)
        fun onPaste(text: String)
        /// Files from the clipboard or the keyboard — a picture copied, a
        /// screenshot Gboard offers (D315): to the session's computer.
        fun onFiles(uris: List<android.net.Uri>)
    }

    var host: Host? = null

    /// The phone's copy of a picture, by the number the core names it with
    /// (`PictureWhat.Here`); `null` when there is none — let go a moment
    /// ago, and the next copy of the screen will not name it.
    var pictures: ((ULong) -> Bitmap?)? = null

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
    /// A picture is stretched over its cells, smoothly: its pixels are
    /// rarely the screen's.
    private val picture = Paint(Paint.FILTER_BITMAP_FLAG)
    private val waitingFill = Ayu.border.copy(alpha = 0.4f).toArgb()
    private val cellsRect = RectF()
    private val shownRect = RectF()
    private val wholeRect = RectF()
    /// The frame of a picture that is not there: on its way, or one the
    /// phone cannot draw.
    private val frame = Paint().apply {
        style = Paint.Style.STROKE
        strokeWidth = resources.displayMetrics.density
        color = Ayu.border.toArgb()
    }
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

    // ---- selection (T5): what the core holds, drawn here, with the
    // platform's handles, magnifier and floating menu

    private var selection: SelectionSnapshot? = null
    /// A long press that is still down: the finger grows the selection by
    /// words, as in any text field.
    private var growing = false
    /// The text point of the finger that selects — growing, or on a
    /// handle — while it is down; `null` when none is.
    private var selecting: Pair<Float, Float>? = null
    private val magnifier: Magnifier? = if (magnifying) Magnifier(this) else null
    private var menu: ActionMode? = null
    /// Where the menu was last put over the selection; `null` while hidden.
    private var menuAt: Rect? = null
    private val handleListener = object : SelectionHandle.Listener {
        override fun onHold(handle: SelectionHandle) {
            host?.onSelectHold(handle.end)?.let { selection = it }
            menu?.hide(Long.MAX_VALUE)
        }

        override fun onDrag(handle: SelectionHandle, x: Float, y: Float) = selectAt(x, y - cellHeight / 2f)

        override fun onRelease(handle: SelectionHandle) = selectDone()
    }
    private val startHandle = SelectionHandle(context, this, end = false, handleListener)
    private val endHandle = SelectionHandle(context, this, end = true, handleListener)

    /// A selecting finger held near the top or the bottom edge scrolls the
    /// picture on, by frames, faster the closer it is — without having to
    /// move, which Termux asks for.
    private val edgeScroll = object : Runnable {
        override fun run() {
            val (x, y) = selecting ?: return
            val screen = screen ?: return
            // The alternate screen has no history, and a swipe there is
            // the program's wheel: nothing to scroll on to.
            if (screen.mouse) return
            val band = cellHeight * 1.5f
            val depth = when {
                y < band -> (y - band) / band
                y > height - band -> (y - (height - band)) / band
                else -> 0f
            }
            if (depth == 0f) return
            // Up to about a screen a second at the edge, a little more
            // past it.
            val rowsPerFrame = depth.coerceIn(-2f, 2f) * 0.5f
            moveBy(rowsPerFrame * cellHeight, x, y.coerceIn(0f, height - 1f))
            selectAt(x, y)
            postOnAnimation(this)
        }
    }

    private fun moveBy(pixels: Float, x: Float, y: Float) {
        val (col, row) = cellOf(x, y)
        val moved = host?.onScroll(pixels / cellHeight, col, row) ?: return
        if (moved != position) {
            position = moved
            invalidate()
        }
    }

    /// The cell of the screen under a point of the view, as a program
    /// with the mouse counts them.
    private fun cellOf(x: Float, y: Float): Pair<Int, Int> =
        (x / cellWidth).toInt().coerceIn(0, maxOf(0, cols - 1)) to (y / cellHeight).toInt().coerceIn(0, maxOf(0, rows - 1))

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
            // A tap beside a selection ends it, as in a text field, and
            // leaves the keyboard as it was.
            if (selection != null) {
                endSelection()
                return true
            }
            // A tap on a link opens it in the phone's browser, before the
            // program is asked: agents take the mouse for the whole session,
            // and the window opens a link over it too (T8).
            val point = screen?.let { textPoint(it, e.x, e.y) }
            val link = point?.let { (col, row) -> host?.linkAt(col, row) }
            if (link != null) {
                open(link)
                return true
            }
            // A picture is a link to itself (D365): a tap opens it in the
            // viewer, by the same rule and ahead of the program for the
            // same reason. A link drawn over a picture is the link.
            val picture = point?.let { (col, row) -> host?.pictureAt(col, row, downOf(e.y)) }
            if (picture != null) {
                host?.onViewPicture(picture)
                return true
            }
            // A program with the mouse takes the tap as its click — a tab,
            // a button — and the keyboard is the rows' key there (MB12).
            // A tap is a finger that did not move: a swipe never gets here.
            val (col, row) = cellOf(e.x, e.y)
            if (host?.onTap(col, row) == true) return true
            showKeyboard()
            return true
        }

        override fun onLongPress(e: MotionEvent) {
            val snapshot = screen ?: return
            val (col, row) = textPoint(snapshot, e.x, e.y) ?: return
            // Asked before the word is: the link is read off the rows as
            // they are under the finger now.
            val link = host?.linkAt(col, row)
            val made = host?.onSelectWord(col, row) ?: return
            pressedLink = link
            selection = made
            growing = true
            selecting = e.x to e.y
            performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
            magnify(e.x, e.y)
            menu?.hide(Long.MAX_VALUE)
            invalidate()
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
    /// for the child's focus as well, and a debug build logs the outcome,
    /// because a terminal nobody can type into is the bug to see first.
    fun takeFocus() {
        val ok = requestFocus()
        if (!isFocused) (parent as? android.view.ViewGroup)?.requestChildFocus(this, this)
        if (BuildConfig.DEBUG) Log.i("molf", "terminal focus requested=$ok focused=$isFocused")
    }

    /// The system keyboard, typing into this view.
    fun showKeyboard() {
        takeFocus()
        inputMethods().showSoftInput(this, 0)
    }

    fun hideKeyboard() {
        inputMethods().hideSoftInputFromWindow(windowToken, 0)
    }

    private fun inputMethods() = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager

    /// The daemon's picture, whole. The accessibility description is the
    /// screen's text: what a reader — or `uiautomator` in the live layer
    /// — sees of the terminal.
    fun show(snapshot: ScreenSnapshot) {
        screen = snapshot
        // Rows the selection covered were rewritten or renumbered, or the
        // person typed: the core let it go.
        val held = host?.selection()
        if (held != selection && selecting == null) {
            selection = held
            if (held == null) endSelectionUi() else showMenu()
        }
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
            // The cell in pixels: what the live layer aims its fingers by,
            // and the live layer runs the debug build.
            if (BuildConfig.DEBUG) Log.i("molf", "terminal ${cols}x$rows cell ${cellWidth}x$cellHeight")
            host?.onResize(cols, rows, cellWidth, cellHeight)
        }
    }

    fun cells(): Pair<Int, Int> = cols to rows

    override fun onDraw(canvas: Canvas) {
        val screen = screen
        // The core has painted the screen in the phone's own theme
        // (spec/mobile.md, "Цвета"): its text and background are the
        // theme's, or the program's where it set them. Before the first
        // screen, the theme's own.
        val background = screen?.let { rgb(it.bg) } ?: Color.rgb(0x0B, 0x0E, 0x14)
        val defaultFg = screen?.let { rgb(it.fg) } ?: Color.rgb(0xD5, 0xD2, 0xC8)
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
        // Three passes — the cells' backgrounds, their text, the selection
        // — with the pictures of each layer between them, as kitty lays
        // them (T16): under the backgrounds, under the text, over it. The
        // selection's tint is over a picture too: it is seen on whatever
        // it covers.
        drawPictures(canvas, screen, at, PictureLayer.BELOW_BACKGROUND)
        eachRow(screen, at) { row, _, top ->
            var col = 0
            for (span in row.spans) {
                val width = cellsOf(span.cells.toInt(), span.text)
                span.bg?.let {
                    fill.color = rgb(it)
                    canvas.drawRect(col * cellWidth, top, (col + width) * cellWidth, top + cellHeight, fill)
                }
                col += width
            }
        }
        drawPictures(canvas, screen, at, PictureLayer.BELOW_TEXT)
        eachRow(screen, at) { row, _, top ->
            var col = 0
            for (span in row.spans) {
                val width = cellsOf(span.cells.toInt(), span.text)
                val left = col * cellWidth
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
        drawPictures(canvas, screen, at, PictureLayer.OVER_TEXT)
        selection?.let { selected ->
            eachRow(screen, at) { _, line, top -> drawSelected(canvas, selected, at.top.toLong() + line, top) }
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
        placeSelection(at)
    }

    /// The rows of the frame, top to bottom: each row the snapshot holds
    /// among those on screen, its number from the top and where its top
    /// edge is drawn.
    private inline fun eachRow(screen: ScreenSnapshot, at: ScrollPosition, draw: (row: RowSnapshot, line: Int, top: Float) -> Unit) {
        val shift = at.fraction * cellHeight
        for (line in 0..rows) {
            val index = (at.top.toLong() + line - screen.firstRow.toLong()).toInt()
            val row = screen.rows.getOrNull(index) ?: continue
            draw(row, line, line * cellHeight - shift)
        }
    }

    /// How many cells a span covers (`SpanSnapshot.cells`).
    private fun cellsOf(kind: Int, text: String): Int = when (kind) {
        0 -> text.codePointCount(0, text.length)
        1 -> text.codePointCount(0, text.length) * 2
        2 -> 1
        else -> 2
    }

    /// The pictures of one layer (T16, D364), where the core placed them.
    /// A picture the phone holds is drawn; one on its way for long enough
    /// to say so is a frame with a pale fill and a bar for the part that
    /// came; one that cannot be drawn is the frame alone.
    private fun drawPictures(canvas: Canvas, screen: ScreenSnapshot, at: ScrollPosition, layer: PictureLayer) {
        if (screen.pictures.none { it.layer == layer }) return
        // The core counts from the top of the first row the snapshot
        // holds; the frame is drawn from `at`, which a finger moves
        // without a new snapshot — and the pictures with the rows.
        val down = -((at.top.toLong() - screen.firstRow.toLong()) + at.fraction) * cellHeight
        // Into rectangles kept between frames: a scroll draws sixty a
        // second, and none of them should make garbage.
        fun placed(rect: PictureRect, into: RectF): RectF {
            into.set(rect.x, rect.y + down, rect.x + rect.width, rect.y + rect.height + down)
            return into
        }
        canvas.save()
        // The view's own rectangle, as for the background: a picture that
        // begins above the first row is cut at the edge, not drawn over
        // the bar.
        canvas.clipRect(0f, 0f, width.toFloat(), height.toFloat())
        for (placement in screen.pictures) {
            if (placement.layer != layer) continue
            val cells = placed(placement.cells, cellsRect)
            if (cells.bottom <= 0f || cells.top >= height || cells.right <= 0f || cells.left >= width) continue
            when (val what = placement.what) {
                is PictureWhat.Here -> {
                    val bitmap = pictures?.invoke(what.picture) ?: continue
                    // All of the copy stretched over where the whole
                    // picture would lie, and seen only where the placement
                    // shows it: a part of a picture is drawn so, and it
                    // does not matter how many pixels the copy kept.
                    canvas.save()
                    canvas.clipRect(placed(what.shown, shownRect))
                    canvas.drawBitmap(bitmap, null, placed(what.whole, wholeRect), picture)
                    canvas.restore()
                }
                is PictureWhat.Coming -> {
                    fill.color = waitingFill
                    canvas.drawRect(cells, fill)
                    canvas.drawRect(cells, frame)
                    what.part?.let { part ->
                        val thick = minOf(2f * resources.displayMetrics.density, cells.height())
                        fill.color = Ayu.dim.toArgb()
                        canvas.drawRect(cells.left, cells.bottom - thick, cells.left + cells.width() * part.coerceIn(0f, 1f), cells.bottom, fill)
                    }
                }
                is PictureWhat.Unusable -> canvas.drawRect(cells, frame)
            }
        }
        canvas.restore()
    }

    /// The selected part of one row, over its text: the desk's way (T5),
    /// the accent seen through.
    private fun drawSelected(canvas: Canvas, selection: SelectionSnapshot, row: Long, top: Float) {
        if (row < selection.startRow.toLong() || row > selection.endRow.toLong()) return
        val from = if (row == selection.startRow.toLong()) selection.startCol.toInt() else 0
        val to = if (row == selection.endRow.toLong()) selection.endCol.toInt() + 1 else cols
        fill.color = Color.argb(0x55, 0x59, 0xC2, 0xFF)
        canvas.drawRect(from * cellWidth, top, to * cellWidth, top + cellHeight, fill)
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
        // After a long press the gesture detector hears no more moves: the
        // finger that pressed grows the selection from here.
        if (growing) {
            when (event.actionMasked) {
                MotionEvent.ACTION_MOVE -> selectAt(event.x, event.y)
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    growing = false
                    gestures.onTouchEvent(event)
                    touching = false
                    selectDone()
                }
            }
            return true
        }
        val handled = gestures.onTouchEvent(event)
        if (event.actionMasked == MotionEvent.ACTION_UP || event.actionMasked == MotionEvent.ACTION_CANCEL) {
            touching = false
            // A fling started on this very event carries the picture on and
            // settles it itself.
            if (fling.isFinished) settle()
        }
        return handled || super.onTouchEvent(event)
    }

    /// The absolute row and the fractional column under a point of the
    /// view, the row kept to those on screen: a finger past the edge
    /// selects to the edge, and the edge scroll brings more.
    private fun textPoint(snapshot: ScreenSnapshot, x: Float, y: Float): Pair<Float, ULong>? {
        if (cols == 0 || rows == 0) return null
        val at = position ?: snapshot.position
        val line = floor((y.coerceIn(0f, rows * cellHeight - 1f) + at.fraction * cellHeight) / cellHeight).toLong()
        val col = (x / cellWidth).coerceIn(0f, cols - 0.001f)
        return col to (at.top.toLong() + line).toULong()
    }

    /// How far down its row — the row `textPoint` names — `y` of the view
    /// is: between nothing and one.
    private fun downOf(y: Float): Float {
        if (rows == 0 || cellHeight <= 0f) return 0.5f
        val at = position ?: screen?.position ?: return 0.5f
        val down = y.coerceIn(0f, rows * cellHeight - 1f) / cellHeight + at.fraction
        return down - floor(down)
    }

    /// The selecting finger is over (`x`, `y`) of the view.
    private fun selectAt(x: Float, y: Float) {
        val snapshot = screen ?: return
        val first = selecting == null
        selecting = x to y
        val (col, row) = textPoint(snapshot, x, y) ?: return
        host?.onSelectExtend(col, row)?.let { selection = it }
        magnify(x, y)
        if (first || y < cellHeight * 1.5f || y > height - cellHeight * 1.5f) {
            removeCallbacks(edgeScroll)
            postOnAnimation(edgeScroll)
        }
        invalidate()
    }

    /// The selecting finger is off: the menu comes back over what it chose.
    private fun selectDone() {
        selecting = null
        removeCallbacks(edgeScroll)
        magnifier?.dismiss()
        selection = host?.selection()
        if (selection == null) endSelectionUi() else showMenu()
        invalidate()
    }

    /// The platform's magnifier over the text point, shown while a finger
    /// selects: the finger covers what it is choosing.
    private fun magnify(x: Float, y: Float) {
        val at = screen?.let { position ?: it.position } ?: return
        // The middle of the row under the finger, where the text is.
        val row = floor((y.coerceIn(0f, rows * cellHeight - 1f) + at.fraction * cellHeight) / cellHeight)
        magnifier?.show(x.coerceIn(0f, width.toFloat()), row * cellHeight - at.fraction * cellHeight + cellHeight / 2f)
    }

    /// Ends the selection here and in the core: a tap, Back, Copy, a key.
    fun endSelection() {
        if (selection == null && selecting == null) return
        host?.onSelectClear()
        selection = null
        endSelectionUi()
    }

    private fun endSelectionUi() {
        pressedLink = null
        growing = false
        selecting = null
        removeCallbacks(edgeScroll)
        magnifier?.dismiss()
        startHandle.hide()
        endHandle.hide()
        menu?.finish()
        menu = null
        menuAt = null
        invalidate()
    }

    /// Where the selection is on the view: the top of its first row to the
    /// bottom of its last, as the floating menu wants it; `null` when none of
    /// it is on screen.
    private fun selectionRect(out: Rect): Boolean {
        val selection = selection ?: return false
        val at = screen?.let { position ?: it.position } ?: return false
        val shift = at.fraction * cellHeight
        val top = (selection.startRow.toLong() - at.top.toLong()) * cellHeight - shift
        val bottom = (selection.endRow.toLong() - at.top.toLong() + 1) * cellHeight - shift
        if (bottom <= 0f || top >= rows * cellHeight) return false
        val oneRow = selection.startRow == selection.endRow
        out.set(
            if (oneRow) (selection.startCol.toInt() * cellWidth).toInt() else 0,
            top.coerceAtLeast(0f).toInt(),
            if (oneRow) ((selection.endCol.toInt() + 1) * cellWidth).toInt() else width,
            bottom.coerceAtMost(rows * cellHeight).toInt(),
        )
        return true
    }

    /// The link a long press began on: its address is whole even where the
    /// program cut its text over several rows, and the menu offers it.
    private var pressedLink: String? = null

    private val menuCallback = object : ActionMode.Callback2() {
        override fun onCreateActionMode(mode: ActionMode, menu: Menu): Boolean {
            menu.add(Menu.NONE, android.R.id.copy, 0, android.R.string.copy)
            menu.add(Menu.NONE, android.R.id.paste, 1, android.R.string.paste)
            // Opening is a tap's (T8); what a selection cannot take whole
            // is the address, so that is the one item more.
            if (pressedLink != null) menu.add(Menu.NONE, R.id.copy_link, 2, R.string.copy_link)
            return true
        }

        override fun onPrepareActionMode(mode: ActionMode, menu: Menu): Boolean {
            menu.findItem(android.R.id.paste)?.isEnabled = clipboard().hasPrimaryClip()
            return true
        }

        override fun onActionItemClicked(mode: ActionMode, item: MenuItem): Boolean {
            when (item.itemId) {
                android.R.id.copy -> copy()
                R.id.copy_link -> {
                    val link = pressedLink
                    endSelection()
                    if (link != null) clipboard().setPrimaryClip(ClipData.newPlainText(null, link))
                }
                android.R.id.paste -> {
                    val clip = clipboard().primaryClip?.takeIf { it.itemCount > 0 }
                    endSelection()
                    // A copied picture is an address, not text: it goes as
                    // a file, as ctrl-shift-v on the desk (story 9).
                    val uris = clip?.let { c -> (0 until c.itemCount).mapNotNull { c.getItemAt(it).uri } }.orEmpty()
                    val text = clip?.getItemAt(0)?.takeIf { it.uri == null }?.coerceToText(context)?.toString()
                    if (uris.isNotEmpty()) {
                        host?.onFiles(uris)
                    } else if (!text.isNullOrEmpty()) {
                        host?.onPaste(text)
                    }
                }
                else -> return false
            }
            return true
        }

        override fun onDestroyActionMode(mode: ActionMode) {
            if (menu === mode) menu = null
        }

        override fun onGetContentRect(mode: ActionMode, view: View, outRect: Rect) {
            if (!selectionRect(outRect)) outRect.set(0, 0, width, 0)
        }
    }

    private fun showMenu() {
        val shown = menu
        menuAt = Rect().takeIf { selectionRect(it) }
        if (shown == null) {
            menu = startActionMode(menuCallback, ActionMode.TYPE_FLOATING)
        } else {
            shown.invalidateContentRect()
            shown.hide(0)
        }
    }

    /// The phone's own handler for the address — the browser, a mail app —
    /// as the system chooses it; nothing when there is none.
    private fun open(url: String) {
        try {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
        } catch (_: ActivityNotFoundException) {
        }
    }

    private fun clipboard() = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager

    /// Copy: the daemon reads the text, a wrapped line comes back whole;
    /// the selection ends at once, and the keyboard stays as it was.
    private fun copy() {
        val copying = host ?: return
        endSelectionUi()
        selection = null
        copying.onCopy { text ->
            post {
                if (text != null) clipboard().setPrimaryClip(ClipData.newPlainText(null, text))
            }
        }
    }

    /// The handles and the menu follow the picture: called as each frame
    /// is drawn, since a scroll, a new copy of the screen and a drag all
    /// end in one.
    private fun placeSelection(at: ScrollPosition) {
        val selection = selection
        if (selection == null) {
            startHandle.hide()
            endHandle.hide()
            return
        }
        val shift = at.fraction * cellHeight
        val startBottom = (selection.startRow.toLong() - at.top.toLong() + 1) * cellHeight - shift
        val endBottom = (selection.endRow.toLong() - at.top.toLong() + 1) * cellHeight - shift
        val limit = rows * cellHeight
        // While a long press still grows it, the finger is the handle.
        startHandle.place(selection.startCol.toInt() * cellWidth, startBottom, !growing && startBottom > 0f && startBottom <= limit + 0.5f)
        endHandle.place((selection.endCol.toInt() + 1) * cellWidth, endBottom, !growing && endBottom > 0f && endBottom <= limit + 0.5f)
        menu?.let { mode ->
            // Out of the way while a finger chooses, back over the choice.
            // Moved only when the selection moved on screen: every frame
            // draws this, and a menu told to move on each one never stops
            // sliding under the finger reaching for it.
            if (selecting != null) {
                menuAt = null
                return@let mode.hide(Long.MAX_VALUE)
            }
            val rect = Rect()
            val shown = selectionRect(rect)
            val at = if (shown) rect else null
            if (at == menuAt) return@let
            menuAt = at
            if (shown) {
                mode.invalidateContentRect()
                mode.hide(0)
            } else {
                mode.hide(Long.MAX_VALUE)
            }
        }
    }

    override fun onDetachedFromWindow() {
        endSelectionUi()
        super.onDetachedFromWindow()
    }

    /// Back ends a selection before the keyboard hears of it: otherwise
    /// the keyboard would go down, the screen change size, and the
    /// selection with it.
    override fun onKeyPreIme(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode == KeyEvent.KEYCODE_BACK && selection != null) {
            if (event.action == KeyEvent.ACTION_UP) endSelection()
            return true
        }
        return super.onKeyPreIme(keyCode, event)
    }

    override fun onCheckIsTextEditor(): Boolean = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.inputType = InputType.TYPE_NULL
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_NONE
        // Pictures from the keyboard (story 10): Gboard offers a fresh
        // screenshot only to a field that says it takes them.
        androidx.core.view.inputmethod.EditorInfoCompat.setContentMimeTypes(outAttrs, arrayOf("image/*"))
        return androidx.core.view.inputmethod.InputConnectionCompat.createWrapper(
            terminalConnection(),
            outAttrs,
        ) { content, flags, _ ->
            val grant = androidx.core.view.inputmethod.InputConnectionCompat.INPUT_CONTENT_GRANT_READ_URI_PERMISSION
            if (flags and grant != 0) {
                try {
                    content.requestPermission()
                } catch (e: Exception) {
                    return@createWrapper false
                }
            }
            endSelection()
            host?.onFiles(listOf(content.contentUri))
            true
        }
    }

    private fun terminalConnection(): InputConnection {
        return object : BaseInputConnection(this, false) {
            override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
                val committed = text?.toString()?.takeIf { it.isNotEmpty() } ?: return true
                endSelection()
                val sticky = host?.takeStickyMods() ?: 0
                if (sticky != 0 && committed.codePointCount(0, committed.length) == 1) {
                    host?.onKey(committed.lowercase(), sticky, committed)
                } else {
                    host?.onText(committed)
                }
                return true
            }

            override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
                endSelection()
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
            endSelection()
            host?.onKey(named, mods, if (named == "space") " " else null)
            return true
        }
        val unicode = event.unicodeChar
        if (unicode != 0 && !Character.isISOControl(unicode)) {
            val char = String(Character.toChars(unicode))
            endSelection()
            if (mods and 6 != 0) host?.onKey(char.lowercase(), mods, char) else host?.onText(char)
            return true
        }
        return false
    }

    companion object {
        /// The platform's magnifier copies the window's surface; on the JVM
        /// there is none, and its failure is thrown on the main looper.
        var magnifying = true
    }

    private fun rgb(value: UInt): Int = Color.rgb(((value shr 16) and 0xFFu).toInt(), ((value shr 8) and 0xFFu).toInt(), (value and 0xFFu).toInt())
}
