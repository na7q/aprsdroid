package org.aprsdroid.app

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.view.MotionEvent
import android.view.View
import kotlin.math.abs
import kotlin.math.min

internal class OfflineAreaPreview(
    context: Context,
    private val snapshot: Bitmap?,
    private val aspect: Float,
    selection: RectF
) : View(context) {
    val selection = RectF(selection)
    private val start = RectF()
    private val image = RectF()
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
    private val path = Path()
    private val density = resources.displayMetrics.density
    private var startX = 0f
    private var startY = 0f
    private var dragX = 0
    private var dragY = 0
    private var moving = false
    private var pointer = MotionEvent.INVALID_POINTER_ID

    override fun onSizeChanged(width: Int, height: Int, oldWidth: Int, oldHeight: Int) {
        val fittedWidth = min(width.toFloat(), height * aspect)
        val fittedHeight = fittedWidth / aspect
        image.set((width - fittedWidth) / 2, (height - fittedHeight) / 2,
            (width + fittedWidth) / 2, (height + fittedHeight) / 2)
    }

    private fun px(x: Float) = image.left + x * image.width()
    private fun py(y: Float) = image.top + y * image.height()

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        canvas.save()
        canvas.clipRect(image)
        paint.style = Paint.Style.FILL
        paint.color = 0xff424242.toInt()
        canvas.drawRect(image, paint)
        snapshot?.let { canvas.drawBitmap(it, null, image, paint) }
        drawSelection(canvas, selection)
        canvas.restore()
    }

    private fun drawSelection(canvas: Canvas, rect: RectF) {
        val bounds = RectF(px(rect.left), py(rect.top), px(rect.right), py(rect.bottom))
        path.reset()
        path.fillType = Path.FillType.EVEN_ODD
        path.addRect(image, Path.Direction.CW)
        path.addRect(bounds, Path.Direction.CW)
        paint.color = 0x77000000
        canvas.drawPath(path, paint)
        paint.color = Color.WHITE
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = 2 * density
        canvas.drawRect(bounds, paint)
        paint.style = Paint.Style.FILL
        for (x in floatArrayOf(bounds.left, bounds.right)) {
            for (y in floatArrayOf(bounds.top, bounds.bottom)) {
                paint.color = 0xff17385c.toInt()
                canvas.drawCircle(x, y, 9 * density, paint)
                paint.color = Color.WHITE
                canvas.drawCircle(x, y, 6 * density, paint)
            }
        }
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val rect = selection
        if (image.isEmpty) return false
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                val x = event.x
                val y = event.y
                val radius = 32 * density
                if (!image.contains(x, y)) return false
                startX = (x - image.left) / image.width()
                startY = (y - image.top) / image.height()
                val leftDistance = abs(x - px(rect.left))
                val rightDistance = abs(x - px(rect.right))
                val topDistance = abs(y - py(rect.top))
                val bottomDistance = abs(y - py(rect.bottom))
                dragX = if (min(leftDistance, rightDistance) > radius) 0 else if (leftDistance <= rightDistance) -1 else 1
                dragY = if (min(topDistance, bottomDistance) > radius) 0 else if (topDistance <= bottomDistance) -1 else 1
                moving = dragX == 0 || dragY == 0
                if (moving && !rect.contains(startX, startY)) return false
                start.set(rect)
                pointer = event.getPointerId(0)
                parent.requestDisallowInterceptTouchEvent(true)
            }
            MotionEvent.ACTION_MOVE -> {
                val index = event.findPointerIndex(pointer)
                if (index < 0) return true
                val dx = (event.getX(index) - image.left) / image.width() - startX
                val dy = (event.getY(index) - image.top) / image.height() - startY
                if (moving) {
                    rect.set(start)
                    rect.offset(dx.coerceIn(-start.left, 1 - start.right), dy.coerceIn(-start.top, 1 - start.bottom))
                } else {
                    val minWidth = min(36 * density / image.width(), 0.25f)
                    val minHeight = min(36 * density / image.height(), 0.25f)
                    if (dragX < 0) rect.left = (start.left + dx).coerceIn(0f, (rect.right - minWidth).coerceAtLeast(0f))
                    else rect.right = (start.right + dx).coerceIn((rect.left + minWidth).coerceAtMost(1f), 1f)
                    if (dragY < 0) rect.top = (start.top + dy).coerceIn(0f, (rect.bottom - minHeight).coerceAtLeast(0f))
                    else rect.bottom = (start.bottom + dy).coerceIn((rect.top + minHeight).coerceAtMost(1f), 1f)
                }
                invalidate()
            }
            MotionEvent.ACTION_POINTER_UP -> {
                if (event.getPointerId(event.actionIndex) == pointer) endDrag()
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> endDrag()
        }
        return true
    }

    private fun endDrag() {
        pointer = MotionEvent.INVALID_POINTER_ID
        parent.requestDisallowInterceptTouchEvent(false)
    }
}
