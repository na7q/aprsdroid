package org.aprsdroid.app

import android.app.Activity
import androidx.core.content.ContextCompat
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Color
import android.graphics.Typeface
import android.os.Build
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import org.aprsdroid.app.settings.R
import java.text.NumberFormat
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

    fun setContent(activity: Activity, layout: Int, current: Int, ui: ActivityUi, detail: Boolean = false) {
        val content = activity.layoutInflater.inflate(layout, null)
        activity.setContentView(wrap(activity, content, current, ui, reselect = detail))
        installToolbar(activity, showBack = detail)
    }

    private fun installToolbar(activity: Activity, showBack: Boolean = false) {
        activity.window.statusBarColor = ContextCompat.getColor(activity, R.color.section_status_bar)
        activity.actionBar?.apply {
            setDisplayShowHomeEnabled(false)
            setDisplayHomeAsUpEnabled(showBack)
            setDisplayShowTitleEnabled(false)
            setBackgroundDrawable(activity.getDrawable(R.drawable.section_toolbar_background))
        }
        TrackingToolbar.install(activity)
    }

    fun attachSettingsNavigation(activity: Activity, ui: ActivityUi, mainSettings: Boolean) {
        val container = activity.findViewById<FrameLayout>(android.R.id.content)
        val content = container.getChildAt(0) ?: return
        // Android 16's PreferenceActivity root fits system windows by default.
        // WindowInsetsLayout already protects the outer activity content on Android 15+.
        if (Build.VERSION.SDK_INT >= 35) content.fitsSystemWindows = false
        container.removeView(content)
        container.addView(wrap(activity, content, R.id.preferences, ui, reselect = !mainSettings),
            FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        if (mainSettings) installToolbar(activity)
    }

    private fun wrap(activity: Activity, content: View, current: Int, ui: ActivityUi,
                     reselect: Boolean = false): LinearLayout {
        val density = activity.resources.displayMetrics.density
        fun dp(value: Int) = (value * density).roundToInt()

        val root = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        root.addView(content, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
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
                setOnClickListener {
                    if (!selected || reselect) ui.openSection(destination.id)
                }
            }
            val item = if (destination.id == R.id.conversations) withUnreadBadge(tab) else tab
            bar.addView(item, LinearLayout.LayoutParams(0, dp(54), 1f).apply {
                marginStart = dp(2)
                marginEnd = dp(2)
            })
        }
        root.addView(bar, LinearLayout.LayoutParams(MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        return root
    }

    private fun withUnreadBadge(tab: TextView): View {
        val context = tab.context
        val density = context.resources.displayMetrics.density
        fun dp(value: Int) = (value * density).roundToInt()
        val badge = TextView(context).apply {
            gravity = Gravity.CENTER
            textSize = 10f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(Color.rgb(177, 25, 36))
            setBackgroundResource(R.drawable.conversation_unread_badge)
            minWidth = dp(18)
            minHeight = dp(16)
            setPadding(dp(4), 0, dp(4), 0)
            maxLines = 1
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            visibility = View.GONE
        }
        val frame = FrameLayout(context).apply {
            addView(tab, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            addView(badge, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT,
                Gravity.TOP or Gravity.CENTER_HORIZONTAL).apply { topMargin = dp(2) })
        }
        badge.translationX = dp(13).toFloat()
        observeUnreadCounts(frame) { counts ->
            val unread = (counts[MessageKind.DIRECT] ?: 0) + (counts[MessageKind.GROUP] ?: 0)
            badge.visibility = if (unread > 0) View.VISIBLE else View.GONE
            badge.text = unreadBadgeText(context, unread)
            tab.contentDescription = if (unread > 0) context.getString(R.string.section_messages_unread,
                tab.text, context.resources.getQuantityString(R.plurals.msg_unread_count, unread, unread)) else null
        }
        return frame
    }

    fun unreadBadgeText(context: Context, count: Int): String =
        if (count > 99) context.getString(R.string.section_unread_badge_overflow)
        else NumberFormat.getIntegerInstance().format(count)

    fun observeUnreadCounts(anchor: View, onChanged: (Map<MessageKind, Int>) -> Unit) {
        val context = anchor.context
        val receiver = LocationReceiver2(object : LocationReceiver2.Loader<Map<MessageKind, Int>> {
            override fun load(intent: Intent?) = StorageDatabase.open(context).countUnreadByKind()

            override fun finish(result: Map<MessageKind, Int>) {
                if (anchor.isAttachedToWindow) onChanged(result)
            }

            override fun cancel(result: Map<MessageKind, Int>) = Unit
        })
        val listener = object : View.OnAttachStateChangeListener {
            @Suppress("DEPRECATION")
            override fun onViewAttachedToWindow(view: View) {
                val filter = IntentFilter(AprsService.MESSAGES_CHANGED)
                if (Build.VERSION.SDK_INT >= 33) context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
                else context.registerReceiver(receiver, filter)
                receiver.startTask(null)
            }

            override fun onViewDetachedFromWindow(view: View) {
                context.unregisterReceiver(receiver)
            }
        }
        anchor.addOnAttachStateChangeListener(listener)
        if (anchor.isAttachedToWindow) listener.onViewAttachedToWindow(anchor)
    }
}
