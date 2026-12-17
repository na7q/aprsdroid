package org.aprsdroid.app

import android.content.BroadcastReceiver
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import net.ab0oo.aprs.parser.APRSPacket
import net.ab0oo.aprs.parser.MessagePacket
import org.aprsdroid.app.StorageDatabase.Message

class MessageService(private val host: PacketServiceHost, private val sender: Sender) {
    interface Sender {
        fun send(message: MessagePacket)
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
        if (kind == MessageKind.BULLETIN && !stored) return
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
