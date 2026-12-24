package org.aprsdroid.app

import java.net.URLDecoder
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

// APRS OTA log records, ADIF output and the replies of the logbook services.
// No Android types, so it can be unit tested. Ported from graywolf.
object OtaLogbook {
    data class Qso(
        val id: Long,
        val hosted: Boolean,
        val station: String,
        val grid: String,
        val myGrid: String,
        val text: String,
        val workedAt: Long
    )

    private fun clean(value: String) =
        value.filter { it in ' '..'~' }.trim().replace(Regex(" +"), " ")

    fun field(name: String, value: String): String {
        val text = clean(value)
        return if (text.isEmpty()) "" else "<$name:${text.length}>$text "
    }

    private fun utc(pattern: String, time: Long) = SimpleDateFormat(pattern, Locale.US)
        .apply { timeZone = TimeZone.getTimeZone("UTC") }.format(Date(time))

    fun record(qso: Qso, myCall: String, band: String): String {
        val station = qso.station.uppercase(Locale.US)
        val me = OtaProtocol.baseCall(myCall)
        val text = StringBuilder()
            .append(field("CALL", OtaProtocol.baseCall(station)))
            .append(field("QSO_DATE", utc("yyyyMMdd", qso.workedAt)))
            .append(field("TIME_ON", utc("HHmmss", qso.workedAt)))
            // QRZ rejects records with neither BAND nor FREQ.
            .append(field("BAND", band.ifEmpty { "2m" }))
            .append(field("MODE", "PKT"))
            .append(field("STATION_CALLSIGN", me))
            .append(field("OPERATOR", me))
        if (OtaProtocol.isGrid(qso.grid)) text.append(field("GRIDSQUARE", qso.grid.uppercase(Locale.US)))
        if (OtaProtocol.isGrid(qso.myGrid)) text.append(field("MY_GRIDSQUARE", qso.myGrid.uppercase(Locale.US)))
        if (qso.hosted) {
            text.append(field("MY_SIG", "APRSOTA")).append(field("MY_SIG_INFO", myCall.uppercase(Locale.US)))
        } else {
            text.append(field("SIG", "APRSOTA")).append(field("SIG_INFO", station))
        }
        return text.append(field("COMMENT", qso.text)).append("<EOR>").toString()
    }

    fun export(qsos: List<Qso>, myCall: String, band: String): String {
        val header = "APRS OTA log of ${OtaProtocol.baseCall(myCall)}, exported by APRSdroid\n" +
            field("ADIF_VER", "3.1.4") + field("PROGRAMID", "APRSdroid") + "<EOH>\n\n"
        return header + qsos.sortedBy { it.workedAt }.joinToString("") { record(it, myCall, band) + "\n" }
    }

    /** eQSL takes the credentials in the ADIF header of the uploaded file. */
    fun eqslFile(user: String, password: String, record: String): String =
        "APRSdroid upload\n<EQSL_USER:${user.length}>$user <EQSL_PSWD:${password.length}>$password " +
            "${field("PROGRAMID", "APRSdroid")}<EOH>\n$record\n"

    enum class Outcome { SENT, DUPLICATE, REJECTED, FATAL }

    data class Reply(val outcome: Outcome, val reason: String = "")

    private fun qrzFields(body: String): Map<String, String> =
        body.trim().split('&').filter { '=' in it }.associate {
            val value = it.substringAfter('=')
            val decoded = try {
                URLDecoder.decode(value, "UTF-8")
            } catch (_: IllegalArgumentException) {
                value
            }
            it.substringBefore('=').trim().uppercase(Locale.US) to decoded.trim()
        }

    /** QRZ answers "RESULT=OK&LOGID=1&COUNT=1". */
    fun parseQrz(body: String): Reply {
        val fields = qrzFields(body)
        val reason = fields["REASON"].orEmpty()
        val low = reason.lowercase(Locale.US)
        return when (fields["RESULT"]?.uppercase(Locale.US)) {
            "OK", "REPLACE" -> Reply(Outcome.SENT)
            "AUTH" -> Reply(Outcome.FATAL, "QRZ refused the API key: " +
                reason.ifEmpty { "check the key and your QRZ subscription" })
            "FAIL" -> when {
                "duplicate" in low -> Reply(Outcome.DUPLICATE)
                "api key" in low || "subscri" in low -> Reply(Outcome.FATAL, "QRZ: $reason")
                else -> Reply(Outcome.REJECTED, reason.ifEmpty { "rejected without a reason" })
            }
            else -> Reply(Outcome.FATAL, "QRZ sent an unexpected reply")
        }
    }

    // Reduces one of eQSL's HTML pages to plain lines.
    private fun eqslLines(body: String): List<String> = body
        .replace(Regex("(?s)<!--.*?-->"), " ")
        .replace(Regex("(?i)<(br|p|/p|/div|/tr|/li|/h[1-6])\\b[^>]*>"), "\n")
        .replace(Regex("<[^>]*>"), " ")
        .replace("&nbsp;", " ").replace("&amp;", "&")
        .split('\n').map { it.trim().replace(Regex("\\s+"), " ") }

    private fun after(lines: List<String>, marker: String): String? =
        lines.firstOrNull { marker in it }?.let { it.substring(it.indexOf(marker)) }

    /** The page eQSL answers an import with. */
    fun parseEqsl(body: String): Reply {
        val lines = eqslLines(body)
        after(lines, "Error:")?.let { return Reply(Outcome.FATAL, "eQSL $it") }
        val warning = after(lines, "Warning:")
        if (warning?.contains("duplicate", ignoreCase = true) == true) return Reply(Outcome.DUPLICATE)
        val added = Regex("(?i)Result:\\s*(\\d+)\\s+out of\\s+\\d+\\s+records? added")
            .find(lines.joinToString("\n"))?.groupValues?.get(1)
        return when {
            added != null && added != "0" -> Reply(Outcome.SENT)
            warning != null -> Reply(Outcome.REJECTED, warning)
            added != null -> Reply(Outcome.REJECTED, "eQSL did not add the record")
            else -> Reply(Outcome.FATAL, "eQSL sent an unexpected reply")
        }
    }

    /** Login test against DisplayLastUploadDate; true when the login works. */
    fun parseEqslCheck(body: String): Pair<Boolean, String> {
        val lines = eqslLines(body)
        after(lines, "Error:")?.let { return false to "eQSL $it" }
        after(lines, "Your last ADIF upload was")?.let { return true to "eQSL login works. $it" }
        if (lines.any { "Last upload date/time unknown" in it }) {
            return true to "eQSL login works. No earlier upload is on record."
        }
        return false to "eQSL sent an unexpected reply"
    }

    /** Login test from QRZ's ACTION=STATUS reply. */
    fun parseQrzStatus(body: String): Pair<Boolean, String> {
        val reply = parseQrz(body)
        if (reply.outcome != Outcome.SENT) return false to reply.reason.ifEmpty { "QRZ did not accept the key" }
        val call = Regex("CALLSIGN=([A-Za-z0-9/-]+)").find(body.replace("%26", "&").replace("%3D", "="))
        return true to (call?.let { "QRZ accepted the key for the ${it.groupValues[1]} logbook." }
            ?: "QRZ accepted the key.")
    }
}
