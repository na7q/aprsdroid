package org.aprsdroid.app

import android.app.Activity
import android.app.AlertDialog
import android.content.ComponentName
import android.content.ServiceConnection
import android.os.IBinder
import android.text.Editable
import android.text.InputFilter
import android.text.InputType
import android.text.TextWatcher
import android.view.View
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.RadioGroup
import android.widget.ScrollView
import android.widget.TextView
import org.aprsdroid.app.settings.R

internal fun showStatusComposer(activity: Activity) {
    val form = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        val inset = (24 * resources.displayMetrics.density).toInt()
        setPadding(inset, inset / 2, inset, 0)
    }
    val input = EditText(activity).apply {
        id = View.generateViewId()
        setHint(R.string.hub_status_text)
        inputType = InputType.TYPE_CLASS_TEXT
        setSingleLine(true)
        filters = arrayOf(InputFilter.LengthFilter(AprsStatusReport.MAX_LENGTH))
        setBackgroundResource(R.drawable.message_search_background)
        val inset = (12 * resources.displayMetrics.density).toInt()
        setPaddingRelative(inset, inset, inset, inset)
    }
    form.addView(input)
    val count = TextView(activity).apply { gravity = android.view.Gravity.END }
    form.addView(count)
    fun addScheduleRow(topMarginDp: Int) = RadioGroup(activity).apply {
        orientation = RadioGroup.HORIZONTAL
        form.addView(this, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { topMargin = (topMarginDp * resources.displayMetrics.density).toInt() })
    }
    val modes = addScheduleRow(8)
    val off = modes.addScheduleOption(R.string.map_object_repeat_off)
    val fixed = modes.addScheduleOption(R.string.map_object_mode_fixed)
    val temp = modes.addScheduleOption(R.string.map_object_mode_temporary, last = true)
    val help = TextView(activity).apply {
        setPadding(0, (12 * resources.displayMetrics.density).toInt(), 0, 0)
    }
    form.addView(help)
    val timing = addScheduleRow(12)
    val defaults = timing.addScheduleOption(R.string.msg_repeat_default_timing)
    val custom = timing.addScheduleOption(R.string.map_object_custom_time, last = true)
    val summary = TextView(activity).apply {
        setPadding(0, (8 * resources.displayMetrics.density).toInt(), 0, 0)
    }
    form.addView(summary)
    val defaultInterval = 10
    val defaultDuration = 60
    fun timingField(label: Int, initial: String): Pair<LinearLayout, EditText> {
        val row = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        val field = EditText(activity).apply {
            id = View.generateViewId()
            inputType = InputType.TYPE_CLASS_NUMBER
            setBackgroundResource(R.drawable.message_search_background)
            val inset = (14 * resources.displayMetrics.density).toInt()
            setPaddingRelative(inset, inset / 2, inset, inset / 2)
            setText(initial)
        }
        row.addView(TextView(activity).apply {
            setText(label)
            labelFor = field.id
        })
        row.addView(field)
        form.addView(row)
        return row to field
    }
    val (intervalRow, interval) = timingField(R.string.hub_status_interval_minutes, defaultInterval.toString())
    val (durationRow, duration) = timingField(R.string.msg_repeat_duration_minutes, defaultDuration.toString())
    val feedback = TextView(activity).apply { accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE }
    form.addView(feedback)

    fun updateTiming() {
        val mode = modes.checkedRadioButtonId
        val repeats = mode != off.id
        val temporary = mode == temp.id
        val usesCustom = timing.checkedRadioButtonId == custom.id
        listOf(off, fixed, temp).forEach { it.isSelected = it.id == mode }
        defaults.isSelected = !usesCustom
        custom.isSelected = usesCustom
        help.setText(when (mode) {
            fixed.id -> R.string.hub_status_fixed_help
            temp.id -> R.string.map_object_repeat_help
            else -> R.string.msg_broadcast_send_once
        })
        timing.visibility = if (repeats) View.VISIBLE else View.GONE
        summary.visibility = if (repeats && !usesCustom) View.VISIBLE else View.GONE
        summary.text = if (temporary) {
            activity.getString(R.string.hub_status_temp_default, defaultInterval, defaultDuration)
        } else {
            activity.getString(R.string.hub_status_fixed_default, defaultInterval)
        }
        intervalRow.visibility = if (repeats && usesCustom) View.VISIBLE else View.GONE
        durationRow.visibility = if (temporary && usesCustom) View.VISIBLE else View.GONE
    }
    fun updateCount() {
        count.text = activity.getString(R.string.hub_status_count, input.length(), AprsStatusReport.MAX_LENGTH)
    }

    modes.check(off.id)
    timing.check(defaults.id)
    timing.setOnCheckedChangeListener { _, _ -> updateTiming() }
    modes.setOnCheckedChangeListener { _, _ -> updateTiming() }
    updateTiming()
    input.addTextChangedListener(object : TextWatcher {
        override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit
        override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) = updateCount()
        override fun afterTextChanged(s: Editable?) = Unit
    })
    updateCount()

    var sender: AprsService.StatusSender? = null
    val dialog = AlertDialog.Builder(activity, R.style.RoundedAlertDialogTheme)
        .setTitle(R.string.hub_send_status)
        .setView(ScrollView(activity).apply { addView(form) })
        .setNegativeButton(android.R.string.cancel, null)
        .setNeutralButton(R.string.msg_stop_repeating, null)
        .setPositiveButton(R.string.msg_send_action, null)
        .show()
    val stop = dialog.getButton(AlertDialog.BUTTON_NEUTRAL)
    stop.visibility = View.GONE
    val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, service: IBinder) {
            if (!dialog.isShowing) return
            sender = service as? AprsService.StatusSender
            val active = sender?.activeRepeat()
            stop.visibility = if (active == null) View.GONE else View.VISIBLE
            if (active != null) {
                if (input.text.isEmpty()) input.setText(active.text)
                val temporary = active.durationMinutes != null
                interval.setText(active.intervalMinutes.toString())
                duration.setText((active.durationMinutes ?: defaultDuration).toString())
                modes.check(if (temporary) temp.id else fixed.id)
                val usesDefault = active.intervalMinutes == defaultInterval &&
                    (!temporary || active.durationMinutes == defaultDuration)
                timing.check(if (usesDefault) defaults.id else custom.id)
                updateTiming()
            }
            feedback.text = ""
        }

        override fun onServiceDisconnected(name: ComponentName) {
            sender = null
            stop.visibility = View.GONE
        }
    }
    val bound = activity.bindService(AprsService.intent(activity, AprsService.STATUS_SEND_BIND), connection, 0)
    dialog.setOnDismissListener { if (bound) activity.unbindService(connection) }
    stop.setOnClickListener {
        sender?.stopRepeating()
        stop.visibility = View.GONE
        feedback.setText(R.string.hub_status_repeats_stopped)
    }
    dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
        val text = input.text.toString()
        if (AprsStatusReport.encode(text) == null) {
            input.error = activity.getString(R.string.hub_status_invalid)
            return@setOnClickListener
        }
        val usesCustom = timing.checkedRadioButtonId == custom.id
        val intervalMinutes = when (modes.checkedRadioButtonId) {
            fixed.id, temp.id -> if (usesCustom) {
                interval.text.toString().toIntOrNull()?.takeIf { it > 0 }
            } else defaultInterval
            else -> 0
        }
        if (intervalMinutes == null) {
            interval.error = activity.getString(R.string.hub_status_interval_invalid)
            return@setOnClickListener
        }
        val durationMinutes = if (modes.checkedRadioButtonId != temp.id) null else if (!usesCustom) {
            defaultDuration
        } else {
            duration.text.toString().toIntOrNull()?.takeIf { it > intervalMinutes } ?: run {
                duration.error = activity.getString(R.string.map_object_duration_invalid)
                return@setOnClickListener
            }
        }
        if (sender?.send(text, intervalMinutes, durationMinutes) == true) dialog.dismiss()
        else feedback.setText(R.string.hub_status_connection_required)
    }
}
