package org.aprsdroid.app

import android.app.Activity
import android.graphics.Color
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.widget.LinearLayout
import android.widget.TextView
import org.aprsdroid.app.settings.R
import kotlin.math.roundToInt

internal object SectionNavigation {
    private data class Destination(val id: Int, val title: Int, val icon: Int)

    private val destinations = listOf(
        Destination(R.id.hub, R.string.section_hub, R.drawable.section_hub),
        Destination(R.id.map, R.string.sta_map, R.drawable.section_map),
        Destination(R.id.conversations, R.string.app_messages, R.drawable.section_messages),
        Destination(R.id.log, R.string.section_log, R.drawable.section_log),
        Destination(R.id.preferences, R.string.section_settings, R.drawable.section_settings)
    )

    fun setContent(activity: Activity, layout: Int, current: Int, ui: ActivityUi) {
        val density = activity.resources.displayMetrics.density
        fun dp(value: Int) = (value * density).roundToInt()

        val root = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        root.addView(activity.layoutInflater.inflate(layout, root, false),
            LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        root.addView(View(activity).apply { setBackgroundColor(Color.rgb(42, 45, 51)) },
            LinearLayout.LayoutParams(MATCH_PARENT, dp(1)))
        val bar = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(dp(8), dp(4), dp(8), dp(4))
            setBackgroundColor(Color.rgb(20, 22, 26))
        }
        for (destination in destinations) {
            val selected = destination.id == current
            val color = if (selected) Color.rgb(212, 232, 254) else Color.rgb(183, 190, 199)
            val tab = TextView(activity).apply {
                gravity = Gravity.CENTER
                setPadding(dp(4), dp(5), dp(4), dp(5))
                text = activity.getText(destination.title)
                textSize = 12f
                maxLines = 1
                ellipsize = android.text.TextUtils.TruncateAt.END
                setTextColor(color)
                val icon = activity.getDrawable(destination.icon)?.mutate()
                icon?.setTint(color)
                setCompoundDrawablesWithIntrinsicBounds(null, icon, null, null)
                compoundDrawablePadding = dp(3)
                setBackgroundResource(R.drawable.section_tab_background)
                isSelected = selected
                isFocusable = true
                setOnClickListener { if (!selected) ui.openSection(destination.id) }
            }
            bar.addView(tab, LinearLayout.LayoutParams(0, dp(54), 1f).apply {
                marginStart = dp(2)
                marginEnd = dp(2)
            })
        }
        root.addView(bar, LinearLayout.LayoutParams(MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        activity.setContentView(root)
        activity.actionBar?.apply {
            setDisplayShowHomeEnabled(false)
            setDisplayHomeAsUpEnabled(false)
            setDisplayShowTitleEnabled(false)
        }
    }
}
