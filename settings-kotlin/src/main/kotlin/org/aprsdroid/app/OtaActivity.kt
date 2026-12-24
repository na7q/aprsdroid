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
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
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

class OtaActivity : Activity() {
    private enum class Tab { LIVE, CONSOLE, LOG }

    private val prefs by lazy { PrefsWrapper(this) }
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
        actionBar?.setDisplayHomeAsUpEnabled(true)
        tab = Tab.values()[savedInstanceState?.getInt(TAB) ?: 0]

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(8), dp(12), dp(8))
        }
        status = text("", 16f).also(root::addView)
        root.addView(buttonRow(
            button("CQ!") { send("CQ!") },
            button("Ping") { send("PING") },
            button("Chasers") { send("CHASERS!") },
            button("Time") { send("TIME!") },
            button(getString(R.string.ota_command)) { ask(R.string.ota_command, "", "") }
        ))
        root.addView(buttonRow(
            button("Host") { ask(R.string.ota_host, "", "HOST ") },
            button("Stay") { send("STAY") },
            button("Done") { ask(R.string.ota_done, "", "DONE ") },
            button(getString(R.string.ota_beacon)) { beacon() }
        ))
        root.addView(buttonRow(
            button(getString(R.string.ota_tab_live)) { show(Tab.LIVE) },
            button(getString(R.string.ota_tab_console)) { show(Tab.CONSOLE) },
            button(getString(R.string.ota_tab_log)) { show(Tab.LOG) }
        ))
        content = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        root.addView(ScrollView(this).apply { addView(content) },
            LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        setContentView(root)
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
        menu.add(0, MENU_SETTINGS, 0, R.string.ota_settings)
        return true
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean = when (item.itemId) {
        android.R.id.home -> {
            finish()
            true
        }
        MENU_SETTINGS -> {
            startActivity(Intent(this, OtaPrefs::class.java))
            true
        }
        else -> super.onOptionsItemSelected(item)
    }

    // The API allows one poll a minute; refresh() enforces that.
    private fun refreshOps() {
        if (tab == Tab.LIVE) OtaApi.refresh(this) { error -> if (error != null) toast(error) }
    }

    private fun show(next: Tab) {
        tab = next
        render()
    }

    private fun dp(value: Int) = (value * resources.displayMetrics.density).toInt()

    private fun text(value: String, size: Float = 14f) = TextView(this).apply {
        text = value
        textSize = size
        setPadding(0, dp(4), 0, dp(4))
    }

    private fun button(label: String, action: () -> Unit) = Button(this).apply {
        text = label
        isAllCaps = false
        textSize = 13f
        minWidth = 0
        minimumWidth = 0
        setPadding(dp(4), 0, dp(4), 0)
        setOnClickListener { action() }
    }

    /** Buttons share the width, so none is hidden off screen. */
    private fun buttonRow(vararg buttons: View) = LinearLayout(this).apply {
        buttons.forEach { addView(it, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)) }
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
        content.removeAllViews()
        when (tab) {
            Tab.LIVE -> renderLive(now)
            Tab.CONSOLE -> renderConsole()
            Tab.LOG -> renderLog()
        }
    }

    private fun row(label: String, action: String, onClick: () -> Unit) = LinearLayout(this).apply {
        addView(text(label), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        addView(button(action, onClick), LinearLayout.LayoutParams(dp(80), WRAP_CONTENT))
    }

    private fun renderLive(now: Long) {
        val session = controller.session
        if (session.chasers.isNotEmpty()) {
            content.addView(text(getString(R.string.ota_chasers), 18f))
            session.chasers.forEach { call ->
                content.addView(row(call, "QSL") {
                    contact("QSL", R.string.ota_qsl, call, OtaStore.QSL_MESSAGE)
                })
            }
        }
        content.addView(text(getString(R.string.ota_on_air), 18f))
        val ops = controller.ops.values.filter { it.expiresAt == null || it.expiresAt > now }
        if (ops.isEmpty()) content.addView(text(getString(R.string.ota_no_ops)))
        ops.sortedBy { session.hasWorked(it.station, now) }.forEach { op ->
            val label = listOfNotNull(
                op.station,
                op.grid.ifEmpty { null },
                op.expiresAt?.let { getString(R.string.ota_minutes_left, (it - now) / 60_000L) },
                if (session.hasWorked(op.station, now)) getString(R.string.ota_worked) else null
            ).joinToString(" · ") + if (op.description.isEmpty()) "" else "\n" + op.description
            content.addView(row(label, getString(R.string.ota_chase)) {
                contact("CHASE", R.string.ota_chase, op.station, OtaStore.CHASE_MESSAGE)
            }.apply { setOnClickListener { send("INFO! ${op.station}") } })
        }
    }

    private fun renderConsole() {
        controller.store.feed(100).forEach {
            content.addView(text("${time(it.time)}  ${if (it.outgoing) "> " else ""}${it.text}"))
        }
    }

    private fun renderLog() {
        val qsos = controller.store.qsos()
        content.addView(buttonRow(
            button(getString(R.string.ota_export)) { export(qsos) },
            button("Upload QRZ") { upload(OtaUpload.Service.QRZ) },
            button("Upload eQSL") { upload(OtaUpload.Service.EQSL) }
        ))
        val waiting = OtaUpload.Service.values().filter { OtaUpload.isConfigured(controller.store, it) }
            .joinToString("  ") { "${it.title}: ${OtaUpload.pending(controller.store, it).size}" }
        content.addView(text(getString(R.string.ota_log_summary, qsos.size) +
            if (waiting.isEmpty()) "" else "\n" + getString(R.string.ota_waiting, waiting)))
        controller.store.awards().forEach { content.addView(text("★ $it")) }
        qsos.forEach {
            val date = DateFormat.getDateFormat(this).format(Date(it.workedAt))
            val role = getString(if (it.hosted) R.string.ota_hosted else R.string.ota_chased)
            content.addView(text("$date ${time(it.workedAt)}  ${it.station}  $role" +
                if (it.text.isEmpty()) "" else "\n" + it.text))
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
        const val MENU_SETTINGS = 1
    }
}
