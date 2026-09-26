package molf.app.ui

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.drawable.Drawable
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.widget.PopupWindow

/// One end of a selection, as every text field on the phone has it: the
/// platform's own teardrop, in a window of its own. A window, not a drawing
/// inside the terminal, because a handle hangs below its row, and under the
/// last row that is over the keys — a view cannot draw or be touched
/// outside itself, and Termux and `TextView` both place theirs this way.
@SuppressLint("ViewConstructor")
class SelectionHandle(
    context: Context,
    private val anchor: View,
    /// The later end in reading order: its drop leans right.
    val end: Boolean,
    private val listener: Listener,
) : View(context) {
    interface Listener {
        /// The handle was picked up.
        fun onHold(handle: SelectionHandle)
        /// The point of text the handle is over now, in the anchor's
        /// coordinates: the finger, less where on the drop it was taken.
        fun onDrag(handle: SelectionHandle, x: Float, y: Float)
        fun onRelease(handle: SelectionHandle)
    }

    private val right = themed(android.R.attr.textSelectHandleRight)
    private val left = themed(android.R.attr.textSelectHandleLeft)
    /// A drop turned the other way at the edge of the screen, where the
    /// usual one would hang off it — as Termux does.
    private var drawable: Drawable = if (end) right else left
    private val popup = PopupWindow(context, null, android.R.attr.textSelectHandleWindowStyle).apply {
        isSplitTouchEnabled = true
        isClippingEnabled = false
        width = ViewGroup.LayoutParams.WRAP_CONTENT
        height = ViewGroup.LayoutParams.WRAP_CONTENT
        setBackgroundDrawable(null)
        animationStyle = 0
        windowLayoutType = WindowManager.LayoutParams.TYPE_APPLICATION_SUB_PANEL
        enterTransition = null
        exitTransition = null
        contentView = this@SelectionHandle
    }
    private val where = IntArray(2)
    /// From the finger to the point of text it drags, fixed at the touch.
    private var offsetX = 0f
    private var offsetY = 0f
    var dragging = false
        private set

    private fun themed(attr: Int): Drawable {
        val array = context.obtainStyledAttributes(intArrayOf(attr))
        val drawable = array.getDrawable(0)!!.mutate()
        array.recycle()
        drawable.setTint(android.graphics.Color.rgb(0x59, 0xC2, 0xFF))
        return drawable
    }

    /// Where on the drop its point is: `TextView`'s own proportions.
    private val hotspotX: Float get() = if (drawable === left) drawable.intrinsicWidth * 3f / 4f else drawable.intrinsicWidth / 4f

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        setMeasuredDimension(drawable.intrinsicWidth, drawable.intrinsicHeight)
    }

    /// A handle at the left or right edge sits where the system's back
    /// gesture starts, and a handle is dragged at once, not held first: the
    /// gesture would take it. `TextView` keeps its handles out of it the
    /// same way.
    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        super.onLayout(changed, left, top, right, bottom)
        // Gesture navigation came with Android 10: before it, no edge to keep.
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.Q) {
            systemGestureExclusionRects = listOf(android.graphics.Rect(0, 0, right - left, bottom - top))
        }
    }

    override fun onDraw(canvas: Canvas) {
        drawable.setBounds(0, 0, drawable.intrinsicWidth, drawable.intrinsicHeight)
        drawable.draw(canvas)
    }

    /// Puts the drop's point at (`x`, `y`) of the anchor — the corner of a
    /// cell at the bottom of its row — or takes it away when `null`.
    fun place(x: Float, y: Float, visible: Boolean) {
        if (!visible && !dragging) return hide()
        val flipped = if (end) x + right.intrinsicWidth * 3f / 4f > anchor.width else x - left.intrinsicWidth * 3f / 4f < 0
        val wanted = if (end != flipped) right else left
        if (wanted !== drawable) {
            drawable = wanted
            requestLayout()
            invalidate()
        }
        anchor.getLocationInWindow(where)
        val left = (where[0] + x - hotspotX).toInt()
        val top = (where[1] + y).toInt()
        if (popup.isShowing) {
            popup.update(left, top, -1, -1)
        } else if (anchor.isAttachedToWindow) {
            popup.showAtLocation(anchor, 0, left, top)
        }
    }

    fun hide() {
        dragging = false
        if (popup.isShowing) popup.dismiss()
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        anchor.getLocationOnScreen(where)
        val x = event.rawX - where[0]
        val y = event.rawY - where[1]
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                // The drop's point is where its window starts at the top,
                // on the bottom edge of the row: the text is half a row
                // above that.
                val point = IntArray(2).also { getLocationOnScreen(it) }
                offsetX = point[0] + hotspotX - where[0] - x
                offsetY = point[1] - where[1] - y
                dragging = true
                listener.onHold(this)
            }
            MotionEvent.ACTION_MOVE -> if (dragging) listener.onDrag(this, x + offsetX, y + offsetY)
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> if (dragging) {
                dragging = false
                listener.onRelease(this)
            }
        }
        return true
    }
}
