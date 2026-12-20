package org.aprsdroid.app

import android.app.Activity
import android.view.View
import android.view.WindowInsets
import androidx.annotation.RequiresApi

/** Keeps activity content inside system bars and below the framework action bar. */
@RequiresApi(35)
internal object WindowInsetsLayout {
    fun install(activity: Activity) {
        val attributes = activity.obtainStyledAttributes(intArrayOf(android.R.attr.windowIsFloating))
        val floating = try {
            attributes.getBoolean(0, false)
        } finally {
            attributes.recycle()
        }
        if (floating) return

        val decor = activity.window.decorView
        val content = activity.findViewById<View>(android.R.id.content) ?: return
        val toolbarId = activity.resources.getIdentifier("action_bar", "id", "android")
        val contentPosition = IntArray(2)
        val decorPosition = IntArray(2)
        val toolbarPosition = IntArray(2)
        val baseLeft = content.paddingLeft
        val baseTop = content.paddingTop
        val baseRight = content.paddingRight
        val baseBottom = content.paddingBottom

        content.viewTreeObserver.addOnPreDrawListener {
            val insets = decor.rootWindowInsets?.getInsets(
                WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime()
            ) ?: return@addOnPreDrawListener true
            decor.getLocationInWindow(decorPosition)
            content.getLocationInWindow(contentPosition)
            val leftEdge = contentPosition[0] - decorPosition[0]
            val topEdge = contentPosition[1] - decorPosition[1]

            // The framework may already reserve part of the window for these bars.
            // Only pad the portion that still overlaps the content frame.
            val toolbar = decor.findViewById<View>(toolbarId)
            val toolbarBottom = if (toolbar != null && toolbar.isShown) {
                toolbar.getLocationInWindow(toolbarPosition)
                toolbarPosition[1] - decorPosition[1] + toolbar.height
            } else 0
            val left = baseLeft + (insets.left - leftEdge).coerceAtLeast(0)
            val top = baseTop + (maxOf(insets.top, toolbarBottom) - topEdge).coerceAtLeast(0)
            val right = baseRight + (leftEdge + content.width - decor.width + insets.right).coerceAtLeast(0)
            val bottom = baseBottom + (topEdge + content.height - decor.height + insets.bottom).coerceAtLeast(0)
            if (left == content.paddingLeft && top == content.paddingTop &&
                right == content.paddingRight && bottom == content.paddingBottom) {
                true
            } else {
                content.setPadding(left, top, right, bottom)
                false
            }
        }
    }
}
