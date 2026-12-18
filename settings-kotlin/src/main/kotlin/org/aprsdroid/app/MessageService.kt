package org.aprsdroid.app

import android.content.BroadcastReceiver
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.database.Cursor
import net.ab0oo.aprs.parser.APRSPacket
import net.ab0oo.aprs.parser.MessagePacket
import org.aprsdroid.app.StorageDatabase.Message

class MessageService(private val host: PacketServiceHost, private val sender: Sender) {
    interface Sender {
        fun canSendBroadcast(): Boolean
        fun send(message: MessagePacket, digiPathOverride: String? = null)
    }

    private val prefs = host.prefs
    private val database = StorageDatabase.open(host.service)
    private val maxRetries = prefs.getStringInt("p.messaging", 7)
    private val retryInterval = prefs.getStringInt("p.retry", 30)
    private val lastAckTimestamps = mutableMapOf<Pair<String, String?>, Long>()
    private val pendingSender = Runnable { sendPendingMessages() }

    fun createMessageNotifier(): BroadcastReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = sendPendingMessages()
    }

    private fun notifyMessage(timestamp: Long, source: String, message: MessagePacket,
                              kind: MessageKind = MessageKind.DIRECT, call: String = source) {
        val stored = database.addMessage(timestamp, source, message, kind, call)
        if (kind != MessageKind.DIRECT && !stored) return
        if (stored && kind != MessageKind.BULLETIN) {
            ServiceNotifier.notifyMessage(host.service, prefs.prefs, call,
                if (kind == MessageKind.DIRECT) message.messageBody else "$source: ${message.messageBody}", kind)
        }
        host.service.sendBroadcast(Intent(MESSAGE_ACTION)
            .putExtra("source", source)
            .putExtra("dest", message.targetCallsign)
            .putExtra("body", message.messageBody))
    }

    private fun notifyUpdated() {
        host.service.sendBroadcast(Intent(MESSAGE_ACTION).setPackage(host.service.packageName))
    }

    fun handleMessage(timestamp: Long, packet: APRSPacket, message: MessagePacket, usedDigi: String) {
        val myCall = prefs.getCallSsid()
        val source = packet.sourceCall
        val target = message.targetCallsign
        val id = message.messageNumber
        val address = MessageGroups.normalize(target)
        if (MessageBulletins.isBulletin(address)) {
            if (!source.equals(myCall, ignoreCase = true)) {
                notifyMessage(timestamp, source, MessageGroups.incomingText(message), MessageKind.BULLETIN, address)
            }
            return
        }
        if (!target.equals(myCall, ignoreCase = true)) {
            if (target.substringBefore('-').equals(prefs.getCallsign(), ignoreCase = true) &&
                !message.isAck && !message.isRej && !source.equals(myCall, ignoreCase = true)) {
                notifyMessage(timestamp, source, message)
            } else if (!source.equals(myCall, ignoreCase = true)) {
                if (address in MessageGroups.followed(prefs)) {
                    notifyMessage(timestamp, source, MessageGroups.incomingText(message), MessageKind.GROUP, address)
                }
            }
            return
        }
        if (message.isAck || message.isRej) {
            database.updateMessageAcked(source, id,
                if (message.isAck) Message.TYPE_OUT_ACKED else Message.TYPE_OUT_REJECTED)
            notifyUpdated()
            return
        }
        notifyMessage(timestamp, source, message)
        if (id.isNullOrEmpty()) return
        val duplicateWindow = prefs.getStringInt("p.ackdupe", 0) * 1000L
        val key = source to id
        val last = lastAckTimestamps[key]
        if (prefs.isAckDupeEnabled() && (duplicateWindow == 0L ||
                (last != null && System.currentTimeMillis() - last < duplicateWindow))) return

        val usedMyCall = "$myCall*"
        if (usedMyCall in usedDigi.split(',') || usedMyCall in packet.digiString.split(',')) return
        sender.send(MessagePacket(source, "ack", id))
        lastAckTimestamps[key] = System.currentTimeMillis()
    }

    private fun retryDelay(retryCount: Int): Long =
        if (retryCount >= maxRetries) 15_000L
        else (retryInterval * 1000 * (1 shl minOf(retryCount - 1, maxRetries - 1))).toLong()

    private fun sendScheduledMessage(cursor: Cursor, kind: MessageKind): Long {
        val rowId = cursor.getLong(0)
        val attempts = cursor.getInt(Message.COLUMN_RETRYCNT)
        val sentAt = cursor.getLong(Message.COLUMN_TS)
        val repeat = BroadcastRepeat.read(cursor)
        val now = System.currentTimeMillis()
        var endAt = cursor.getLong(cursor.getColumnIndexOrThrow(Message.REPEAT_END))
        val id = if (kind == MessageKind.DIRECT) cursor.getString(Message.COLUMN_MSGID).orEmpty() else ""
        val expired = endAt > 0 && now >= endAt
        val finished = repeat.finished(attempts)
        if (finished || expired) {
            val ackWait = sentAt + 15_000L - now
            if (id.isNotEmpty() && finished && !expired && ackWait > 0) return ackWait
            val status = when {
                id.isEmpty() -> Message.TYPE_OUT_ACKED
                repeat.mode == BroadcastRepeat.Mode.OFF -> Message.TYPE_OUT_SENT
                else -> Message.TYPE_OUT_ABORTED
            }
            database.updateMessageType(rowId, status)
            notifyUpdated()
            return Long.MAX_VALUE
        }

        val remaining = if (attempts == 0) 0L else sentAt + repeat.delay(attempts) - now
        val timeLeft = if (endAt > 0) endAt - now else Long.MAX_VALUE
        if (remaining > 0) return minOf(remaining, timeLeft)
        if (!sender.canSendBroadcast()) return minOf(15_000L, timeLeft)

        val digiPathOverride = cursor.getString(cursor.getColumnIndexOrThrow(Message.DIGI_PATH_OVERRIDE))
        sender.send(MessagePacket(cursor.getString(Message.COLUMN_CALL), cursor.getString(Message.COLUMN_TEXT), id),
            digiPathOverride)
        val count = attempts + 1
        if (attempts == 0 && repeat.mode == BroadcastRepeat.Mode.TEMP) endAt = now + repeat.limit * 60_000L
        val complete = repeat.finished(count)
        database.updateMessage(rowId, ContentValues().apply {
            put(Message.RETRYCNT, count)
            put(Message.TS, now)
            put(Message.REPEAT_END, endAt)
            if (complete && id.isEmpty()) put(Message.TYPE, Message.TYPE_OUT_ACKED)
        })
        notifyUpdated()
        if (complete) return if (id.isEmpty()) Long.MAX_VALUE else 15_000L
        return minOf(repeat.delay(count), if (endAt > 0) endAt - now else Long.MAX_VALUE)
    }

    fun stopTracking() {
        stop()
        database.stopSessionBulletinRepeats()
    }

    fun stop() {
        host.handler.removeCallbacks(pendingSender)
    }

    fun sendPendingMessages() {
        stop()
        var nextRun = Long.MAX_VALUE
        database.getPendingMessages(maxRetries).use { cursor ->
            while (cursor.moveToNext()) {
                val rowId = cursor.getLong(0)
                val sentAt = cursor.getLong(Message.COLUMN_TS)
                val retryCount = cursor.getInt(Message.COLUMN_RETRYCNT)
                val kind = MessageKind.fromId(cursor.getInt(Message.COLUMN_KIND))
                if (kind != MessageKind.DIRECT ||
                    cursor.getInt(cursor.getColumnIndexOrThrow(Message.REPEAT_CONFIGURED)) != 0) {
                    nextRun = minOf(nextRun, sendScheduledMessage(cursor, kind))
                    continue
                }
                val remaining = sentAt + retryDelay(retryCount) - System.currentTimeMillis()
                if (remaining > 0) {
                    if (retryCount < maxRetries) nextRun = minOf(nextRun, remaining)
                } else if (retryCount == maxRetries) {
                    database.updateMessageType(rowId, Message.TYPE_OUT_ABORTED)
                    notifyUpdated()
                } else if (retryCount < maxRetries) {
                    val target = cursor.getString(Message.COLUMN_CALL)
                    val id = cursor.getString(Message.COLUMN_MSGID)
                    val text = cursor.getString(Message.COLUMN_TEXT)
                    sender.send(MessagePacket(target, text, id.orEmpty()))
                    if (id.isNullOrEmpty()) database.updateMessageType(rowId, Message.TYPE_OUT_ACKED)
                    database.updateMessage(rowId, ContentValues().apply {
                        put(Message.RETRYCNT, retryCount + 1)
                        put(Message.TS, System.currentTimeMillis())
                    })
                    notifyUpdated()
                    nextRun = minOf(nextRun, retryDelay(retryCount + 1))
                }
            }
        }
        if (nextRun != Long.MAX_VALUE) {
            host.handler.postDelayed(pendingSender, (nextRun + 999) / 1000 * 1000)
        }
    }

    private companion object {
        const val MESSAGE_ACTION = "org.aprsdroid.app.MESSAGE"
    }
}


// The first repeat uses the configured interval, and subsequent intervals double.
internal fun decayDelayMillis(intervalSeconds: Int, repeat: Int): Long =
    intervalSeconds.coerceAtLeast(1) * 1000L * (1L shl (repeat - 1).coerceIn(0, 20))
