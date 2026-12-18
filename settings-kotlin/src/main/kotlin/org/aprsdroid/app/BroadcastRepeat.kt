package org.aprsdroid.app

import android.app.AlertDialog
import android.content.Context
import android.database.Cursor
import android.text.InputType
import android.view.View
import android.widget.CheckBox
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.RadioButton
import android.widget.RadioGroup
import android.widget.TextView
import org.aprsdroid.app.StorageDatabase.Message
import org.aprsdroid.app.settings.R

internal data class BroadcastRepeat @JvmOverloads constructor(
    val mode: Mode = Mode.OFF,
    val intervalSeconds: Int = 0,
    val limit: Int = 0,
    val extraSend: Boolean = false
) {
    enum class Mode(val label: Int) {
        OFF(R.string.map_object_repeat_off),
        TEMP(R.string.map_object_mode_temporary),
        DECAY(R.string.map_object_mode_decay)
    }

    fun finished(attempts: Int): Boolean = when (mode) {
        Mode.OFF -> attempts > (if (extraSend) 1 else 0)
        Mode.TEMP -> false
        Mode.DECAY -> attempts > limit
    }

    fun delay(attempts: Int): Long = when (mode) {
        Mode.OFF -> if (extraSend) 30_000L else 0L
        Mode.TEMP -> intervalSeconds * 1000L
        Mode.DECAY -> decayDelayMillis(intervalSeconds, attempts)
    }

    fun state(): IntArray = intArrayOf(mode.ordinal, intervalSeconds, limit, if (extraSend) 1 else 0)

    companion object {
        fun defaultFor(kind: MessageKind, prefs: PrefsWrapper): BroadcastRepeat =
            if (kind == MessageKind.DIRECT) withDefaultTiming(Mode.DECAY, prefs) else BroadcastRepeat()

        fun withDefaultTiming(mode: Mode, prefs: PrefsWrapper): BroadcastRepeat = when (mode) {
            Mode.OFF -> BroadcastRepeat()
            Mode.TEMP -> BroadcastRepeat(mode, 600, 60)
            Mode.DECAY -> BroadcastRepeat(mode, prefs.getStringInt("p.retry", 30).coerceAtLeast(1),
                prefs.getStringInt("p.messaging", 7).coerceAtLeast(1))
        }

        fun restore(state: IntArray?): BroadcastRepeat {
            val mode = Mode.values().getOrNull(state?.getOrNull(0) ?: 0) ?: Mode.OFF
            val interval = state?.getOrNull(1) ?: 0
            val limit = state?.getOrNull(2) ?: 0
            if (mode == Mode.OFF) return BroadcastRepeat(extraSend = state?.getOrNull(3) == 1)
            if (interval <= 0 || limit <= 0) return BroadcastRepeat()
            if (mode == Mode.TEMP && interval >= limit * 60L) return BroadcastRepeat()
            return BroadcastRepeat(mode, interval, limit)
        }

        fun read(cursor: Cursor): BroadcastRepeat = restore(intArrayOf(
            cursor.getInt(cursor.getColumnIndexOrThrow(Message.REPEAT_MODE)),
            cursor.getInt(cursor.getColumnIndexOrThrow(Message.REPEAT_INTERVAL)),
            cursor.getInt(cursor.getColumnIndexOrThrow(Message.REPEAT_LIMIT)),
            cursor.getInt(cursor.getColumnIndexOrThrow(Message.REPEAT_EXTRA))
        ))
    }
}

private fun repeatChoiceKey(kind: MessageKind) = "p.message_repeat_choice.${kind.id}"

private fun customTimingKey(kind: MessageKind, mode: BroadcastRepeat.Mode) =
    "p.message_repeat_custom.${kind.id}.${mode.name}"

internal fun loadComposerRepeat(kind: MessageKind, prefs: PrefsWrapper): Pair<BroadcastRepeat, Boolean> {
    val choice = prefs.getString(repeatChoiceKey(kind), null)?.split(',')
    val mode = BroadcastRepeat.Mode.values().firstOrNull { it.name == choice?.firstOrNull() }
    if (mode == null || (kind == MessageKind.GROUP && mode == BroadcastRepeat.Mode.TEMP)) {
        return BroadcastRepeat.defaultFor(kind, prefs) to false
    }
    if (mode == BroadcastRepeat.Mode.OFF) {
        return BroadcastRepeat(extraSend = choice?.getOrNull(1) == "extra") to false
    }
    if (choice?.getOrNull(1) == "custom") {
        val values = prefs.getString(customTimingKey(kind, mode), null)?.split(',')
        val repeat = BroadcastRepeat.restore(intArrayOf(mode.ordinal,
            values?.getOrNull(0)?.toIntOrNull() ?: 0, values?.getOrNull(1)?.toIntOrNull() ?: 0))
        if (repeat.mode == mode) return repeat to true
    }
    return BroadcastRepeat.withDefaultTiming(mode, prefs) to false
}

internal fun showBroadcastRepeatSettings(context: Context, prefs: PrefsWrapper, initial: BroadcastRepeat,
                                         kind: MessageKind, initialCustom: Boolean,
                                         onSaved: (BroadcastRepeat, Boolean) -> Unit) {
    val form = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        val inset = (24 * resources.displayMetrics.density).toInt()
        setPadding(inset, inset / 2, inset, 0)
    }
    fun addRow() = RadioGroup(context).apply {
        orientation = RadioGroup.HORIZONTAL
        form.addView(this)
    }
    fun RadioGroup.addOption(label: Int, last: Boolean = false) = RadioButton(context).apply {
        id = View.generateViewId()
        setText(label)
        isAllCaps = false
        setButtonDrawable(null as android.graphics.drawable.Drawable?)
        setBackgroundResource(R.drawable.message_filter_background)
        gravity = android.view.Gravity.CENTER
        minHeight = (48 * resources.displayMetrics.density).toInt()
        addView(this, RadioGroup.LayoutParams(0, RadioGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
            if (!last) marginEnd = (4 * resources.displayMetrics.density).toInt()
        })
    }
    val row = addRow()
    val modes = if (kind != MessageKind.GROUP) BroadcastRepeat.Mode.values().toList()
        else listOf(BroadcastRepeat.Mode.OFF, BroadcastRepeat.Mode.DECAY)
    val options = modes.associateWith { row.addOption(it.label, it == modes.last()) }
    var mode = initial.mode.takeIf { it in modes } ?: BroadcastRepeat.Mode.OFF
    val help = TextView(context)
    form.addView(help, LinearLayout.LayoutParams(
        LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply {
        topMargin = (12 * form.resources.displayMetrics.density).toInt()
    })
    val timingRow = addRow()
    (timingRow.layoutParams as LinearLayout.LayoutParams).topMargin =
        (12 * form.resources.displayMetrics.density).toInt()
    val defaultTiming = timingRow.addOption(R.string.msg_repeat_default_timing)
    val customTiming = timingRow.addOption(R.string.map_object_custom_time, last = true)
    val defaultTimingSummary = TextView(context)
    form.addView(defaultTimingSummary, LinearLayout.LayoutParams(
        LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply {
        topMargin = (8 * form.resources.displayMetrics.density).toInt()
    })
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
    val extra = CheckBox(context).apply {
        setText(R.string.msg_broadcast_repeat_extra)
        isChecked = initial.extraSend
        form.addView(this, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply {
            topMargin = (12 * resources.displayMetrics.density).toInt()
        })
    }
    intervalLabel.labelFor = interval.id
    limitLabel.labelFor = limit.id
    fun defaults() = BroadcastRepeat.withDefaultTiming(mode, prefs)
    val customModes = mutableSetOf<BroadcastRepeat.Mode>()
    val drafts = mutableMapOf<BroadcastRepeat.Mode, Pair<String, String>>()
    if (initialCustom && mode != BroadcastRepeat.Mode.OFF) {
        customModes.add(mode)
        drafts[mode] = initial.intervalSeconds.toString() to initial.limit.toString()
    }
    fun saveDraft() {
        if (mode in customModes) drafts[mode] = interval.text.toString() to limit.text.toString()
    }
    fun renderTiming() {
        val custom = mode in customModes
        defaultTiming.isSelected = !custom
        customTiming.isSelected = custom
        fields.visibility = if (mode != BroadcastRepeat.Mode.OFF && custom) View.VISIBLE else View.GONE
        val showDefault = mode != BroadcastRepeat.Mode.OFF && !custom
        defaultTimingSummary.visibility = if (showDefault) View.VISIBLE else View.GONE
        if (showDefault) {
            val (_, seconds, count) = defaults()
            defaultTimingSummary.text = if (mode == BroadcastRepeat.Mode.TEMP) {
                context.getString(R.string.msg_schedule_temp_default, seconds / 60, count)
            } else {
                val summary = if (kind == MessageKind.DIRECT) R.plurals.msg_schedule_direct_decay_default
                    else R.plurals.msg_schedule_decay_default
                context.resources.getQuantityString(summary, count, seconds, count)
            }
        }
    }
    fun render() {
        for ((option, button) in options) button.isSelected = option == mode
        val decay = mode == BroadcastRepeat.Mode.DECAY
        timingRow.visibility = if (mode == BroadcastRepeat.Mode.OFF) View.GONE else View.VISIBLE
        extra.visibility = if (mode == BroadcastRepeat.Mode.OFF) View.VISIBLE else View.GONE
        intervalLabel.setText(R.string.map_object_decay_interval)
        limitLabel.setText(when {
            !decay -> R.string.msg_repeat_duration_minutes
            kind == MessageKind.DIRECT -> R.string.msg_schedule_retry_count
            else -> R.string.map_object_decay_count
        })
        val description = when (mode) {
            BroadcastRepeat.Mode.OFF -> context.getString(if (extra.isChecked)
                R.string.msg_broadcast_repeat_duplicate_help else R.string.msg_broadcast_send_once)
            BroadcastRepeat.Mode.TEMP -> context.getString(if (kind == MessageKind.DIRECT)
                R.string.msg_schedule_direct_temp_help else R.string.map_object_repeat_help)
            BroadcastRepeat.Mode.DECAY -> context.getString(when (kind) {
                MessageKind.DIRECT -> R.string.msg_schedule_direct_decay_help
                MessageKind.GROUP -> R.string.msg_group_decay_help
                MessageKind.BULLETIN -> R.string.map_object_decay_help
            })
        }
        help.text = if (kind == MessageKind.DIRECT && mode != BroadcastRepeat.Mode.OFF) {
            context.getString(R.string.msg_schedule_direct_ack_help, description)
        } else {
            description
        }
        val (_, defaultSeconds, defaultLimit) = defaults()
        val stored = prefs.getString(customTimingKey(kind, mode), null)?.split(',', limit = 2)
        val (seconds, count) = drafts[mode] ?: (
            (stored?.getOrNull(0) ?: defaultSeconds.toString()) to
            (stored?.getOrNull(1) ?: defaultLimit.toString()))
        interval.error = null
        limit.error = null
        interval.setText(seconds)
        limit.setText(count)
        timingRow.check(if (mode in customModes) customTiming.id else defaultTiming.id)
        renderTiming()
    }
    row.check(options.getValue(mode).id)
    row.setOnCheckedChangeListener { _, id ->
        saveDraft()
        mode = options.entries.first { it.value.id == id }.key
        render()
    }
    render()
    timingRow.setOnCheckedChangeListener { _, id ->
        if (id == customTiming.id) {
            customModes.add(mode)
        } else {
            saveDraft()
            customModes.remove(mode)
        }
        renderTiming()
    }
    extra.setOnCheckedChangeListener { _, checked ->
        help.setText(if (checked) R.string.msg_broadcast_repeat_duplicate_help else R.string.msg_broadcast_send_once)
    }
    val dialog = AlertDialog.Builder(context, R.style.RoundedAlertDialogTheme)
        .setTitle(R.string.msg_send_schedule)
        .setView(android.widget.ScrollView(context).apply { addView(form) })
        .setNegativeButton(android.R.string.cancel, null)
        .setPositiveButton(R.string.map_object_save_changes, null)
        .show()
    dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
        val custom = mode in customModes
        val (_, defaultSeconds, defaultLimit) = defaults()
        val seconds = if (custom) interval.text.toString().toIntOrNull() ?: 0 else defaultSeconds
        val count = if (custom) limit.text.toString().toIntOrNull() ?: 0 else defaultLimit
        val repeat = BroadcastRepeat.restore(intArrayOf(mode.ordinal, seconds, count, if (extra.isChecked) 1 else 0))
        if (mode != BroadcastRepeat.Mode.OFF && repeat.mode == BroadcastRepeat.Mode.OFF) {
            (if (seconds <= 0) interval else limit).error = context.getString(
                if (mode == BroadcastRepeat.Mode.TEMP && count > 0) R.string.map_object_duration_invalid
                else R.string.msg_repeat_values_invalid)
            return@setOnClickListener
        }
        val timing = when {
            repeat.extraSend -> "extra"
            custom -> "custom"
            else -> "default"
        }
        prefs.prefs.edit().apply {
            putString(repeatChoiceKey(kind), "${mode.name},$timing")
            if (custom) putString(customTimingKey(kind, mode), "$seconds,$count")
        }.apply()
        onSaved(repeat, custom)
        dialog.dismiss()
    }
}
