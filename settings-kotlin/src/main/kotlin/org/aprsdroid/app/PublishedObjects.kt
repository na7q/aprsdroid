package org.aprsdroid.app

import android.content.Context
import net.ab0oo.aprs.parser.ObjectPacket
import net.ab0oo.aprs.parser.Parser

internal data class PublishedObject(val owner: String, val name: String, val report: String) {
    val key get() = "$owner:$name"

    fun withTimestamp(now: Long): String =
        report.replaceRange(11, 18, AprsObjectReport.timestamp(now))
}

internal class PublishedObjects(private val context: Context) {
    private val preferences = context.getSharedPreferences("published_objects", Context.MODE_PRIVATE)

    fun save(entry: PublishedObject) {
        preferences.edit().putString(entry.key, entry.report).apply()
    }

    fun read(key: String): PublishedObject? =
        preferences.getString(key, null)?.let { PublishedObject(key.substringBefore(':'), key.substringAfter(':'), it) }

    fun list(): List<PublishedObject> = preferences.all.entries
        .filter { (key, value) -> ':' in key && value is String }
        .mapNotNull { read(it.key) }.sortedWith(compareBy({ it.name }, { it.owner }))

    fun delete(entry: PublishedObject) {
        preferences.edit().remove(entry.key).remove("interval:${entry.key}").apply()
    }

    fun permanentInterval(entry: PublishedObject): Int =
        preferences.getInt("interval:${entry.key}", 0)

    fun setPermanentInterval(entry: PublishedObject, minutes: Int) {
        val key = "interval:${entry.key}"
        val edit = preferences.edit()
        if (minutes == 0) edit.remove(key) else edit.putInt(key, minutes)
        edit.apply()
    }

    fun importPreviousReports() {
        if (preferences.getBoolean("imported", false)) return
        val editor = preferences.edit()
        val seen = mutableSetOf<String>()
        StorageDatabase.open(context).getSentObjectReports().use { rows ->
            while (rows.moveToNext()) {
                val packet = runCatching { Parser.parse(rows.getString(0)) }.getOrNull() ?: continue
                val field = packet.aprsInformation as? ObjectPacket ?: continue
                val report = field.toString()
                val entry = PublishedObject(packet.sourceCall, field.objectName, report)
                if (!seen.add(entry.key) || !field.isLive || !report.startsWith(";") ||
                    report.length < 18 || report[17] != 'z' || preferences.contains(entry.key)) continue
                editor.putString(entry.key, report)
            }
        }
        editor.putBoolean("imported", true).apply()
    }
}

/** A live tracking session owns the timer. Late wakeups never send a burst of missed repeats. */
internal class ObjectRepeatSchedule(val interval: Long, val endAt: Long, val startAt: Long) {
    var nextAt = startAt + interval
        private set

    fun advance(now: Long): Boolean {
        if (now < nextAt || now >= endAt) return false
        nextAt += ((now - nextAt) / interval + 1) * interval
        return true
    }
}

internal class ObjectDecaySchedule(val intervalSeconds: Int, val repeats: Int, startAt: Long) {
    var remaining = repeats
        private set
    var nextAt = startAt + decayDelayMillis(intervalSeconds, 1)
        private set

    fun defer(now: Long) {
        nextAt = now + 15_000L
    }

    fun sent(now: Long) {
        remaining--
        if (remaining > 0) nextAt = now + decayDelayMillis(intervalSeconds, repeats - remaining + 1)
    }
}
