package org.aprsdroid.app

import android.content.ContentValues
import android.content.Context
import android.content.SharedPreferences
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper
import org.json.JSONArray
import org.json.JSONObject

// APRS OTA keeps its own database and preference file, so the main database
// schema is untouched and logbook credentials stay out of exported profiles.
internal class OtaStore private constructor(context: Context) :
    SQLiteOpenHelper(context, "aprsota.db", null, 1) {

    data class Entry(val time: Long, val outgoing: Boolean, val text: String)

    val settings: SharedPreferences = context.getSharedPreferences(SETTINGS, Context.MODE_PRIVATE)

    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL("CREATE TABLE qsos (_id INTEGER PRIMARY KEY AUTOINCREMENT, hosted INTEGER, " +
            "station TEXT, grid TEXT, mygrid TEXT, text TEXT, ts INTEGER)")
        db.execSQL("CREATE TABLE feed (_id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER, " +
            "outgoing INTEGER, text TEXT)")
        db.execSQL("CREATE TABLE awards (name TEXT PRIMARY KEY, ts INTEGER)")
        db.execSQL("CREATE TABLE uploads (qso INTEGER, account TEXT, PRIMARY KEY (qso, account))")
    }

    override fun onUpgrade(db: SQLiteDatabase, from: Int, to: Int) = Unit

    fun addFeed(outgoing: Boolean, text: String, now: Long) {
        writableDatabase.insert("feed", null, ContentValues().apply {
            put("ts", now)
            put("outgoing", if (outgoing) 1 else 0)
            put("text", text)
        })
        writableDatabase.execSQL("DELETE FROM feed WHERE _id NOT IN (SELECT _id FROM feed ORDER BY _id DESC LIMIT 200)")
    }

    fun feed(limit: Int): List<Entry> = readableDatabase
        .rawQuery("SELECT ts, outgoing, text FROM feed ORDER BY _id DESC LIMIT $limit", null).use {
            val entries = mutableListOf<Entry>()
            while (it.moveToNext()) entries.add(Entry(it.getLong(0), it.getInt(1) != 0, it.getString(2)))
            entries
        }

    fun addQso(qso: OtaLogbook.Qso) {
        writableDatabase.insert("qsos", null, ContentValues().apply {
            put("hosted", if (qso.hosted) 1 else 0)
            put("station", qso.station)
            put("grid", qso.grid)
            put("mygrid", qso.myGrid)
            put("text", qso.text)
            put("ts", qso.workedAt)
        })
    }

    /** Newest first. */
    fun qsos(): List<OtaLogbook.Qso> = readableDatabase
        .rawQuery("SELECT _id, hosted, station, grid, mygrid, text, ts FROM qsos ORDER BY ts DESC", null).use {
            val qsos = mutableListOf<OtaLogbook.Qso>()
            while (it.moveToNext()) {
                qsos.add(OtaLogbook.Qso(it.getLong(0), it.getInt(1) != 0, it.getString(2),
                    it.getString(3), it.getString(4), it.getString(5), it.getLong(6)))
            }
            qsos
        }

    /** True when a hosted QSO with this station was logged at or after [since]. */
    fun hasHosted(station: String, since: Long): Boolean = qsos().any {
        it.hosted && it.workedAt >= since && OtaProtocol.baseCall(it.station) == OtaProtocol.baseCall(station)
    }

    /** The bot refused a QSL, so the contact logged when it was sent did not happen. */
    fun removeHosted(station: String, since: Long) {
        qsos().filter {
            it.hosted && it.workedAt >= since && OtaProtocol.baseCall(it.station) == OtaProtocol.baseCall(station)
        }.forEach { writableDatabase.delete("qsos", "_id = ?", arrayOf(it.id.toString())) }
    }

    fun addAward(name: String, now: Long) {
        writableDatabase.insertWithOnConflict("awards", null, ContentValues().apply {
            put("name", name)
            put("ts", now)
        }, SQLiteDatabase.CONFLICT_IGNORE)
    }

    fun awards(): List<String> = readableDatabase
        .rawQuery("SELECT name FROM awards ORDER BY ts DESC", null).use {
            val names = mutableListOf<String>()
            while (it.moveToNext()) names.add(it.getString(0))
            names
        }

    fun uploaded(account: String): Set<Long> = readableDatabase
        .rawQuery("SELECT qso FROM uploads WHERE account = ?", arrayOf(account)).use {
            val ids = mutableSetOf<Long>()
            while (it.moveToNext()) ids.add(it.getLong(0))
            ids
        }

    fun markUploaded(qso: Long, account: String) {
        writableDatabase.insertWithOnConflict("uploads", null, ContentValues().apply {
            put("qso", qso)
            put("account", account)
        }, SQLiteDatabase.CONFLICT_IGNORE)
    }

    fun loadSession(): OtaProtocol.Session {
        val session = OtaProtocol.Session()
        val json = try {
            JSONObject(settings.getString("session", null) ?: return session)
        } catch (_: org.json.JSONException) {
            return session
        }
        session.hosting = json.optBoolean("hosting")
        session.hostStartedAt = json.optLong("hostStartedAt")
        session.hostUntil = json.optLong("hostUntil")
        session.chasing = json.optString("chasing")
        session.chasingSince = json.optLong("chasingSince")
        session.awaitingBeacon = json.optString("awaitingBeacon")
        val chasers = json.optJSONArray("chasers") ?: JSONArray()
        for (i in 0 until chasers.length()) session.chasers.add(chasers.getString(i))
        val worked = json.optJSONObject("worked") ?: JSONObject()
        for (call in worked.keys()) session.worked[call] = worked.getLong(call)
        return session
    }

    fun saveSession(session: OtaProtocol.Session) {
        val json = JSONObject()
            .put("hosting", session.hosting)
            .put("hostStartedAt", session.hostStartedAt)
            .put("hostUntil", session.hostUntil)
            .put("chasing", session.chasing)
            .put("chasingSince", session.chasingSince)
            .put("awaitingBeacon", session.awaitingBeacon)
            .put("chasers", JSONArray(session.chasers))
            .put("worked", JSONObject(session.worked.filterValues {
                System.currentTimeMillis() - it < OtaProtocol.MAX_OP_MINUTES * 60_000L
            } as Map<*, *>))
        settings.edit().putString("session", json.toString()).apply()
    }

    companion object {
        const val SETTINGS = "aprsota"
        const val AUTO_BEACON = "ota_auto_beacon"
        const val CHASE_MESSAGE = "ota_chase_message"
        const val QSL_MESSAGE = "ota_qsl_message"
        const val BAND = "ota_band"
        /** Followed by the command the templates belong to. */
        const val TEMPLATES = "ota_templates_"
        const val API_TOKEN = "ota_api_token"
        const val QRZ_KEY = "ota_qrz_key"
        const val EQSL_USER = "ota_eqsl_user"
        const val EQSL_PASSWORD = "ota_eqsl_password"

        @Volatile private var instance: OtaStore? = null

        fun open(context: Context): OtaStore = instance ?: synchronized(this) {
            instance ?: OtaStore(context.applicationContext).also { instance = it }
        }
    }
}
