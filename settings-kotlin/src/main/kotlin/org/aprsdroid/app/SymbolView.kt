package org.aprsdroid.app

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import android.util.AttributeSet
import android.widget.ImageView
import org.aprsdroid.app.settings.R

class SymbolView(context: Context, attrs: AttributeSet?) : ImageView(context, attrs) {
    private var symbol = "/$"
    private val icons by lazy { iconBitmap(context) }
    private val symbolSize by lazy { icons.width / 16 }
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
    private val destination = Rect()

    fun getSymbol(): String = symbol

    fun setSymbol(newSymbol: String) {
        symbol = newSymbol
        invalidate()
    }

    private fun symbolRect(index: Int, page: Int): Rect {
        val top = (index / 16 + page * 6) * symbolSize
        val left = index % 16 * symbolSize
        return Rect(left, top, left + symbolSize, top + symbolSize)
    }

    override fun onDraw(canvas: Canvas) {
        destination.set(0, 0, width, height)
        val page = if (symbol[0] == '/') 0 else 1
        canvas.drawBitmap(icons, symbolRect(symbol[1] - '!', page), destination, paint)
        if (symbol[0] != '/' && symbol[0] != '\\') {
            canvas.drawBitmap(icons, symbolRect(symbol[0] - '!', 2), destination, paint)
        }
    }

    companion object {
        private var cachedIcons: Bitmap? = null

        @Synchronized
        private fun iconBitmap(context: Context): Bitmap {
            return cachedIcons ?: BitmapFactory.decodeResource(context.resources, R.drawable.allicons)
                .also { cachedIcons = it }
        }
    }
}
