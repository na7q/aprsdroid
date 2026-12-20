package org.aprsdroid.app

import android.database.Cursor
import android.database.MatrixCursor
import java.util.Locale
import net.ab0oo.aprs.parser.APRSTypes
import net.ab0oo.aprs.parser.MessagePacket
import net.ab0oo.aprs.parser.Parser
import org.aprsdroid.app.StorageDatabase.Post
import org.aprsdroid.app.StorageDatabase.Station

internal object HeardMessageFeed {
    const val RECIPIENT = "heard_recipient"
    private const val LIMIT = 300
    private val servicePrefixes = listOf("PARM.", "UNIT.", "EQNS.", "BITS.")

    private data class Heard(val sender: String, val recipient: String?, val body: String, val number: String?)

    fun load(database: StorageDatabase, myCall: String, since: Long, query: String, statuses: Boolean, oldestFirst: Boolean = false): Cursor {
        val owner = myCall.substringBefore('-')
        val columns = arrayOf(Station._ID, Station.CALL, Station.TS, Station.COMMENT, Station.QRG, RECIPIENT)
        val rows = MatrixCursor(columns)
        val seen = mutableSetOf<Heard>()
        // TYPE_IG includes both sides of the iGate link. Only received entries qualify.
        val dataType = if (statuses) ">" else ":"
        val outgoing = if (statuses) " OR (type = ${Post.TYPE_POST} AND substr(message, instr(message, ':') + 1, 1) = '>')" else ""
        database.getPosts(
            "ts > ? AND (type = ? OR (type = ? AND status = ?)$outgoing) " +
                "AND instr(message, ':') > 0 AND substr(message, instr(message, ':') + 1, 1) IN (?, '}')",
            arrayOf(since.toString(), Post.TYPE_INCMG.toString(), Post.TYPE_IG.toString(),
                "APRS-IS Received", dataType),
            null
        ).use { packets ->
            while (rows.count < LIMIT && packets.moveToNext()) {
                val message = decode(packets.getString(Post.COLUMN_MESSAGE), statuses) ?: continue
                if (!statuses && (message.sender.substringBefore('-').equals(owner, ignoreCase = true) ||
                    message.recipient?.substringBefore('-').equals(owner, ignoreCase = true))) continue
                if (query.isNotEmpty() && listOfNotNull(message.sender, message.recipient, message.body)
                        .none { it.contains(query, ignoreCase = true) }) continue
                if (!seen.add(message)) continue
                rows.addRow(arrayOf(packets.getLong(0), message.sender, packets.getLong(Post.COLUMN_TS),
                    message.body, null, message.recipient))
            }
        }
        if (!oldestFirst) return rows
        val reversed = MatrixCursor(columns)
        rows.use {
            for (index in rows.count - 1 downTo 0) {
                rows.moveToPosition(index)
                reversed.addRow(arrayOf(rows.getLong(0), rows.getString(1), rows.getLong(2),
                    rows.getString(3), null, rows.getString(5)))
            }
        }
        return reversed
    }

    private fun decode(raw: String, statuses: Boolean): Heard? {
        return try {
            val outer = Parser.parse(raw)
            val packet = if (outer.type == APRSTypes.T_THIRDPARTY)
                Parser.parse(outer.aprsInformation.toString().substring(1)) else outer
            if (packet.hasFault()) return null
            val sender = packet.sourceCall.trim().toUpperCase(Locale.ROOT)
            if (statuses) {
                if (packet.type != APRSTypes.T_STATUS) return null
                val body = packet.aprsInformation.toString().removePrefix(">").trim()
                return if (body.isEmpty()) null else Heard(sender, null, body, null)
            }
            val message = packet.aprsInformation as? MessagePacket ?: return null
            if (message.isAck || message.isRej) return null
            val recipient = message.targetCallsign.trim().toUpperCase(Locale.ROOT)
            val body = message.messageBody?.trim().orEmpty()
            if (recipient.isEmpty() || recipient.startsWith("BLN") || body.isEmpty() ||
                servicePrefixes.any { body.startsWith(it, ignoreCase = true) }) return null
            Heard(sender, recipient, body, message.messageNumber)
        } catch (_: Exception) {
            null
        }
    }
}
