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

    private data class Heard(val sender: String, val recipient: String, val body: String, val number: String?)

    fun load(database: StorageDatabase, myCall: String, since: Long, query: String): Cursor {
        val owner = myCall.substringBefore('-')
        val columns = arrayOf(Station._ID, Station.CALL, Station.TS, Station.COMMENT, Station.QRG, RECIPIENT)
        val rows = MatrixCursor(columns)
        val seen = mutableSetOf<Heard>()
        // TYPE_IG includes both sides of the iGate link. Only received entries qualify.
        database.getPosts(
            "ts > ? AND (type = ? OR (type = ? AND status = ?)) " +
                "AND instr(message, ':') > 0 AND substr(message, instr(message, ':') + 1, 1) IN (':', '}')",
            arrayOf(since.toString(), Post.TYPE_INCMG.toString(), Post.TYPE_IG.toString(), "APRS-IS Received"),
            null
        ).use { packets ->
            while (rows.count < LIMIT && packets.moveToNext()) {
                val message = decode(packets.getString(Post.COLUMN_MESSAGE)) ?: continue
                if (message.sender.substringBefore('-').equals(owner, ignoreCase = true) ||
                    message.recipient.substringBefore('-').equals(owner, ignoreCase = true)) continue
                if (query.isNotEmpty() && listOf(message.sender, message.recipient, message.body)
                        .none { it.contains(query, ignoreCase = true) }) continue
                if (!seen.add(message)) continue
                rows.addRow(arrayOf(packets.getLong(0), message.sender, packets.getLong(Post.COLUMN_TS),
                    message.body, null, message.recipient))
            }
        }
        return rows
    }

    private fun decode(raw: String): Heard? {
        return try {
            val outer = Parser.parse(raw)
            val packet = if (outer.type == APRSTypes.T_THIRDPARTY)
                Parser.parse(outer.aprsInformation.toString().substring(1)) else outer
            val message = packet.aprsInformation as? MessagePacket ?: return null
            if (packet.hasFault() || message.isAck || message.isRej) return null
            val recipient = message.targetCallsign.trim().toUpperCase(Locale.ROOT)
            val body = message.messageBody?.trim().orEmpty()
            if (recipient.isEmpty() || recipient.startsWith("BLN") || body.isEmpty() ||
                servicePrefixes.any { body.startsWith(it, ignoreCase = true) }) return null
            Heard(packet.sourceCall.trim().toUpperCase(Locale.ROOT), recipient, body, message.messageNumber)
        } catch (_: Exception) {
            null
        }
    }
}
