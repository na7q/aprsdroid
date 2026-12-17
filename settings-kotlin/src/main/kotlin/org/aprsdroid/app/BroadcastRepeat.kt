package org.aprsdroid.app

import android.app.AlertDialog
import android.content.Context
import android.database.Cursor
import android.text.InputType
import android.view.View
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.RadioButton
import android.widget.RadioGroup
import android.widget.TextView
import org.aprsdroid.app.StorageDatabase.Message
import org.aprsdroid.app.settings.R

internal data class BroadcastRepeat(val mode: Mode = Mode.OFF, val intervalSeconds: Int = 0, val limit: Int = 0) {
    enum class Mode(val label: Int) {
        OFF(R.string.map_object_repeat_off),
        TEMP(R.string.map_object_mode_temporary),
        DECAY(R.string.map_object_mode_decay)
    }

    fun finished(attempts: Int): Boolean = when (mode) {
        Mode.OFF -> attempts > 0
        Mode.TEMP -> false
        Mode.DECAY -> attempts > limit
    }

    fun delay(attempts: Int): Long = if (mode == Mode.DECAY) decayDelayMillis(intervalSeconds, attempts)
        else intervalSeconds * 1000L

    fun state(): IntArray = intArrayOf(mode.ordinal, intervalSeconds, limit)

    companion object {
        fun restore(state: IntArray?): BroadcastRepeat {
            val mode = Mode.values().getOrNull(state?.getOrNull(0) ?: 0) ?: Mode.OFF
            val interval = state?.getOrNull(1) ?: 0
            val limit = state?.getOrNull(2) ?: 0
            if (mode == Mode.OFF || interval <= 0 || limit <= 0) return BroadcastRepeat()
            if (mode == Mode.TEMP && interval >= limit * 60L) return BroadcastRepeat()
            return BroadcastRepeat(mode, interval, limit)
        }

        fun read(cursor: Cursor): BroadcastRepeat = restore(intArrayOf(
            cursor.getInt(cursor.getColumnIndexOrThrow(Message.REPEAT_MODE)),
            cursor.getInt(cursor.getColumnIndexOrThrow(Message.REPEAT_INTERVAL)),
            cursor.getInt(cursor.getColumnIndexOrThrow(Message.REPEAT_LIMIT))
        ))
    }
}

internal fun showBroadcastRepeatSettings(context: Context, prefs: PrefsWrapper, initial: BroadcastRepeat,
                                         bulletin: Boolean, onSaved: (BroadcastRepeat) -> Unit) {
    val form = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        val inset = (24 * resources.displayMetrics.density).toInt()
        setPadding(inset, inset / 2, inset, 0)
    }
    val row = RadioGroup(context).apply { orientation = RadioGroup.HORIZONTAL }
    form.addView(row)
    val modes = if (bulletin) BroadcastRepeat.Mode.values().toList()
        else listOf(BroadcastRepeat.Mode.OFF, BroadcastRepeat.Mode.DECAY)
    val options = modes.associateWith { mode ->
        RadioButton(context).apply {
            id = View.generateViewId()
            setText(mode.label)
            isAllCaps = false
            setButtonDrawable(null as android.graphics.drawable.Drawable?)
            setBackgroundResource(R.drawable.message_filter_background)
            gravity = android.view.Gravity.CENTER
            minHeight = (48 * resources.displayMetrics.density).toInt()
            row.addView(this, RadioGroup.LayoutParams(0, RadioGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
                if (mode != BroadcastRepeat.Mode.DECAY) marginEnd = (4 * resources.displayMetrics.density).toInt()
            })
        }
    }
    var mode = initial.mode.takeIf { it in modes } ?: BroadcastRepeat.Mode.OFF
    val help = TextView(context)
    form.addView(help)
    val fields = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
    form.addView(fields)
    val intervalLabel = TextView(context).also { fields.addView(it) }
    val limitLabel = TextView(context)
    fun input() = EditText(context).apply {
        id = View.generateViewId()
        inputType = InputType.TYPE_CLASS_NUMBER
        setBackgroundResource(R.drawable.message_search_background)
        val inset = (14 * resources.displayMetrics.density).toInt()
        setPaddingRelative(inset, inset / 2, inset, inset / 2)
        fields.addView(this, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
    }
    val interval = input()
    fields.addView(limitLabel)
    val limit = input()
    intervalLabel.labelFor = interval.id
    limitLabel.labelFor = limit.id
    val defaultInterval = prefs.getStringInt("p.retry", 30)
    val defaultCount = prefs.getStringInt("p.messaging", 7)
    val drafts = mutableMapOf(initial.mode to (initial.intervalSeconds to initial.limit))
    fun render() {
        for ((option, button) in options) button.isSelected = option == mode
        val decay = mode == BroadcastRepeat.Mode.DECAY
        fields.visibility = if (mode == BroadcastRepeat.Mode.OFF) View.GONE else View.VISIBLE
        intervalLabel.setText(R.string.map_object_decay_interval)
        limitLabel.setText(if (decay) R.string.map_object_decay_count else R.string.msg_repeat_duration_minutes)
        help.text = when (mode) {
            BroadcastRepeat.Mode.OFF -> context.getString(R.string.msg_broadcast_send_once)
            BroadcastRepeat.Mode.TEMP -> context.getString(R.string.map_object_repeat_help)
            BroadcastRepeat.Mode.DECAY -> context.getString(if (bulletin) R.string.map_object_decay_help
                else R.string.msg_group_decay_help) + "\n" +
                context.getString(R.string.map_object_decay_defaults, defaultInterval, defaultCount)
        }
        val (seconds, count) = drafts[mode] ?: if (decay) defaultInterval to defaultCount else 600 to 60
        interval.setText(seconds.toString())
        limit.setText(count.toString())
    }
    row.check(options.getValue(mode).id)
    row.setOnCheckedChangeListener { _, id ->
        drafts[mode] = (interval.text.toString().toIntOrNull() ?: 0) to (limit.text.toString().toIntOrNull() ?: 0)
        mode = options.entries.first { it.value.id == id }.key
        render()
    }
    render()
    val dialog = AlertDialog.Builder(context, R.style.RoundedAlertDialogTheme)
        .setTitle(R.string.map_object_repeat_settings)
        .setView(android.widget.ScrollView(context).apply { addView(form) })
        .setNegativeButton(android.R.string.cancel, null)
        .setPositiveButton(R.string.map_object_save_changes, null)
        .show()
    dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
        val seconds = interval.text.toString().toIntOrNull() ?: 0
        val count = limit.text.toString().toIntOrNull() ?: 0
        val repeat = BroadcastRepeat.restore(intArrayOf(mode.ordinal, seconds, count))
        if (mode != BroadcastRepeat.Mode.OFF && repeat.mode == BroadcastRepeat.Mode.OFF) {
            (if (seconds <= 0) interval else limit).error = context.getString(
                if (mode == BroadcastRepeat.Mode.TEMP && count > 0) R.string.map_object_duration_invalid
                else R.string.msg_repeat_values_invalid)
            return@setOnClickListener
        }
        onSaved(repeat)
        dialog.dismiss()
    }
}
