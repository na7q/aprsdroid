package org.aprsdroid.app

import android.app.Activity
import android.app.AlertDialog
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.ServiceConnection
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import android.os.Handler
import android.os.SystemClock
import android.text.InputType
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.view.ViewGroup
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.EditText
import android.widget.GridView
import android.widget.LinearLayout
import android.widget.RadioButton
import android.widget.RadioGroup
import android.widget.TextView
import android.widget.Toast
import net.ab0oo.aprs.parser.ObjectPacket
import net.ab0oo.aprs.parser.Parser
import org.aprsdroid.app.settings.R

open class MapObjectActivity : Activity(), LoadingIndicator {
    protected open val floatingComposer = false
    private val ui by lazy { ActivityUi(this, this) }
    private val name by lazy { findViewById<EditText>(R.id.object_name) }
    private var latitude = Double.NaN
    private var longitude = Double.NaN
    private val editing by lazy { intent.getStringExtra(EXTRA_EDIT)?.let(savedObjects::read) }
    private val comment by lazy { findViewById<EditText>(R.id.object_comment) }
    private val preview by lazy { findViewById<SymbolView>(R.id.object_symbol) }
    private val savedObjects by lazy { PublishedObjects(this) }
    private val showSaved get() = intent.getBooleanExtra(EXTRA_SHOW_SAVED, false)
    private var symbol = AprsObjectReport.DEFAULT_SYMBOL
    private var draftRepeat = RepeatSelection(RepeatMode.OFF)
    private var publisher: AprsService.ObjectPublisher? = null
    private var bound = false
    private val objectsList by lazy { findViewById<SwipeActionList>(R.id.my_objects_list) }
    private val statusHandler = Handler(android.os.Looper.getMainLooper())
    private val refreshStatus = object : Runnable {
        override fun run() {
            refreshObjectRows()
            statusHandler.postDelayed(this, 15_000L)
        }
    }
    private val trackingStatus = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (!AprsService.running) releasePublisher()
            else if (AprsService.hubStatus.tracking && publisher == null) bindPublisher()
            refreshObjectRows()
        }
    }
    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, service: IBinder) {
            publisher = service as? AprsService.ObjectPublisher
            refreshObjectRows()
        }
        override fun onServiceDisconnected(name: ComponentName) {
            publisher = null
            refreshObjectRows()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (showSaved) {
            showSavedObjects()
            return
        }
        if (floatingComposer) {
            setContentView(R.layout.map_object)
            findViewById<View>(R.id.object_composer).background = null
            findViewById<View>(R.id.object_cancel).apply {
                visibility = View.VISIBLE
                setOnClickListener { finish() }
            }
        } else {
            SectionNavigation.setContent(this, R.layout.map_object, R.id.map, ui, detail = true)
        }
        val entry = editing
        val original = entry?.let {
            runCatching { Parser.parse("${it.owner}>APDR20:${it.report}").aprsInformation as? ObjectPacket }
                .getOrNull()
        }
        latitude = savedInstanceState?.getDouble(EXTRA_LAT)
            ?: original?.position?.latitude ?: intent.getDoubleExtra(EXTRA_LAT, Double.NaN)
        longitude = savedInstanceState?.getDouble(EXTRA_LON)
            ?: original?.position?.longitude ?: intent.getDoubleExtra(EXTRA_LON, Double.NaN)
        val originalSymbol = original?.position?.let { "${it.symbolTable}${it.symbolCode}" }
        symbol = savedInstanceState?.getString(SYMBOL) ?: originalSymbol ?: AprsObjectReport.DEFAULT_SYMBOL
        if (entry != null) {
            findViewById<TextView>(R.id.object_title).setText(R.string.map_object_edit)
            findViewById<TextView>(R.id.object_publish).setText(R.string.map_object_save_changes)
            name.setText(entry.name)
            name.isEnabled = false
            if (savedInstanceState == null) comment.setText(original?.comment.orEmpty())
            findViewById<View>(R.id.object_move).apply {
                visibility = View.VISIBLE
                setOnClickListener { chooseNewLocation() }
            }
        }
        if (entry == null) {
            savedInstanceState?.getIntArray(DRAFT_REPEAT)?.let {
                draftRepeat = RepeatSelection(RepeatMode.values()[it[0]], it[1], it[2], it[3] != 0)
            }
            findViewById<TextView>(R.id.object_repeat).apply {
                visibility = View.VISIBLE
                setOnClickListener { showRepeatSettings(null) }
            }
            renderDraftRepeat()
        }
        renderLocation()
        preview.setSymbol(symbol)
        findViewById<View>(R.id.object_choose_symbol).setOnClickListener { chooseSymbol() }
        findViewById<View>(R.id.object_publish).setOnClickListener { publish() }
    }

    @Suppress("DEPRECATION")
    override fun onStart() {
        super.onStart()
        val filter = IntentFilter(AprsService.HUB_STATUS_CHANGED)
        if (Build.VERSION.SDK_INT >= 33) registerReceiver(trackingStatus, filter, Context.RECEIVER_NOT_EXPORTED)
        else registerReceiver(trackingStatus, filter)
        bindPublisher()
    }

    override fun onResume() {
        super.onResume()
        if (showSaved) refreshStatus.run()
    }

    override fun onPause() {
        statusHandler.removeCallbacks(refreshStatus)
        if (showSaved) objectsList.resetSwipe()
        super.onPause()
    }

    private fun bindPublisher() {
        if (bound) unbindService(connection)
        bound = bindService(AprsService.intent(this, AprsService.OBJECT_PUBLISH_BIND), connection, 0)
    }

    private fun releasePublisher() {
        if (bound) unbindService(connection)
        bound = false
        publisher = null
    }

    override fun onStop() {
        unregisterReceiver(trackingStatus)
        releasePublisher()
        super.onStop()
    }

    override fun onSaveInstanceState(state: Bundle) {
        super.onSaveInstanceState(state)
        state.putString(SYMBOL, symbol)
        state.putIntArray(DRAFT_REPEAT, intArrayOf(draftRepeat.mode.ordinal, draftRepeat.interval,
            draftRepeat.limit, if (draftRepeat.customDecay) 1 else 0))
        state.putDouble(EXTRA_LAT, latitude)
        state.putDouble(EXTRA_LON, longitude)
    }

    override fun onCreateOptionsMenu(menu: Menu): Boolean {
        TrackingToolbar.addTrackingAction(this, menu, ui)
        return true
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, results: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, results)
        ui.permissionResult(requestCode, permissions, results)
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean {
        if (item.itemId != android.R.id.home) return super.onOptionsItemSelected(item)
        finish()
        return true
    }

    override fun onStartLoading() = Unit
    override fun onStopLoading() = Unit

    private fun renderLocation() {
        findViewById<TextView>(R.id.object_location).text =
            getString(R.string.map_object_selected_location, latitude, longitude)
    }

    private fun chooseNewLocation() {
        val map = MapModes.defaultMapMode(this, ui.prefs).intent(this)
            .putExtra(PICK_OBJECT_LOCATION, true).putExtra(EXTRA_LAT, latitude).putExtra(EXTRA_LON, longitude)
        startActivityForResult(map, REQUEST_OBJECT_LOCATION)
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQUEST_OBJECT_LOCATION && resultCode == RESULT_OK && data != null) {
            latitude = data.getDoubleExtra(EXTRA_LAT, latitude)
            longitude = data.getDoubleExtra(EXTRA_LON, longitude)
            renderLocation()
        }
    }

    private fun showSavedObjects() {
        SectionNavigation.setContent(this, R.layout.my_map_objects, R.id.map, ui, detail = true)
        savedObjects.importPreviousReports()
        val entries = savedObjects.list().toMutableList()
        objectsList.apply {
            emptyView = findViewById(R.id.my_objects_empty)
            adapter = object : ArrayAdapter<PublishedObject>(this@MapObjectActivity, R.layout.my_object_row, entries) {
                override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
                    val row = convertView ?: layoutInflater.inflate(R.layout.my_object_row, parent, false)
                    val entry = requireNotNull(getItem(position))
                    row.findViewById<TextView>(R.id.my_object_name).text = entry.name
                    row.findViewById<TextView>(R.id.my_object_owner).text = entry.owner
                    bindObjectStatus(row, entry)
                    row.findViewById<View>(R.id.conversation_delete).setOnClickListener {
                        objectsList.closeSwipe()
                        confirmDeleteObject(entry)
                    }
                    objectsList.bindSwipeRow(row, getItemId(position))
                    return row
                }
            }
            setOnItemClickListener { list, _, index, _ ->
                objectsList.closeSwipe()
                val row = list.getItemAtPosition(index) as PublishedObject
                savedObjects.read(row.key)?.let(::showObjectActions)
            }
        }
    }

    private fun refreshObjectRows() {
        if (!showSaved) return
        for (index in 0 until objectsList.childCount) {
            val entry = objectsList.getItemAtPosition(objectsList.firstVisiblePosition + index) as? PublishedObject
            if (entry != null) bindObjectStatus(objectsList.getChildAt(index), entry)
        }
    }

    private data class RepeatDisplay(val status: Int, val detail: String)

    private fun repeatDisplay(entry: PublishedObject): RepeatDisplay {
        val status = publisher?.repeatStatus(entry)
        val interval = status?.intervalMinutes ?: savedObjects.permanentInterval(entry)
        if (interval == 0 && status?.decay == null) return RepeatDisplay(R.string.map_object_repeat_off, getString(R.string.map_object_manual_only))
        val temporary = status?.endsAt != null
        val cadence = resources.getQuantityString(R.plurals.map_object_minutes, interval, interval)
        val mode = getString(if (temporary) R.string.map_object_mode_temporary else R.string.map_object_mode_fixed)
        val lines = mutableListOf(status?.decay?.let {
            resources.getQuantityString(R.plurals.map_object_decay_remaining, it.remaining, it.remaining)
        } ?: getString(R.string.map_object_mode_cadence, mode, cadence))
        val now = SystemClock.elapsedRealtime()
        if (status?.ready == true) status.nextAt?.let { lines += getString(R.string.map_object_next_send, clockTime(it, now)) }
        else if (!entry.owner.equals(ui.prefs.getCallSsid(), ignoreCase = true)) {
            lines += getString(R.string.map_object_owner_required, entry.owner)
        } else lines += getString(R.string.map_object_waiting_to_repeat)
        status?.endsAt?.let { lines += getString(R.string.map_object_ends_at, clockTime(it, now)) }
        return RepeatDisplay(if (status?.ready == true) R.string.map_object_repeat_active else R.string.map_object_repeat_paused,
            lines.joinToString(" · "))
    }

    private fun clockTime(elapsed: Long, now: Long): String =
        android.text.format.DateFormat.getTimeFormat(this).format(java.util.Date(System.currentTimeMillis() + elapsed - now))

    private fun bindObjectStatus(row: View, entry: PublishedObject) {
        val display = repeatDisplay(entry)
        row.findViewById<TextView>(R.id.my_object_status).apply {
            setText(display.status)
            setTextColor(when (display.status) {
                R.string.map_object_repeat_active -> 0xFF85E1AC.toInt()
                R.string.map_object_repeat_paused -> 0xFFFFCF83.toInt()
                else -> 0xFFB4BECF.toInt()
            })
        }
        row.findViewById<TextView>(R.id.my_object_detail).text = display.detail
    }

    private fun showObjectActions(entry: PublishedObject) {
        val actions = listOf(R.string.map_object_repeat_settings, R.string.map_object_edit,
            R.string.map_object_resend, R.string.map_object_delete)
        AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
            .setTitle(getString(R.string.map_object_saved_row, entry.name, entry.owner))
            .setItems(actions.map(::getString).toTypedArray()) { _, chosen ->
                when (actions[chosen]) {
                    R.string.map_object_repeat_settings -> showRepeatSettings(entry)
                    R.string.map_object_delete -> confirmDeleteObject(entry)
                    R.string.map_object_edit -> startActivity(Intent(this, MapObjectActivity::class.java)
                        .putExtra(EXTRA_EDIT, entry.key))
                    R.string.map_object_resend -> {
                        if (!checkObjectOwner(entry)) return@setItems
                        notifyResult(publisher?.resend(entry) == true, R.string.map_object_submitted)
                    }
                }
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun confirmDeleteObject(entry: PublishedObject) {
        AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
            .setTitle(R.string.map_object_delete)
            .setMessage(getString(R.string.map_object_delete_confirm, entry.name))
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(R.string.msg_delete) { _, _ ->
                val service = publisher
                if (service != null) service.delete(entry) else savedObjects.delete(entry)
                objectsList.resetSwipe()
                @Suppress("UNCHECKED_CAST")
                val adapter = objectsList.adapter as ArrayAdapter<PublishedObject>
                val row = (0 until adapter.count).mapNotNull(adapter::getItem).firstOrNull { it.key == entry.key }
                row?.let(adapter::remove)
            }.show()
    }

    private fun checkObjectOwner(entry: PublishedObject): Boolean {
        if (entry.owner.equals(ui.prefs.getCallSsid(), ignoreCase = true)) return true
        Toast.makeText(this, getString(R.string.map_object_owner_required, entry.owner), Toast.LENGTH_LONG).show()
        return false
    }

    private fun repeatForm() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        val inset = (24 * resources.displayMetrics.density).toInt()
        setPadding(inset, inset / 2, inset, 0)
    }

    private fun addRepeatTime(form: LinearLayout, label: Int, presets: List<Int>,
                              initial: Int): () -> Int {
        var minutes = initial
        val choice = Button(this).apply {
            id = View.generateViewId()
            setBackgroundResource(R.drawable.section_feed_action_background)
            setTextColor(0xFFD3E4F8.toInt())
            isAllCaps = false
            minHeight = (48 * resources.displayMetrics.density).toInt()
        }
        fun update(value: Int) {
            minutes = value
            choice.text = resources.getQuantityString(R.plurals.map_object_minutes, value, value)
        }
        form.addView(TextView(this).apply {
            setText(label)
            labelFor = choice.id
        })
        form.addView(choice, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { bottomMargin = (12 * resources.displayMetrics.density).toInt() })

        update(initial)
        choice.setOnClickListener {
            val items = presets.map { resources.getQuantityString(R.plurals.map_object_minutes, it, it) } +
                getString(R.string.map_object_custom_time)
            AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
                .setTitle(label)
                .setItems(items.toTypedArray()) { _, index ->
                    val preset = presets.getOrNull(index)
                    if (preset != null) update(preset)
                    else enterCustomTime(minutes, ::update)
                }
                .setNegativeButton(android.R.string.cancel, null)
                .show()
        }
        return { minutes }
    }

    private fun enterCustomTime(current: Int, onSelected: (Int) -> Unit) {
        val form = repeatForm()
        val minutes = EditText(this).apply {
            inputType = InputType.TYPE_CLASS_NUMBER
            isSingleLine = true
            setBackgroundResource(R.drawable.message_search_background)
            val inset = (14 * resources.displayMetrics.density).toInt()
            setPaddingRelative(inset, paddingTop, inset, paddingBottom)
            minHeight = (48 * resources.displayMetrics.density).toInt()
            setHint(R.string.map_object_custom_minutes)
            setText(current.toString())
            setSelectAllOnFocus(true)
        }
        form.addView(minutes, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        val dialog = AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
            .setTitle(R.string.map_object_custom_time)
            .setView(form)
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(android.R.string.ok, null)
            .create()
        minutes.requestFocus()
        dialog.window?.setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE)
        dialog.show()
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
            val value = minutes.text.toString().toIntOrNull()
            if (value == null || value < 1) {
                minutes.error = getString(R.string.map_object_custom_time_invalid)
            } else {
                onSelected(value)
                dialog.dismiss()
            }
        }
    }

    private enum class RepeatMode(val label: Int, val help: Int) {
        OFF(R.string.map_object_repeat_off, R.string.map_object_manual_only),
        FIXED(R.string.map_object_mode_fixed, R.string.map_object_fixed_help),
        TEMPORARY(R.string.map_object_mode_temporary, R.string.map_object_repeat_help),
        DECAY(R.string.map_object_mode_decay, R.string.map_object_decay_help)
    }

    private data class RepeatSelection(val mode: RepeatMode, val interval: Int = 0, val limit: Int = 0,
                                       val customDecay: Boolean = false)

    private fun renderDraftRepeat() {
        findViewById<TextView>(R.id.object_repeat).text =
            getString(R.string.map_object_composer_repeat, getString(draftRepeat.mode.label))
    }

    private fun showRepeatSettings(entry: PublishedObject?) {
        val status = entry?.let { publisher?.repeatStatus(it) }
        val savedInterval = entry?.let(savedObjects::permanentInterval) ?: 0
        val draft = draftRepeat.takeIf { entry == null }
        val initialMode = when {
            draft != null -> draft.mode
            status?.decay != null -> RepeatMode.DECAY
            status?.endsAt != null -> RepeatMode.TEMPORARY
            savedInterval > 0 -> RepeatMode.FIXED
            else -> RepeatMode.OFF
        }
        var mode = initialMode
        val form = repeatForm()
        val modeRow = RadioGroup(this).apply { orientation = RadioGroup.HORIZONTAL }
        form.addView(modeRow)
        val options = RepeatMode.values().toList().associateWith { option ->
            RadioButton(this).apply {
                id = View.generateViewId()
                setText(option.label)
                isAllCaps = false
                setButtonDrawable(null as android.graphics.drawable.Drawable?)
                setBackgroundResource(R.drawable.message_filter_background)
                setTextColor(0xFFD3E4F8.toInt())
                gravity = android.view.Gravity.CENTER
                minHeight = (48 * resources.displayMetrics.density).toInt()
                val padding = (4 * resources.displayMetrics.density).toInt()
                setPadding(padding, padding, padding, padding)
                modeRow.addView(this, RadioGroup.LayoutParams(0, RadioGroup.LayoutParams.WRAP_CONTENT, 1f)
                    .apply { if (option != RepeatMode.DECAY) marginEnd = padding })
            }
        }
        val help = TextView(this).apply {
            val inset = (12 * resources.displayMetrics.density).toInt()
            setPadding(0, inset, 0, inset)
            setTextColor(0xFFB4BECF.toInt())
        }
        form.addView(help)
        val intervalForm = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        val durationForm = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        form.addView(intervalForm)
        form.addView(durationForm)
        val initialInterval = draft?.takeIf { it.mode == RepeatMode.FIXED || it.mode == RepeatMode.TEMPORARY }?.interval
            ?: status?.intervalMinutes?.takeIf { it > 0 } ?: savedInterval.takeIf { it > 0 } ?: 10
        val initialDuration = draft?.takeIf { it.mode == RepeatMode.TEMPORARY }?.limit ?: status?.durationMinutes ?: 60
        val interval = addRepeatTime(intervalForm, R.string.map_object_repeat_interval,
            listOf(1, 5, 10, 15, 30, 60, 120), initialInterval)
        val duration = addRepeatTime(durationForm, R.string.map_object_repeat_duration, listOf(30, 60, 120), initialDuration)
        val decayForm = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        form.addView(decayForm)
        val defaultSeconds = ui.prefs.getStringInt("p.retry", 30)
        val defaultRepeats = ui.prefs.getStringInt("p.messaging", 7)
        decayForm.addView(TextView(this).apply {
            text = getString(R.string.map_object_decay_defaults, defaultSeconds, defaultRepeats)
        })
        val custom = android.widget.CheckBox(this).apply {
            setText(R.string.map_object_decay_custom)
            isChecked = draft?.customDecay ?: (status?.decay?.let { it.intervalSeconds != defaultSeconds || it.repeats != defaultRepeats } == true)
        }
        decayForm.addView(custom)
        val customFields = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        decayForm.addView(customFields)
        fun decayInput(label: Int, initial: Int): EditText {
            val field = EditText(this).apply {
                id = View.generateViewId()
                inputType = InputType.TYPE_CLASS_NUMBER
                isSingleLine = true
                setBackgroundResource(R.drawable.message_search_background)
                val inset = (14 * resources.displayMetrics.density).toInt()
                setPaddingRelative(inset, paddingTop, inset, paddingBottom)
                minHeight = (48 * resources.displayMetrics.density).toInt()
                setText(initial.toString())
            }
            customFields.addView(TextView(this).apply {
                setText(label)
                labelFor = field.id
            })
            customFields.addView(field, LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
            return field
        }
        val customDraft = draft?.takeIf { it.mode == RepeatMode.DECAY && it.customDecay }
        val decaySeconds = decayInput(R.string.map_object_decay_interval,
            customDraft?.interval ?: status?.decay?.intervalSeconds ?: defaultSeconds)
        val decayRepeats = decayInput(R.string.map_object_decay_count,
            customDraft?.limit ?: status?.decay?.repeats ?: defaultRepeats)
        customFields.visibility = if (custom.isChecked) View.VISIBLE else View.GONE
        custom.setOnCheckedChangeListener { _, checked -> customFields.visibility = if (checked) View.VISIBLE else View.GONE }

        fun render() {
            for ((option, control) in options) control.isSelected = option == mode
            help.setText(mode.help)
            intervalForm.visibility = if (mode == RepeatMode.FIXED || mode == RepeatMode.TEMPORARY)
                View.VISIBLE else View.GONE
            decayForm.visibility = if (mode == RepeatMode.DECAY) View.VISIBLE else View.GONE
            durationForm.visibility = if (mode == RepeatMode.TEMPORARY) View.VISIBLE else View.GONE
        }
        modeRow.check(options.getValue(initialMode).id)
        render()
        modeRow.setOnCheckedChangeListener { _, id ->
            mode = options.entries.firstOrNull { it.value.id == id }?.key ?: return@setOnCheckedChangeListener
            render()
        }

        val scroll = android.widget.ScrollView(this).apply { addView(form) }
        val dialog = AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
            .setTitle(R.string.map_object_repeat_settings)
            .setView(scroll)
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(R.string.map_object_save_changes, null)
            .show()
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
            if (entry != null && mode != RepeatMode.OFF && !checkObjectOwner(entry)) return@setOnClickListener
            val minutes = interval()
            val total = duration()
            val selection = when (mode) {
                RepeatMode.OFF -> RepeatSelection(mode)
                RepeatMode.FIXED -> RepeatSelection(mode, minutes)
                RepeatMode.TEMPORARY -> {
                    if (total <= minutes) {
                        Toast.makeText(this, R.string.map_object_duration_invalid, Toast.LENGTH_LONG).show()
                        return@setOnClickListener
                    }
                    RepeatSelection(mode, minutes, total)
                }
                RepeatMode.DECAY -> {
                    val seconds = if (custom.isChecked) decaySeconds.text.toString().toIntOrNull() else defaultSeconds
                    val count = if (custom.isChecked) decayRepeats.text.toString().toIntOrNull() else defaultRepeats
                    if (seconds == null || seconds <= 0 || count == null || count <= 0) {
                        Toast.makeText(this, R.string.map_object_decay_invalid, Toast.LENGTH_LONG).show()
                        return@setOnClickListener
                    }
                    RepeatSelection(mode, seconds, count, custom.isChecked)
                }
            }
            if (entry == null) {
                draftRepeat = selection
                renderDraftRepeat()
            } else {
                val service = publisher
                val applied = when (mode) {
                    RepeatMode.OFF -> {
                        if (service != null) service.stopRepeat(entry) else savedObjects.setPermanentInterval(entry, 0)
                        true
                    }
                    RepeatMode.FIXED -> {
                        if (mode != initialMode || minutes != initialInterval) {
                            if (service != null) service.setPermanentRepeat(entry, minutes)
                            else savedObjects.setPermanentInterval(entry, minutes)
                        }
                        true
                    }
                    RepeatMode.TEMPORARY -> {
                        val unchanged = mode == initialMode && minutes == initialInterval && total == initialDuration &&
                            service?.repeatStatus(entry)?.endsAt != null
                        unchanged || service?.startRepeat(entry, minutes, total) == true
                    }
                    RepeatMode.DECAY -> {
                        val unchanged = service?.repeatStatus(entry)?.decay?.let {
                            it.intervalSeconds == selection.interval && it.repeats == selection.limit
                        } == true
                        unchanged || service?.startDecay(entry, selection.interval, selection.limit) == true
                    }
                }
                if (!applied) {
                    Toast.makeText(this, R.string.map_object_connection_needed, Toast.LENGTH_LONG).show()
                    return@setOnClickListener
                }
            }
            refreshObjectRows()
            dialog.dismiss()
        }
    }

    private fun notifyResult(success: Boolean, successText: Int) {
        Toast.makeText(this, if (success) successText else R.string.map_object_connection_needed,
            if (success) Toast.LENGTH_SHORT else Toast.LENGTH_LONG).show()
    }

    private fun chooseSymbol() {
        val choices = PrefSymbolAct.SymbolAdapter(this)
        val grid = GridView(this).apply {
            numColumns = GridView.AUTO_FIT
            columnWidth = (48 * resources.displayMetrics.density).toInt()
            adapter = choices
        }
        val dialog = AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
            .setTitle(R.string.map_object_choose_symbol)
            .setView(grid)
            .setNegativeButton(android.R.string.cancel, null)
            .create()
        grid.setOnItemClickListener { _, _, index, _ ->
            symbol = choices.getItem(index)
            preview.setSymbol(symbol)
            dialog.dismiss()
        }
        dialog.show()
    }

    private fun publish() {
        val objectName = name.text.toString().trim()
        val objectComment = comment.text.toString().trim()
        val lat = latitude
        val lon = longitude
        if (!AprsObjectReport.validName(objectName)) {
            name.error = getString(R.string.map_object_name_invalid)
            return
        }
        if (lat !in -90.0..90.0 || lon !in -180.0..180.0) {
            Toast.makeText(this, R.string.map_object_location_invalid, Toast.LENGTH_SHORT).show()
            return
        }
        if (!AprsObjectReport.validComment(objectComment)) {
            comment.error = getString(R.string.map_object_comment_invalid)
            return
        }
        val entry = editing
        if (entry != null) {
            val report = AprsObjectReport.encode(entry.name, lat, lon, symbol, objectComment, System.currentTimeMillis())
            savedObjects.save(entry.copy(report = report))
            Toast.makeText(this, R.string.map_object_changes_saved, Toast.LENGTH_SHORT).show()
            finish()
            return
        }
        val service = publisher
        val published = service?.publish(objectName, lat, lon, symbol, objectComment)
        if (published == null) {
            Toast.makeText(this, R.string.map_object_connection_needed, Toast.LENGTH_LONG).show()
            return
        }
        when (draftRepeat.mode) {
            RepeatMode.OFF -> service.stopRepeat(published)
            RepeatMode.FIXED -> service.setPermanentRepeat(published, draftRepeat.interval)
            RepeatMode.TEMPORARY -> service.startRepeat(published, draftRepeat.interval, draftRepeat.limit)
            RepeatMode.DECAY -> service.startDecay(published, draftRepeat.interval, draftRepeat.limit)
        }
        Toast.makeText(this, R.string.map_object_submitted, Toast.LENGTH_SHORT).show()
        finish()
    }

    internal companion object {
        const val EXTRA_LAT = "object.latitude"
        const val EXTRA_LON = "object.longitude"
        const val PICK_OBJECT_LOCATION = "object.pick_location"
        private const val REQUEST_OBJECT_LOCATION = 410
        private const val EXTRA_EDIT = "object.edit"
        private const val SYMBOL = "object.symbol"
        private const val DRAFT_REPEAT = "object.repeat"
        private const val EXTRA_SHOW_SAVED = "object.show_saved"

        fun openSaved(context: Context) {
            context.startActivity(Intent(context, MapObjectActivity::class.java).putExtra(EXTRA_SHOW_SAVED, true))
        }

        fun open(context: Context, lat: Double, lon: Double) {
            context.startActivity(Intent(context, FloatingMapObjectActivity::class.java)
                .putExtra(EXTRA_LAT, lat).putExtra(EXTRA_LON, lon))
        }
    }
}

class FloatingMapObjectActivity : MapObjectActivity() {
    override val floatingComposer = true
}
