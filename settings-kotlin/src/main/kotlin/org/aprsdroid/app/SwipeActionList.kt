package org.aprsdroid.app

import android.content.Context
import android.util.AttributeSet
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewTreeObserver
import android.widget.FrameLayout
import android.widget.ListView
import org.aprsdroid.app.settings.R
import kotlin.math.abs

class SwipeActionList(context: Context, attrs: AttributeSet) : ListView(context, attrs) {
    private val slop = ViewConfiguration.get(context).scaledTouchSlop
    private var openedId = INVALID_ROW_ID
    private var touchedId = INVALID_ROW_ID
    private var downX = 0f
    private var downY = 0f
    private var tracking = false
    private var swiping = false

    private var insetRow: View? = null
    private val updateInsets = ViewTreeObserver.OnPreDrawListener {
        updateComposeButtonClearance()
        true
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        viewTreeObserver.addOnPreDrawListener(updateInsets)
    }

    override fun onDetachedFromWindow() {
        viewTreeObserver.removeOnPreDrawListener(updateInsets)
        insetRow?.let { setEndClearance(it, 0) }
        insetRow = null
        super.onDetachedFromWindow()
    }

    private fun updateComposeButtonClearance() {
        val compose = (parent as View).findViewById<View>(R.id.new_conversation) ?: return
        val last = if (count > 0 && lastVisiblePosition == count - 1) getChildAt(childCount - 1) else null
        // The compose button and list share a parent, so compare their vertical bounds there.
        val overlapping = last?.takeIf {
            compose.height > 0 && top + it.bottom > compose.top && top + it.top < compose.bottom
        }
        if (insetRow !== overlapping) {
            insetRow?.let { setEndClearance(it, 0) }
            insetRow = overlapping
        }
        if (overlapping != null) {
            val clearance = if (layoutDirection == LAYOUT_DIRECTION_RTL) compose.right - left
                else right - compose.left
            setEndClearance(overlapping, clearance)
        }
    }

    private fun setEndClearance(row: View, clearance: Int) {
        val content = row.findViewById<View>(R.id.conversation_content)
        val padding = resources.getDimensionPixelSize(R.dimen.conversation_row_inset) + clearance
        if (content.paddingEnd != padding) {
            content.setPaddingRelative(content.paddingStart, content.paddingTop, padding, content.paddingBottom)
        }

        val button = row.findViewById<View>(R.id.conversation_delete)
        val params = button.layoutParams as FrameLayout.LayoutParams
        val rightMargin = if (layoutDirection == LAYOUT_DIRECTION_LTR) clearance else 0
        if (params.rightMargin != rightMargin) {
            params.rightMargin = rightMargin
            button.layoutParams = params
            showAction(row, row.getTag(R.id.conversation_content) == openedId, animate = false)
        }
    }

    internal fun bindSwipeRow(row: View, id: Long) {
        row.setTag(R.id.conversation_content, id)
        showAction(row, id == openedId, animate = false)
    }

    internal fun closeSwipe() = reveal(INVALID_ROW_ID)

    internal fun resetSwipe() {
        openedId = INVALID_ROW_ID
        touchedId = INVALID_ROW_ID
        tracking = false
        swiping = false
        for (index in 0 until childCount) showAction(getChildAt(index), open = false, animate = false)
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                downX = event.x
                downY = event.y
                val position = pointToPosition(event.x.toInt(), event.y.toInt())
                touchedId = if (position == INVALID_POSITION) INVALID_ROW_ID else getItemIdAtPosition(position)
                if (openedId != touchedId) closeSwipe()
                tracking = touchedId != INVALID_ROW_ID
                swiping = false
            }
            MotionEvent.ACTION_MOVE -> {
                if (swiping) return true
                if (tracking) {
                    val dx = event.x - downX
                    val dy = event.y - downY
                    if (abs(dx) > slop && abs(dx) > abs(dy) &&
                        (dx < 0f || touchedId == openedId)) {
                        val cancel = MotionEvent.obtain(event)
                        cancel.action = MotionEvent.ACTION_CANCEL
                        super.dispatchTouchEvent(cancel)
                        cancel.recycle()
                        swiping = true
                        return true
                    }
                    if (abs(dy) > slop) {
                        tracking = false
                        closeSwipe()
                    }
                }
            }
            MotionEvent.ACTION_UP -> {
                if (swiping) {
                    val dx = event.x - downX
                    if (tracking && dx < -slop) reveal(touchedId)
                    else if (tracking && dx > slop) closeSwipe()
                    swiping = false
                    return true
                }
            }
            MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_POINTER_DOWN -> {
                tracking = false
                if (swiping) {
                    if (event.actionMasked == MotionEvent.ACTION_CANCEL) swiping = false
                    return true
                }
            }
        }
        return super.dispatchTouchEvent(event)
    }

    private fun reveal(id: Long) {
        if (openedId == id) return
        val previous = openedId
        openedId = id
        for (index in 0 until childCount) {
            val row = getChildAt(index)
            when (row.getTag(R.id.conversation_content) as? Long) {
                id -> showAction(row, true, animate = true)
                previous -> showAction(row, false, animate = true)
            }
        }
    }

    private fun showAction(row: View, open: Boolean, animate: Boolean) {
        val content = row.findViewById<View>(R.id.conversation_content)
        val button = row.findViewById<View>(R.id.conversation_delete)
        val params = button.layoutParams as FrameLayout.LayoutParams
        val offset = if (open) -(params.width + params.rightMargin).toFloat() else 0f
        content.animate().cancel()
        // Keep the action behind the foreground while it slides closed, but disable taps immediately.
        button.isClickable = open
        button.importantForAccessibility = if (open) IMPORTANT_FOR_ACCESSIBILITY_YES else IMPORTANT_FOR_ACCESSIBILITY_NO
        if (animate) content.animate().translationX(offset).setDuration(150L).start()
        else content.translationX = offset
    }
}
