package org.aprsdroid.app

import android.app.ActionBar
import android.app.Activity
import android.app.AlertDialog
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.TextView
import org.aprsdroid.app.settings.R
import kotlin.math.roundToInt

internal object TrackingToolbar {
    fun install(activity: Activity, ui: ActivityUi, compact: Boolean = false, search: View? = null) {
        val actionBar = activity.actionBar ?: return
        val controls = create(activity, ui, compact)
        val custom = if (search == null) controls else LinearLayout(activity).apply {
            setBaselineAligned(false)
            addView(controls, LinearLayout.LayoutParams(WRAP_CONTENT, MATCH_PARENT))
            addView(search, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
        }
        actionBar.setCustomView(custom, ActionBar.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        actionBar.setDisplayShowCustomEnabled(true)
    }

    @Suppress("DEPRECATION")
    private fun create(activity: Activity, ui: ActivityUi, compact: Boolean): View {
        val bar = activity.layoutInflater.inflate(R.layout.tracking_toolbar, null)
        val rf = bar.findViewById<TextView>(R.id.hub_rf_status)
        val aprsIs = bar.findViewById<TextView>(R.id.hub_is_status)
        val tracking = bar.findViewById<TextView>(R.id.tracking_menu)
        if (compact) {
            val inset = (4 * activity.resources.displayMetrics.density).roundToInt()
            bar.setPaddingRelative(inset, 0, inset, 0)
            for (status in listOf(rf, aprsIs)) {
                status.setPaddingRelative(inset, 0, inset, 0)
                status.compoundDrawablePadding = inset
            }
            tracking.text = ""
            tracking.setCompoundDrawablesRelativeWithIntrinsicBounds(0, 0, R.drawable.tracking_menu_compact, 0)
            tracking.setPaddingRelative(inset, 0, inset, 0)
        }

        fun refresh() {
            val status = AprsService.hubStatus
            renderLink(rf, R.string.hub_rf, status.rf)
            renderLink(aprsIs, R.string.hub_aprs_is, status.aprsIs)
            val trackingColor = if (status.tracking) 0xff72d69a.toInt() else 0xffedf2fa.toInt()
            tracking.setTextColor(trackingColor)
            if (compact) tracking.compoundDrawablesRelative[2]?.mutate()?.setTint(trackingColor)
            tracking.contentDescription = activity.getString(
                if (status.tracking) R.string.tracking_menu_active else R.string.tracking_menu)
        }

        tracking.setOnClickListener { anchor ->
            val popup = PopupMenu(activity, anchor)
            popup.menu.add(0, R.id.startstopbtn, 0, if (AprsService.hubStatus.tracking)
                R.string.stoplog else R.string.startlog)
            popup.menu.add(0, R.id.singlebtn, 1, R.string.singlelog)
            popup.setOnMenuItemClickListener { item ->
                when (item.itemId) {
                    R.id.startstopbtn -> {
                        if (AprsService.hubStatus.tracking) ui.stopAprsService()
                        else ui.startAprsService(ActivityUi.START_SERVICE)
                        true
                    }
                    R.id.singlebtn -> {
                        ui.startAprsService(ActivityUi.START_SERVICE_ONCE)
                        true
                    }
                    else -> false
                }
            }
            popup.show()
        }
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) = refresh()
        }
        bar.addOnAttachStateChangeListener(object : View.OnAttachStateChangeListener {
            override fun onViewAttachedToWindow(view: View) {
                val filter = IntentFilter(AprsService.HUB_STATUS_CHANGED)
                if (Build.VERSION.SDK_INT >= 33) activity.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
                else activity.registerReceiver(receiver, filter)
                refresh()
            }

            override fun onViewDetachedFromWindow(view: View) {
                activity.unregisterReceiver(receiver)
            }
        })
        return bar
    }

    private fun renderLink(view: TextView, label: Int, state: AprsService.LinkState) {
        val (color, description) = when (state) {
            AprsService.LinkState.READY -> 0xff72d69a.toInt() to R.string.hub_link_ready
            AprsService.LinkState.CONNECTING -> 0xffedbb69.toInt() to R.string.hub_link_connecting
            AprsService.LinkState.SEND_ONLY -> 0xff9dbce5.toInt() to R.string.hub_link_send_only
            AprsService.LinkState.OFF -> 0xff858b94.toInt() to R.string.hub_link_off
        }
        val context = view.context
        val name = context.getString(label)
        val detail = context.getString(description)
        val size = (8 * view.resources.displayMetrics.density).roundToInt()
        view.setCompoundDrawablesRelative(GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(color)
            setBounds(0, 0, size, size)
        }, null, null, null)
        view.contentDescription = context.getString(R.string.hub_link_summary, name, detail)
        view.setOnClickListener {
            AlertDialog.Builder(context).setTitle(name).setMessage(detail)
                .setPositiveButton(android.R.string.ok, null).show()
        }
    }
}
