package org.aprsdroid.app

import android.app.Activity
import android.content.ActivityNotFoundException
import android.app.AlertDialog
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.ServiceConnection
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.text.InputFilter
import android.text.InputType
import android.text.format.DateFormat
import android.view.Gravity
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.view.inputmethod.EditorInfo
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import org.aprsdroid.app.settings.R
import java.io.File
import java.io.IOException
import java.util.Date

class OtaActivity : Activity(), LoadingIndicator {
    private enum class Tab { LIVE, CONSOLE, LOG }

    private val ui by lazy { ActivityUi(this, this) }
    private val prefs get() = ui.prefs
    private val controller by lazy { OtaController.get(this) }
    private val handler = Handler(Looper.getMainLooper())
    private lateinit var status: TextView
    private lateinit var content: LinearLayout
    private lateinit var command: EditText
    private var keyboardOpen = false
    private var announced = 0L
    private var lastToast: Toast? = null
    private var tab = Tab.LIVE
    private var sender: AprsService.OtaSender? = null
    private var bound = false

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, binder: IBinder) {
            sender = binder as? AprsService.OtaSender
            render()
        }

        override fun onServiceDisconnected(name: ComponentName) {
            sender = null
        }
    }

    private val changes = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            announce()
            render()
        }
    }

    private val tick = object : Runnable {
        override fun run() {
            render()
            refreshOps()
            handler.postDelayed(this, 30_000L)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        tab = Tab.values()[savedInstanceState?.getInt(TAB) ?: 0]
        // The same toolbar and bottom navigation as the other 2.0 screens.
        SectionNavigation.setContent(this, R.layout.ota, R.id.hub, ui, detail = true)
        status = findViewById(R.id.ota_status)
        content = findViewById(R.id.ota_content)
        command = findViewById(R.id.ota_command_input)
        val root = findViewById<View>(R.id.ota_root)
        root.viewTreeObserver.addOnGlobalLayoutListener {
            val open = ViewCompat.getRootWindowInsets(root)?.isVisible(WindowInsetsCompat.Type.ime()) == true
            if (open != keyboardOpen) {
                keyboardOpen = open
                root.post { render() }
            }
        }
        findViewById<View>(R.id.ota_cq).isSelected = true
        findViewById<View>(R.id.ota_host).isSelected = true
        findViewById<View>(R.id.ota_banner_beacon).isSelected = true

        action(R.id.ota_cq) { send("CQ!") }
        action(R.id.ota_ping) { send("PING") }
        action(R.id.ota_chasers) { send("CHASERS!") }
        action(R.id.ota_stay) { send("STAY") }
        message(R.id.ota_host, R.string.ota_host, "HOST ")
        message(R.id.ota_done_op, R.string.ota_done, "DONE ")
        message(R.id.ota_blast, R.string.ota_command, "BLAST ")
        listOf(R.id.ota_send_beacon, R.id.ota_hosting_beacon, R.id.ota_banner_beacon)
            .forEach { action(it) { beacon() } }
        action(R.id.ota_quick_ping) { send("PING") }
        action(R.id.ota_quick_cq) { send("CQ!") }
        action(R.id.ota_quick_time) { send("TIME!") }
        message(R.id.ota_quick_plan, R.string.ota_command, "PLAN ")
        message(R.id.ota_quick_blast, R.string.ota_command, "BLAST ")
        action(R.id.ota_command_send) { sendTyped() }
        action(R.id.ota_command_templates) { ask(R.string.ota_templates, command.text.toString(), "") }
        command.setOnEditorActionListener { _, id, _ ->
            if (id == EditorInfo.IME_ACTION_SEND) sendTyped()
            id == EditorInfo.IME_ACTION_SEND
        }
        action(R.id.ota_live) { show(Tab.LIVE) }
        action(R.id.ota_console) { show(Tab.CONSOLE) }
        action(R.id.ota_log) { show(Tab.LOG) }
        action(R.id.ota_handbook) { browse("https://aprsota.org/handbook") }
        action(R.id.ota_open_settings) { startActivity(Intent(this, OtaPrefs::class.java)) }
    }

    private fun browse(url: String) {
        try {
            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
        } catch (error: ActivityNotFoundException) {
            toast(url)
        }
    }

    /** Sends the console's command line; the text stays if it could not be sent. */
    private fun sendTyped() {
        val text = command.text.toString().trim()
        if (text.isNotEmpty() && send(text)) command.setText("")
    }

    private fun action(id: Int, run: () -> Unit) = findViewById<View>(id).setOnClickListener { run() }

    /** A button for a command with a message; holding it always opens the dialog. */
    private fun message(id: Int, title: Int, prefix: String) {
        action(id) { prompt(title, prefix) }
        findViewById<View>(id).setOnLongClickListener {
            ask(title, "", prefix)
            true
        }
    }

    override fun onStartLoading() = Unit
    override fun onStopLoading() = Unit

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, results: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, results)
        ui.permissionResult(requestCode, permissions, results)
    }

    override fun onStart() {
        super.onStart()
        announced = controller.store.feed(1).firstOrNull()?.time ?: 0L
        registerAppReceiver(changes, IntentFilter(OtaController.CHANGED))
        bound = bindService(AprsService.intent(this, AprsService.OTA_BIND), connection, 0)
        tick.run()
    }

    override fun onStop() {
        handler.removeCallbacks(tick)
        unregisterReceiver(changes)
        if (bound) unbindService(connection)
        bound = false
        sender = null
        super.onStop()
    }

    override fun onSaveInstanceState(state: Bundle) {
        super.onSaveInstanceState(state)
        state.putInt(TAB, tab.ordinal)
    }

    override fun onCreateOptionsMenu(menu: Menu): Boolean {
        TrackingToolbar.addTrackingAction(this, menu, ui)
        return true
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean {
        if (item.itemId != android.R.id.home) return super.onOptionsItemSelected(item)
        finish()
        return true
    }

    // The API allows one poll a minute; refresh() enforces that.
    private fun refreshOps() {
        if (tab == Tab.LIVE) OtaApi.refresh(this) { error -> if (error != null) toast(error) }
    }

    private fun show(next: Tab) {
        tab = next
        render()
    }

    // One at a time, so the newest result is not stuck behind older ones.
    private fun toast(message: String) {
        lastToast?.cancel()
        lastToast = Toast.makeText(this, message, Toast.LENGTH_LONG).also { it.show() }
    }

    /** Shows what has just come in; the console already lists it. */
    private fun announce() {
        val fresh = controller.store.feed(10).filter { !it.outgoing && it.time > announced }
        val newest = fresh.firstOrNull() ?: return
        announced = newest.time
        if (tab != Tab.CONSOLE) toast(newest.text.removePrefix("* "))
    }

    private fun send(text: String): Boolean {
        val service = sender
        val error = if (service == null || !AprsService.running) getString(R.string.ota_error_tracking)
            else service.send(text)
        toast(error ?: getString(R.string.ota_sent, text.trim()))
        return error == null
    }

    private fun beacon() {
        val service = sender
        val error = if (service == null || !AprsService.running) getString(R.string.ota_error_tracking)
            else service.beacon()
        // Success is logged by the service, which announce() shows.
        if (error != null) toast(error)
    }

    /** Asks for the free text of a command, starting from [initial]. */
    private fun ask(title: Int, initial: String, prefix: String) {
        val input = EditText(this).apply {
            inputType = InputType.TYPE_CLASS_TEXT
            setSingleLine(true)
            filters = arrayOf(InputFilter.LengthFilter((OtaProtocol.MAX_TEXT - prefix.length).coerceAtLeast(0)))
            setText(initial)
        }
        AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
            .setTitle(title)
            .setMessage(prefix.ifEmpty { getString(R.string.ota_command_hint) })
            .setView(withTemplates(input, prefix.substringBefore(' ').ifEmpty { "COMMAND" }))
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(R.string.ota_send) { _, _ -> send(prefix + input.text) }
            .show()
    }

    /** A lone template is the default: it is sent without asking. */
    private fun prompt(title: Int, prefix: String, initial: String = "", choose: Boolean = false) {
        val only = OtaTemplates.list(templates(prefix.substringBefore(' '))).singleOrNull()
        if (!choose && only != null && OtaProtocol.isValidText(prefix + only)) send(prefix + only)
        else ask(title, initial, prefix)
    }

    private fun templates(kind: String) =
        controller.store.settings.getString(OtaStore.TEMPLATES + kind, "").orEmpty()

    /** The message field, a button to keep what is in it, and the saved messages to pick from. */
    private fun withTemplates(input: EditText, kind: String): View {
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(16), 0, dp(16), 0)
        }
        val list = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        fun store(value: String) =
            controller.store.settings.edit().putString(OtaStore.TEMPLATES + kind, value).apply()

        fun fill() {
            list.removeAllViews()
            val saved = OtaTemplates.list(templates(kind))
            if (saved.isEmpty()) {
                list.addView(TextView(this).apply {
                    setText(R.string.ota_templates_empty)
                    setTextColor(0xffaab6c6.toInt())
                    textSize = 13f
                })
            }
            saved.forEach { message ->
                val row = LinearLayout(this).apply { setBackgroundResource(R.drawable.ota_button_background) }
                row.addView(TextView(this).apply {
                    text = message
                    textSize = 14f
                    setTextColor(0xffe4eaf3.toInt())
                    gravity = Gravity.CENTER_VERTICAL
                    minHeight = dp(44)
                    setPadding(dp(12), dp(6), dp(8), dp(6))
                    setOnClickListener {
                        input.setText(message)
                        input.setSelection(input.text.length)
                    }
                }, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
                row.addView(TextView(this).apply {
                    text = "✕"
                    gravity = Gravity.CENTER
                    setTextColor(0xffffb7af.toInt())
                    contentDescription = getString(R.string.ota_template_delete)
                    setOnClickListener {
                        store(OtaTemplates.remove(templates(kind), message))
                        fill()
                    }
                }, LinearLayout.LayoutParams(dp(44), dp(44)))
                list.addView(row, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT).apply { topMargin = dp(6) })
            }
        }

        box.addView(input)
        val save = Button(this, null, 0, R.style.OtaAction).apply {
            setText(R.string.ota_save_template)
            setOnClickListener {
                val text = input.text.toString().trim()
                if (text.isEmpty()) toast(getString(R.string.ota_template_needs_text))
                else {
                    store(OtaTemplates.add(templates(kind), text))
                    fill()
                    // The console's template list has no button that sends on its own.
                    val lone = kind != "COMMAND" && OtaTemplates.list(templates(kind)).size == 1
                    toast(getString(if (lone) R.string.ota_template_default else R.string.ota_template_saved))
                }
            }
        }
        box.addView(save, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(40)).apply {
            topMargin = dp(4)
            bottomMargin = dp(6)
        })
        box.addView(list)
        fill()
        return ScrollView(this).apply { addView(box) }
    }

    /**
     * A lone template, or else a saved default message, sends at once; with several
     * templates, or when the button was held ([choose]), ask.
     */
    private fun contact(verb: String, title: Int, station: String, key: String, choose: Boolean = false) {
        val saved = controller.store.settings.getString(key, "").orEmpty().trim()
        val prefix = "$verb $station "
        if (!choose && saved.isNotEmpty() && OtaProtocol.isValidText(prefix + saved) &&
            OtaTemplates.list(templates(verb)).isEmpty()) send(prefix + saved)
        else prompt(title, prefix, saved, choose)
    }

    private fun time(value: Long) = DateFormat.getTimeFormat(this).format(Date(value))

    private fun visible(id: Int, shown: Boolean) {
        findViewById<View>(id).visibility = if (shown) View.VISIBLE else View.GONE
    }

    private fun render() {
        val now = System.currentTimeMillis()
        val session = controller.session
        session.expire(now)

        findViewById<TextView>(R.id.ota_badge).text = when {
            session.hosting -> getString(R.string.ota_badge_on_air, ((session.hostUntil - now) / 60_000L).toInt())
            session.chasing.isNotEmpty() -> getString(R.string.ota_chasing_badge) + " " + session.chasing
            else -> getString(R.string.ota_standby)
        }
        val lines = mutableListOf<String>()
        if (!AprsService.running) lines.add(getString(R.string.ota_error_tracking))
        if (session.hosting) {
            lines.add(getString(R.string.ota_status_hosting, prefs.getCallSsid(), time(session.hostUntil)))
        }
        if (!AprsService.running) controller.waiting.clear()
        if (controller.waiting.isNotEmpty()) {
            lines.add(getString(R.string.ota_waiting_ack, controller.waiting.values.joinToString(", ")))
        }
        status.text = lines.joinToString("\n")
        // With the keyboard up, the console needs the room more than the header and buttons do.
        val compact = keyboardOpen && tab == Tab.CONSOLE
        visible(R.id.ota_header, !compact)
        visible(R.id.ota_status, lines.isNotEmpty() && !compact)

        visible(R.id.ota_banner, session.awaitingBeacon.isNotEmpty())
        if (session.awaitingBeacon.isNotEmpty()) {
            findViewById<TextView>(R.id.ota_banner_text).text =
                getString(R.string.ota_status_beacon, session.awaitingBeacon)
        }
        visible(R.id.ota_idle_actions, !session.hosting && !compact)
        visible(R.id.ota_hosting_actions, session.hosting && !compact)
        visible(R.id.ota_quick, tab == Tab.CONSOLE && !compact)
        visible(R.id.ota_compose, tab == Tab.CONSOLE)

        val ops = controller.ops.values.filter { it.expiresAt == null || it.expiresAt > now }
        val qsos = controller.store.qsos()
        findViewById<TextView>(R.id.ota_live).text = getString(R.string.ota_tab_live, ops.size)
        findViewById<TextView>(R.id.ota_log).text = getString(R.string.ota_tab_log, qsos.size)
        listOf(R.id.ota_live, R.id.ota_console, R.id.ota_log).forEachIndexed { index, id ->
            findViewById<View>(id).isSelected = index == tab.ordinal
        }

        content.removeAllViews()
        if (session.hosting && session.chasers.isNotEmpty() && !compact) renderChasers()
        when (tab) {
            Tab.LIVE -> renderLive(now, ops)
            Tab.CONSOLE -> renderConsole()
            Tab.LOG -> renderLog(qsos)
        }
    }

    private fun dp(value: Int) = (value * resources.displayMetrics.density).toInt()

    private fun heading(title: String) {
        val view = TextView(this, null, 0, R.style.StationInfoHeading)
        view.setPadding(dp(4), dp(4), 0, dp(6))
        view.text = title
        content.addView(view)
    }

    private class Action(val label: String, val primary: Boolean = false, val held: (() -> Unit)? = null,
                         val run: () -> Unit)

    private fun buttons(row: LinearLayout, actions: List<Action>) {
        actions.forEachIndexed { index, action ->
            val button = Button(this, null, 0, R.style.OtaAction).apply {
                text = action.label
                isSelected = action.primary
                setOnClickListener { action.run() }
                action.held?.let { held -> setOnLongClickListener { held(); true } }
            }
            row.addView(button, LinearLayout.LayoutParams(0, dp(40), 1f).apply {
                if (index > 0) marginStart = dp(6)
            })
        }
    }

    /** One card; empty parts are hidden. */
    private fun card(title: String = "", badge: String = "", time: String = "", detail: String = "",
                     body: String = "", actions: List<Action> = emptyList()) {
        val row = layoutInflater.inflate(R.layout.ota_row, content, false)
        fun fill(id: Int, value: String) = row.findViewById<TextView>(id).apply {
            text = value
            visibility = if (value.isEmpty()) View.GONE else View.VISIBLE
        }
        fill(R.id.ota_row_title, title)
        fill(R.id.ota_row_badge, badge)
        fill(R.id.ota_row_time, time)
        fill(R.id.ota_row_detail, detail)
        fill(R.id.ota_row_text, body)
        val bar = row.findViewById<LinearLayout>(R.id.ota_row_actions)
        if (actions.isEmpty()) bar.visibility = View.GONE else buttons(bar, actions)
        content.addView(row)
    }

    private fun renderChasers() {
        val chasers = controller.session.chasers
        heading(getString(R.string.ota_chasers) + " (${chasers.size})")
        chasers.forEach { call ->
            card(call, actions = listOf(Action("QSL", true,
                { contact("QSL", R.string.ota_qsl, call, OtaStore.QSL_MESSAGE, choose = true) }) {
                contact("QSL", R.string.ota_qsl, call, OtaStore.QSL_MESSAGE)
            }))
        }
    }

    private fun renderLive(now: Long, ops: List<OtaProtocol.Op>) {
        val session = controller.session
        // The idle button row already has CQ!; keep one within reach while hosting.
        if (session.hosting) {
            val row = LinearLayout(this)
            buttons(row, listOf(Action("CQ!") { send("CQ!") }))
            content.addView(row, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT).apply { bottomMargin = dp(8) })
        }
        if (ops.isEmpty()) card(body = getString(R.string.ota_no_ops))
        ops.sortedBy { session.hasWorked(it.station, now) }.forEach { op ->
            val worked = session.hasWorked(op.station, now)
            val badge = when {
                worked -> getString(R.string.ota_worked_badge)
                session.chasing == op.station -> getString(R.string.ota_chasing_badge)
                else -> ""
            }
            val detail = listOfNotNull(
                op.grid.ifEmpty { null },
                op.qsos?.let { getString(R.string.ota_qso_count, it) },
                op.points?.let { getString(R.string.ota_point_count, it) }
            ).joinToString("  ·  ")
            val left = op.expiresAt?.let { getString(R.string.ota_minutes_left, (it - now) / 60_000L) }.orEmpty()
            val chase = getString(if (worked) R.string.ota_chase_again else R.string.ota_chase)
            card(op.station, badge, left, detail, op.description, listOf(
                Action(chase, !worked,
                    { contact("CHASE", R.string.ota_chase, op.station, OtaStore.CHASE_MESSAGE, choose = true) }
                ) { contact("CHASE", R.string.ota_chase, op.station, OtaStore.CHASE_MESSAGE) },
                Action("Info") { send("INFO! ${op.station}") },
                Action("Web ↗") { browse("https://aprsota.org/" + OtaProtocol.baseCall(op.station)) }
            ))
        }
    }

    /** Chat bubbles, oldest first. */
    private fun renderConsole() {
        val feed = controller.store.feed(100).reversed()
        if (feed.isEmpty()) return card(body = getString(R.string.ota_console_empty))
        feed.forEach { entry ->
            val bubble = TextView(this).apply {
                text = entry.text + "\n" + time(entry.time)
                textSize = 14f
                setTextColor(0xffe4eaf3.toInt())
                setBackgroundResource(if (entry.outgoing) R.drawable.message_outgoing
                    else R.drawable.message_incoming)
                setPadding(dp(12), dp(8), dp(12), dp(8))
                maxWidth = resources.displayMetrics.widthPixels * 4 / 5
            }
            content.addView(bubble, LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT).apply {
                gravity = if (entry.outgoing) Gravity.END else Gravity.START
                bottomMargin = dp(6)
            })
        }
        val scroll = findViewById<ScrollView>(R.id.ota_scroll)
        scroll.post { scroll.scrollTo(0, content.height) }
    }

    private fun stats(qsos: List<OtaLogbook.Qso>) {
        val today = DateFormat.format("yyyyMMdd", Date()).toString()
        val row = LinearLayout(this)
        listOf(
            R.string.ota_stat_total to qsos.size,
            R.string.ota_stat_chased to qsos.count { !it.hosted },
            R.string.ota_stat_hosted to qsos.count { it.hosted },
            R.string.ota_stat_stations to qsos.map { OtaProtocol.baseCall(it.station) }.distinct().size,
            R.string.ota_stat_today to qsos.count {
                DateFormat.format("yyyyMMdd", Date(it.workedAt)).toString() == today
            }
        ).forEachIndexed { index, (label, value) ->
            val tile = TextView(this).apply {
                text = "$value\n" + getString(label)
                gravity = Gravity.CENTER
                textSize = 13f
                setTextColor(0xffe4eaf3.toInt())
                setBackgroundResource(R.drawable.section_feed_background)
                setPadding(0, dp(8), 0, dp(8))
            }
            row.addView(tile, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                if (index > 0) marginStart = dp(6)
                bottomMargin = dp(8)
            })
        }
        content.addView(row)
    }

    private fun renderLog(qsos: List<OtaLogbook.Qso>) {
        stats(qsos)
        val awards = controller.store.awards()
        if (awards.isNotEmpty()) {
            heading(getString(R.string.ota_awards))
            card(body = awards.joinToString("\n") { "★ $it" })
        }
        val band = controller.store.settings.getString(OtaStore.BAND, "2m") ?: "2m"
        heading(getString(R.string.ota_history, band))
        val row = LinearLayout(this)
        fun upload(label: String, service: OtaUpload.Service): Action {
            val waiting = if (OtaUpload.isConfigured(controller.store, service))
                " (${OtaUpload.pending(controller.store, service).size})" else ""
            return Action(label + waiting, waiting.isNotEmpty()) { upload(service) }
        }
        buttons(row, listOf(Action(getString(R.string.ota_export)) { export(qsos) },
            upload("QRZ", OtaUpload.Service.QRZ), upload("eQSL", OtaUpload.Service.EQSL)))
        content.addView(row, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT).apply { bottomMargin = dp(8) })
        qsos.forEach {
            val date = DateFormat.getDateFormat(this).format(Date(it.workedAt))
            val role = getString(if (it.hosted) R.string.ota_hosted else R.string.ota_chased)
            card(it.station, role, "$date ${time(it.workedAt)}", it.grid, it.text)
        }
    }

    private fun upload(service: OtaUpload.Service) {
        toast(getString(R.string.ota_uploading, service.title))
        OtaUpload.upload(this, service) {
            controller.note(it)
            announced = controller.store.feed(1).firstOrNull()?.time ?: announced
            toast(it)
        }
    }

    private fun export(qsos: List<OtaLogbook.Qso>) {
        val call = prefs.getCallSsid()
        val band = controller.store.settings.getString(OtaStore.BAND, "2m") ?: "2m"
        val filename = "${OtaProtocol.baseCall(call)}_APRSOTA_" +
            DateFormat.format("yyyy-MM-dd", Date()) + ".adi"
        try {
            val folder = ExportFiles.directory()
            folder.mkdirs()
            val file = File(folder, filename)
            file.writeText(OtaLogbook.export(qsos, call, band))
            ExportFiles.share(this, file, filename)
        } catch (error: IOException) {
            toast(error.message ?: error.toString())
        }
    }

    private companion object {
        const val TAB = "tab"
    }
}
