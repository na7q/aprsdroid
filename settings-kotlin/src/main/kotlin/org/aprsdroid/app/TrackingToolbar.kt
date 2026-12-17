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
import android.view.Menu
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.widget.ImageButton
import android.widget.PopupMenu
import android.widget.TextView
import org.aprsdroid.app.settings.R
import kotlin.math.roundToInt

internal object TrackingToolbar {
    fun install(activity: Activity) {
        val actionBar = activity.actionBar ?: return
        actionBar.setCustomView(createStatusBar(activity), ActionBar.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        actionBar.setDisplayShowCustomEnabled(true)
    }

    private fun createStatusBar(activity: Activity): View {
        val bar = activity.layoutInflater.inflate(R.layout.tracking_toolbar, null)
        val rf = bar.findViewById<TextView>(R.id.hub_rf_status)
        val aprsIs = bar.findViewById<TextView>(R.id.hub_is_status)
        observeStatus(bar) {
            val status = AprsService.hubStatus
            renderLink(rf, R.string.hub_rf, status.rf)
            renderLink(aprsIs, R.string.hub_aprs_is, status.aprsIs)
        }
        return bar
    }

    fun addTrackingAction(activity: Activity, menu: Menu, ui: ActivityUi) {
        activity.menuInflater.inflate(R.menu.section_tracking, menu)
        val tracking = menu.findItem(R.id.section_tracking_action).actionView as ImageButton
        bindTrackingMenu(tracking, ui)
        observeStatus(tracking) { renderTracking(tracking) }
    }

    private fun renderTracking(tracking: ImageButton) {
        val active = AprsService.hubStatus.tracking
        val color = if (active) 0xff72d69a.toInt() else 0xffedf2fa.toInt()
        tracking.setColorFilter(color)
        tracking.contentDescription = tracking.context.getString(
            if (active) R.string.tracking_menu_active else R.string.tracking_menu
        )
    }

    private fun bindTrackingMenu(tracking: ImageButton, ui: ActivityUi) {
        tracking.setOnClickListener { anchor ->
            val popup = PopupMenu(anchor.context, anchor)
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
    }

    @Suppress("DEPRECATION")
    internal fun observeStatus(view: View, refresh: () -> Unit) {
        val context = view.context
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) = refresh()
        }
        val listener = object : View.OnAttachStateChangeListener {
            override fun onViewAttachedToWindow(view: View) {
                val filter = IntentFilter(AprsService.HUB_STATUS_CHANGED)
                if (Build.VERSION.SDK_INT >= 33) context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
                else context.registerReceiver(receiver, filter)
                refresh()
            }

            override fun onViewDetachedFromWindow(view: View) {
                context.unregisterReceiver(receiver)
            }
        }
        view.addOnAttachStateChangeListener(listener)
        if (view.isAttachedToWindow) listener.onViewAttachedToWindow(view)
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
            AlertDialog.Builder(context, R.style.RoundedAlertDialogTheme).setTitle(name).setMessage(detail)
                .setPositiveButton(android.R.string.ok, null).show()
        }
    }
}
