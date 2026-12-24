package org.aprsdroid.app

import android.database.Cursor
import android.database.MatrixCursor
import org.aprsdroid.app.StorageDatabase.Message

internal data class OutgoingMessagePart(
    val type: Int,
    val attempts: Int,
    val expectsAck: Boolean,
    val text: String
) {
    val acked get() = expectsAck && (type == Message.TYPE_OUT_ACKED || type == Message.TYPE_OUT_READ)
    val pending get() = type == Message.TYPE_OUT_NEW
}

/** One display row per locally composed message. The database keeps each packet separately. */
internal class MultipartMessageCursor private constructor(columns: Array<String>) : MatrixCursor(columns) {
    private val groups = mutableMapOf<Long, MutableList<OutgoingMessagePart>>()

    fun parts(id: Long): List<OutgoingMessagePart> = groups[id].orEmpty()

    companion object {
        fun collapse(source: Cursor): Cursor = source.use { rows ->
            val result = MultipartMessageCursor(rows.columnNames)
            val groupColumn = rows.getColumnIndexOrThrow(Message.MULTIPART_ID)
            while (rows.moveToNext()) {
                if (rows.isNull(groupColumn)) continue
                val group = rows.getLong(groupColumn)
                result.groups.getOrPut(group) { mutableListOf() }.add(OutgoingMessagePart(
                    rows.getInt(Message.COLUMN_TYPE), rows.getInt(Message.COLUMN_RETRYCNT),
                    !rows.getString(Message.COLUMN_MSGID).isNullOrEmpty(),
                    rows.getString(Message.COLUMN_TEXT)
                ))
            }
            rows.moveToPosition(-1)
            while (rows.moveToNext()) {
                val id = rows.getLong(0)
                if (!rows.isNull(groupColumn) && rows.getLong(groupColumn) != id) continue
                val values = Array<Any?>(rows.columnCount) { column ->
                    if (rows.isNull(column)) null else rows.getString(column)
                }
                val parts = result.parts(id)
                if (parts.isNotEmpty()) {
                    values[Message.COLUMN_TEXT] = MessagePacketParts.joinOutgoing(parts.map { it.text })
                    if (parts.any { it.pending }) values[Message.COLUMN_TYPE] = Message.TYPE_OUT_NEW
                }
                result.addRow(values)
            }
            result
        }
    }
}
