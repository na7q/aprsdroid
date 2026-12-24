package org.aprsdroid.app

import android.app.Activity
import android.app.AlertDialog
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.ServiceConnection
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.text.InputFilter
import android.text.InputType
import android.text.format.DateFormat
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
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
        override fun onReceive(context: Context, intent: Intent) = render()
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

        action(R.id.ota_cq) { send("CQ!") }
        findViewById<View>(R.id.ota_cq).isSelected = true
        action(R.id.ota_ping) { send("PING") }
        action(R.id.ota_chasers) { send("CHASERS!") }
        action(R.id.ota_time) { send("TIME!") }
        action(R.id.ota_host) { ask(R.string.ota_host, "", "HOST ") }
        action(R.id.ota_stay) { send("STAY") }
        action(R.id.ota_done_op) { ask(R.string.ota_done, "", "DONE ") }
        action(R.id.ota_send_beacon) { beacon() }
        action(R.id.ota_free_command) { ask(R.string.ota_command, "", "") }
        action(R.id.ota_live) { show(Tab.LIVE) }
        action(R.id.ota_console) { show(Tab.CONSOLE) }
        action(R.id.ota_log) { show(Tab.LOG) }
        action(R.id.ota_open_settings) { startActivity(Intent(this, OtaPrefs::class.java)) }
    }

    private fun action(id: Int, run: () -> Unit) = findViewById<View>(id).setOnClickListener { run() }

    override fun onStartLoading() = Unit
    override fun onStopLoading() = Unit

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, results: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, results)
        ui.permissionResult(requestCode, permissions, results)
    }

    override fun onStart() {
        super.onStart()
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

    private fun toast(message: String) = Toast.makeText(this, message, Toast.LENGTH_LONG).show()

    private fun send(command: String) {
        val service = sender
        val error = if (service == null || !AprsService.running) getString(R.string.ota_error_tracking)
            else service.send(command)
        if (error != null) toast(error)
    }

    private fun beacon() {
        val service = sender
        val error = if (service == null || !AprsService.running) getString(R.string.ota_error_tracking)
            else service.beacon()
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
            .setView(input)
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(R.string.ota_send) { _, _ -> send(prefix + input.text) }
            .show()
    }

    /** A saved default message sends at once; otherwise ask for one. */
    private fun contact(verb: String, title: Int, station: String, key: String) {
        val saved = controller.store.settings.getString(key, "").orEmpty().trim()
        val prefix = "$verb $station "
        if (saved.isNotEmpty() && OtaProtocol.isValidText(prefix + saved)) send(prefix + saved)
        else ask(title, "", prefix)
    }

    private fun time(value: Long) = DateFormat.getTimeFormat(this).format(Date(value))

    private fun render() {
        val now = System.currentTimeMillis()
        val session = controller.session
        session.expire(now)
        val lines = mutableListOf<String>()
        if (!AprsService.running) lines.add(getString(R.string.ota_error_tracking))
        if (session.hosting) lines.add(getString(R.string.ota_status_hosting, time(session.hostUntil)))
        if (session.chasing.isNotEmpty()) lines.add(getString(R.string.ota_status_chasing, session.chasing))
        if (session.awaitingBeacon.isNotEmpty()) {
            lines.add(getString(R.string.ota_status_beacon, session.awaitingBeacon))
        }
        status.text = lines.ifEmpty { listOf(getString(R.string.ota_status_idle)) }.joinToString("\n")
        listOf(R.id.ota_live, R.id.ota_console, R.id.ota_log).forEachIndexed { index, id ->
            findViewById<View>(id).isSelected = index == tab.ordinal
        }
        content.removeAllViews()
        when (tab) {
            Tab.LIVE -> renderLive(now)
            Tab.CONSOLE -> renderConsole()
            Tab.LOG -> renderLog()
        }
    }

    private fun heading(title: String) {
        val view = layoutInflater.inflate(R.layout.settings_category, content, false) as TextView
        view.setPadding(view.paddingLeft / 5, view.paddingTop / 3, 0, view.paddingBottom)
        view.text = title
        content.addView(view)
    }

    private fun note(value: String) {
        val view = TextView(this, null, 0, R.style.StationInfoHeading)
        view.text = value
        content.addView(view)
    }

    /** One card; empty parts are hidden. */
    private fun card(title: String, badge: String = "", detail: String = "", body: String = "",
                     action: String = "", onAction: () -> Unit = {}): View {
        val row = layoutInflater.inflate(R.layout.ota_row, content, false)
        fun fill(id: Int, value: String) = row.findViewById<TextView>(id).apply {
            text = value
            visibility = if (value.isEmpty()) View.GONE else View.VISIBLE
        }
        fill(R.id.ota_row_title, title)
        fill(R.id.ota_row_badge, badge)
        fill(R.id.ota_row_detail, detail)
        fill(R.id.ota_row_text, body)
        fill(R.id.ota_row_action, action).setOnClickListener { onAction() }
        content.addView(row)
        return row
    }

    private fun renderLive(now: Long) {
        val session = controller.session
        if (session.chasers.isNotEmpty()) {
            heading(getString(R.string.ota_chasers))
            session.chasers.forEach { call ->
                card(call, action = "QSL") { contact("QSL", R.string.ota_qsl, call, OtaStore.QSL_MESSAGE) }
            }
        }
        heading(getString(R.string.ota_on_air))
        val ops = controller.ops.values.filter { it.expiresAt == null || it.expiresAt > now }
        if (ops.isEmpty()) card("", body = getString(R.string.ota_no_ops))
        ops.sortedBy { session.hasWorked(it.station, now) }.forEach { op ->
            val detail = listOfNotNull(
                op.expiresAt?.let { getString(R.string.ota_minutes_left, (it - now) / 60_000L) },
                if (session.hasWorked(op.station, now)) getString(R.string.ota_worked) else null
            ).joinToString(" · ")
            card(op.station, op.grid, detail, op.description, getString(R.string.ota_chase)) {
                contact("CHASE", R.string.ota_chase, op.station, OtaStore.CHASE_MESSAGE)
            }.setOnClickListener { send("INFO! ${op.station}") }
        }
    }

    private fun renderConsole() {
        val feed = controller.store.feed(100)
        if (feed.isEmpty()) return note(getString(R.string.ota_console_empty))
        feed.forEach {
            card("", detail = time(it.time) + if (it.outgoing) "  ›" else "", body = it.text)
        }
    }

    private fun renderLog() {
        val qsos = controller.store.qsos()
        val buttons = LinearLayout(this)
        fun add(label: String, run: () -> Unit) {
            val button = Button(this, null, 0, R.style.OtaAction).apply {
                text = label
                setOnClickListener { run() }
            }
            val height = (44 * resources.displayMetrics.density).toInt()
            buttons.addView(button, LinearLayout.LayoutParams(0, height, 1f).apply {
                marginStart = height / 16
                marginEnd = height / 16
            })
        }
        add(getString(R.string.ota_export)) { export(qsos) }
        add("Upload QRZ") { upload(OtaUpload.Service.QRZ) }
        add("Upload eQSL") { upload(OtaUpload.Service.EQSL) }
        content.addView(buttons)
        val waiting = OtaUpload.Service.values().filter { OtaUpload.isConfigured(controller.store, it) }
            .joinToString("  ") { "${it.title}: ${OtaUpload.pending(controller.store, it).size}" }
        note(getString(R.string.ota_log_summary, qsos.size) +
            if (waiting.isEmpty()) "" else " · " + getString(R.string.ota_waiting, waiting))
        controller.store.awards().forEach { card("", body = "★ $it") }
        qsos.forEach {
            val date = DateFormat.getDateFormat(this).format(Date(it.workedAt))
            val role = getString(if (it.hosted) R.string.ota_hosted else R.string.ota_chased)
            card(it.station, role, "$date ${time(it.workedAt)}", it.text)
        }
    }

    private fun upload(service: OtaUpload.Service) {
        toast(getString(R.string.ota_uploading, service.title))
        OtaUpload.upload(this, service) {
            toast(it)
            controller.note(it)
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
