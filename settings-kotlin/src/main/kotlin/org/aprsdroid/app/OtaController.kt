package org.aprsdroid.app

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import org.aprsdroid.app.settings.R

// The APRS OTA session shared by the service and the screen. Main thread only.
internal class OtaController private constructor(private val context: Context) {
    val store = OtaStore.open(context)
    private val prefs = PrefsWrapper(context)
    val session = store.loadSession()
    val limiter = OtaProtocol.RateLimiter()
    /** Ops heard from CQ! and INFO!, by station. */
    val ops = linkedMapOf<String, OtaProtocol.Op>()
    var opsHeardAt = 0L
        private set
    private val chaserGrids = mutableMapOf<String, String>()
    private val recent = mutableMapOf<String, Long>()

    private fun changed() {
        store.saveSession(session)
        context.sendBroadcast(Intent(CHANGED).setPackage(context.packageName))
    }

    fun note(text: String) {
        store.addFeed(false, "* $text", System.currentTimeMillis())
        changed()
    }

    /** Commands transmitted and not yet acknowledged, by message number. */
    val waiting = linkedMapOf<String, String>()

    fun expect(id: String, text: String) {
        waiting[id] = text
        changed()
    }

    fun answered(id: String) {
        if (waiting.remove(id) != null) changed()
    }

    fun unanswered(id: String) {
        waiting.remove(id)?.let { note(context.getString(R.string.ota_no_ack, it)) }
    }

    fun stopWaiting() {
        waiting.clear()
        changed()
    }

    /** Books a command the service has just transmitted. */
    fun sent(text: String) {
        val now = System.currentTimeMillis()
        val command = OtaProtocol.commandOf(text)
        limiter.note(command, now)
        store.addFeed(true, text, now)
        if (command == "QSL") {
            OtaProtocol.qslTarget(text)?.let { (call, said) ->
                session.removeChaser(call)
                val opStart = if (session.hosting) session.hostStartedAt
                    else now - OtaProtocol.MAX_OP_MINUTES * 60_000L
                // Sending the QSL again repeats the transmission, not the contact.
                if (!store.hasHosted(call, opStart)) {
                    log(true, call, chaserGrids[OtaProtocol.baseCall(call)].orEmpty(), said, now)
                }
            }
        }
        changed()
    }

    private fun log(hosted: Boolean, station: String, grid: String, text: String, now: Long) {
        store.addQso(OtaLogbook.Qso(0, hosted, station, grid, myGrid(), text, now))
    }

    private fun myGrid(): String {
        val location = OtaLocation.lastKnown(context, prefs) ?: return ""
        return OtaProtocol.gridOf(location.latitude, location.longitude)
    }

    /** Handles a message from the bot and returns what it changed. */
    fun received(text: String): OtaProtocol.Event {
        val now = System.currentTimeMillis()
        recent.values.removeAll { now - it > 30_000L }
        if (text.isBlank() || recent.put(text, now) != null) return OtaProtocol.Event.NONE
        store.addFeed(false, text, now)
        readOps(text, now)
        val event = session.follow(text, now, prefs.getCallSsid())
        OtaProtocol.parseRelay(text)?.let { relay ->
            if (event == OtaProtocol.Event.QSL) {
                val grid = ops.values.firstOrNull {
                    OtaProtocol.baseCall(it.station) == OtaProtocol.baseCall(relay.call)
                }?.grid.orEmpty()
                log(false, relay.call, grid, relay.text, now)
            } else if (relay.grid.isNotEmpty()) {
                chaserGrids[OtaProtocol.baseCall(relay.call)] = relay.grid
            }
        }
        OtaProtocol.refusedQsl(text)?.let { store.removeHosted(it, now - 10 * 60_000L) }
        OtaProtocol.award(text)?.let { store.addAward(it, now) }
        changed()
        return event
    }

    /** The live list from the API, which replaces what was heard over APRS. */
    fun replaceOps(list: List<OtaProtocol.Op>) {
        ops.clear()
        list.forEach { ops[it.station] = it }
        opsHeardAt = System.currentTimeMillis()
        changed()
    }

    private fun readOps(text: String, now: Long) {
        // "CALL: description" follows a listed op.
        val colon = text.indexOf(": ")
        if (colon > 0) {
            val station = text.substring(0, colon).trim().uppercase()
            ops[station]?.let { ops[station] = it.copy(description = text.substring(colon + 2).trim()) }
        }
        val page = OtaProtocol.parseCq(text, now)
        if (page != null) {
            if (page.number == 1) ops.clear()
            page.items.forEach { ops[it.station] = it }
            opsHeardAt = now
        } else if (text.startsWith("no ops on the air", ignoreCase = true)) {
            ops.clear()
            opsHeardAt = now
        } else OtaProtocol.parseInfo(text, now)?.let { info ->
            val old = ops[info.station] ?: OtaProtocol.Op(info.station)
            when {
                info.description != null -> ops[info.station] = old.copy(description = info.description)
                info.op != null -> ops[info.station] = info.op.copy(description = old.description)
                else -> ops.keys.removeAll { OtaProtocol.baseCall(it) == OtaProtocol.baseCall(info.station) }
            }
        }
    }

    companion object {
        const val CHANGED = "org.aprsdroid.app.OTA_CHANGED"

        @SuppressLint("StaticFieldLeak")
        private var instance: OtaController? = null

        fun get(context: Context): OtaController =
            instance ?: OtaController(context.applicationContext).also { instance = it }
    }
}
