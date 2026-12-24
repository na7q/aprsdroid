package org.aprsdroid.app

import android.app.AlertDialog
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.database.Cursor
import android.graphics.Rect
import android.graphics.Typeface
import android.text.format.DateUtils
import android.view.Gravity
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.SimpleCursorAdapter
import android.widget.TextView
import org.aprsdroid.app.AprsService.LinkState
import org.aprsdroid.app.StorageDatabase.Message
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
abstract class MessageCursorAdapter(
    private val owner: Context, layout: Int, columns: Array<String>, ids: IntArray
) : SimpleCursorAdapter(owner, layout, null, columns, ids), LocationReceiver2.Loader<Cursor> {

    protected val database = StorageDatabase.open(owner)
    private val receiver = LocationReceiver2(this)
    private var destroyed = false

    protected fun startLoading() {
        owner.registerAppReceiver(receiver, IntentFilter(AprsService.MESSAGES_CHANGED))
        reload()
    }

    fun reload() = receiver.startTask(null)

    override fun finish(result: Cursor) {
        if (destroyed) result.close()
        else {
            changeCursor(result)
            (owner as LoadingIndicator).onStopLoading()
        }
    }

    override fun cancel(result: Cursor) = result.close()

    open fun onDestroy() {
        destroyed = true
        owner.unregisterReceiver(receiver)
        changeCursor(null)
    }
}

class ConversationListAdapter(context: Context, private val swipeList: SwipeActionList,
                              private val deleteThread: (String, MessageKind) -> Unit) : MessageCursorAdapter(context, R.layout.conversationview,
    arrayOf(Message.CALL, Message.TEXT), intArrayOf(R.id.call, R.id.message)) {

    @Volatile private var query = ""
    @Volatile private var kindFilter: MessageKind? = null

    init {
        startLoading()
    }

    fun search(text: String) {
        val normalized = text.trim()
        if (normalized == query) return
        query = normalized
        reload()
    }

    fun filterKind(kind: MessageKind?) {
        if (kind == kindFilter) return
        kindFilter = kind
        reload()
    }

    override fun load(intent: Intent?): Cursor = database.getConversations(query, kindFilter).apply { count }

    override fun bindView(view: View, context: Context, cursor: Cursor) {
        val delete = view.findViewById<View>(R.id.conversation_delete)
        val timestamp = cursor.getLong(Message.COLUMN_TS)
        (view.findViewById(R.id.ts) as TextView).text = DateUtils.getRelativeTimeSpanString(context, timestamp)
        super.bindView(view, context, cursor)
        val avatar = view.findViewById<android.widget.ImageView>(R.id.conversation_avatar)
        val call = cursor.getString(Message.COLUMN_CALL)
        val kind = MessageKind.fromId(cursor.getInt(Message.COLUMN_KIND))
        delete.setOnClickListener {
            swipeList.closeSwipe()
            deleteThread(call, kind)
        }
        swipeList.bindSwipeRow(view, cursor.getLong(0))
        if (kind != MessageKind.DIRECT) {
            avatar.backgroundTintList = null
            avatar.scaleType = android.widget.ImageView.ScaleType.CENTER
            avatar.setImageResource(if (kind == MessageKind.BULLETIN) R.drawable.message_bulletin_icon
                else R.drawable.message_group_icon)
            avatar.setBackgroundResource(R.drawable.new_chat_button_background)
            view.findViewById<TextView>(R.id.call).text = context.getString(
                if (kind == MessageKind.BULLETIN) R.string.msg_bulletin_title else R.string.msg_group_title, call
            )
            val sender = cursor.getString(Message.COLUMN_SENDER)
            if (sender != null) {
                view.findViewById<TextView>(R.id.message).text = context.getString(
                    R.string.msg_group_preview, sender, cursor.getString(Message.COLUMN_TEXT)
                )
            }
        } else {
            avatar.setBackgroundResource(R.drawable.message_avatar_background)
            MessageAvatars.bind(avatar, call)
        }
        val delivery = view.findViewById<ImageView>(R.id.conversation_delivery)
        val deliveryType = cursor.getInt(cursor.getColumnIndexOrThrow(Message.DELIVERY_TYPE))
        val (icon, label) = when (deliveryType) {
            Message.TYPE_OUT_READ -> R.drawable.message_delivery_read to R.string.msg_read_receipt
            Message.TYPE_OUT_ACKED -> R.drawable.message_delivery_acked to R.string.msg_acknowledged
            Message.TYPE_OUT_NEW -> R.drawable.message_delivery_waiting to R.string.msg_part_waiting_ack
            Message.TYPE_OUT_SENT, Message.TYPE_OUT_ABORTED ->
                R.drawable.message_delivery_unconfirmed to R.string.msg_part_unconfirmed
            Message.TYPE_OUT_REJECTED -> R.drawable.message_delivery_unconfirmed to R.string.msg_rejected
            else -> 0 to 0
        }
        delivery.setImageResource(icon)
        delivery.contentDescription = if (label == 0) null else context.getString(label)
        delivery.visibility = if (icon == 0) View.GONE else View.VISIBLE
        val unread = cursor.getInt(cursor.getColumnIndexOrThrow(Message.UNREAD_COUNT))
        val weight = if (unread > 0) Typeface.DEFAULT_BOLD else Typeface.DEFAULT
        view.findViewById<TextView>(R.id.call).typeface = weight
        view.findViewById<TextView>(R.id.message).typeface = weight
        val badge = view.findViewById<TextView>(R.id.conversation_unread)
        badge.visibility = if (unread > 0) View.VISIBLE else View.GONE
        if (unread > 0) {
            badge.text = String.format(java.util.Locale.getDefault(), "%d", unread)
            badge.contentDescription = context.resources.getQuantityString(R.plurals.msg_unread_count, unread, unread)
        }
    }
}

class MessageListAdapter(private val context: Context, private val prefs: PrefsWrapper,
                         private val targetCall: String, private val kind: MessageKind) :
    MessageCursorAdapter(context, R.layout.message_bubble, arrayOf(Message.TEXT),
        intArrayOf(R.id.listmessage)) {

    private val retries by lazy { prefs.getStringInt("p.messaging", 7) }

    init {
        startLoading()
    }

    private var packetDetails: AlertDialog? = null
    private var detailsId: Long? = null
    private var threadVisible = false
    private val submittedReceipts = mutableSetOf<Long>()
    private val visibleBounds = Rect()

    internal fun reportVisibleReceipts(list: ListView) {
        if (!threadVisible || kind != MessageKind.DIRECT || !list.hasWindowFocus() ||
            !prefs.getBoolean(ReadReceipts.ENABLED, false)) return
        val links = AprsService.hubStatus
        val primary = if (links.rf == LinkState.OFF) links.aprsIs else links.rf
        if (!links.tracking || primary != LinkState.READY) return
        val loaded = cursor ?: return
        val position = loaded.position
        val ids = mutableListOf<Long>()
        val receiptColumn = loaded.getColumnIndexOrThrow(Message.RECEIPT_TARGET)
        try {
            for (index in 0 until list.childCount) {
                val bubble = list.getChildAt(index).findViewById<View>(R.id.listmessage) ?: continue
                if (!bubble.isShown || !bubble.getGlobalVisibleRect(visibleBounds)) continue
                if (!loaded.moveToPosition(list.firstVisiblePosition + index)) continue
                if (loaded.getString(receiptColumn).isNullOrEmpty()) continue
                if (System.currentTimeMillis() - loaded.getLong(Message.COLUMN_TS) > ReadReceipts.MAX_AGE_MS) continue
                val id = loaded.getLong(0)
                if (submittedReceipts.add(id)) ids += id
            }
        } finally {
            loaded.moveToPosition(position)
        }
        if (ids.isNotEmpty()) {
            context.sendBroadcast(Intent(AprsService.SEND_READ_RECEIPTS).setPackage(context.packageName)
                .putExtra(AprsService.READ_RECEIPT_ROWS, ids.toLongArray()))
        }
    }
    private var rollingGroupFilter = kind == MessageKind.GROUP && database.useRollingGroupFilter()

    fun setThreadVisible(visible: Boolean) {
        threadVisible = visible
        if (!visible) return
        val collapseGroups = kind == MessageKind.GROUP && database.useRollingGroupFilter()
        if (rollingGroupFilter != collapseGroups) {
            rollingGroupFilter = collapseGroups
            reload()
        }
        markLoadedMessagesRead()
    }

    override fun finish(result: Cursor) {
        super.finish(result)
        if (threadVisible) markLoadedMessagesRead()
        val id = detailsId ?: return
        val parts = (cursor as? MultipartMessageCursor)?.parts(id).orEmpty()
        if (parts.isEmpty()) packetDetails?.dismiss()
        else packetDetails?.setMessage(partDetails(parts))
    }

    private fun markLoadedMessagesRead() {
        val loaded = cursor ?: return
        val previousPosition = loaded.position
        if (!loaded.moveToLast()) return
        val throughId = loaded.getLong(0)
        loaded.moveToPosition(previousPosition)
        if (database.markMessagesRead(targetCall, throughId, kind) > 0) {
            context.sendBroadcast(AprsService.MSG_PRIV_INTENT)
        }
    }

    override fun load(intent: Intent?): Cursor =
        MultipartMessageCursor.collapse(database.getMessages(targetCall, kind))

    override fun onDestroy() {
        packetDetails?.dismiss()
        super.onDestroy()
    }

    private fun partDetails(parts: List<OutgoingMessagePart>): String =
        parts.mapIndexed { index, part ->
            val state = when (part.type) {
                Message.TYPE_OUT_READ -> R.string.msg_read_receipt
                Message.TYPE_OUT_ACKED -> if (part.acked) R.string.msg_acknowledged else R.string.msg_sent
                Message.TYPE_OUT_SENT -> if (part.expectsAck) R.string.msg_part_unconfirmed else R.string.msg_sent
                Message.TYPE_OUT_REJECTED -> R.string.msg_rejected
                Message.TYPE_OUT_ABORTED -> R.string.msg_stopped
                else -> when {
                    part.attempts == 0 -> R.string.msg_queued
                    part.expectsAck -> R.string.msg_part_waiting_ack
                    else -> R.string.msg_broadcast_repeating
                }
            }
            val retries = context.getString(R.string.msg_part_retry_count, (part.attempts - 1).coerceAtLeast(0))
            context.getString(R.string.msg_part_detail, index + 1, context.getString(state), retries)
        }.joinToString("\n")

    private fun showPacketDetails(id: Long) {
        val parts = (cursor as? MultipartMessageCursor)?.parts(id).orEmpty()
        if (parts.isEmpty()) return
        packetDetails?.dismiss()
        detailsId = id
        packetDetails = AlertDialog.Builder(context, R.style.RoundedAlertDialogTheme)
            .setTitle(R.string.msg_packet_details)
            .setMessage(partDetails(parts))
            .setPositiveButton(android.R.string.ok, null)
            .setOnDismissListener {
                packetDetails = null
                detailsId = null
            }
            .show()
    }

    override fun bindView(view: View, context: Context, cursor: Cursor) {
        val type = cursor.getInt(Message.COLUMN_TYPE)
        val attempts = cursor.getInt(Message.COLUMN_RETRYCNT)
        val incoming = type == Message.TYPE_INCOMING
        val row = view as LinearLayout
        val inset = (12 * context.resources.displayMetrics.density).toInt()
        val gutter = inset * 5
        row.gravity = if (incoming) Gravity.LEFT else Gravity.RIGHT
        row.setPadding(if (incoming) inset else gutter, row.paddingTop,
            if (incoming) gutter else inset, row.paddingBottom)
        row.findViewById<LinearLayout>(R.id.message_column).gravity =
            if (incoming) Gravity.LEFT else Gravity.RIGHT
        row.findViewById<View>(R.id.listmessage)
            .setBackgroundResource(if (incoming) R.drawable.message_incoming else R.drawable.message_outgoing)

        super.bindView(view, context, cursor)
        val sender = cursor.getString(Message.COLUMN_SENDER)
        view.findViewById<TextView>(R.id.message_sender).apply {
            text = sender
            visibility = if (sender == null) View.GONE else View.VISIBLE
        }
        val timestamp = cursor.getLong(Message.COLUMN_TS)
        val timeFormat = DateUtils.FORMAT_SHOW_TIME or
            (if (DateUtils.isToday(timestamp)) 0 else DateUtils.FORMAT_SHOW_DATE)
        view.findViewById<TextView>(R.id.listts).text = DateUtils.formatDateTime(context, timestamp, timeFormat)

        val acknowledged = type == Message.TYPE_OUT_ACKED &&
            !cursor.getString(Message.COLUMN_MSGID).isNullOrEmpty()
        val receipt = view.findViewById<ImageView>(R.id.message_receipt)
        val status = view.findViewById<TextView>(R.id.liststatus)
        val id = cursor.getLong(0)
        val parts = (cursor as? MultipartMessageCursor)?.parts(id).orEmpty()
        val readCount = parts.count { it.type == Message.TYPE_OUT_READ }
        val fullyRead = if (parts.isEmpty()) type == Message.TYPE_OUT_READ else readCount == parts.size
        receipt.visibility = if (fullyRead || (parts.isEmpty() && acknowledged)) View.VISIBLE else View.GONE
        receipt.setImageResource(if (fullyRead) R.drawable.message_delivery_read else R.drawable.message_delivery_acked)
        receipt.contentDescription = context.getString(if (fullyRead) R.string.msg_read_receipt else R.string.msg_acknowledged)
        if (parts.isNotEmpty()) {
            val expectsAck = parts.any { it.expectsAck }
            val completed = if (expectsAck) parts.count { it.acked } else parts.count { it.attempts > 0 }
            status.text = if (readCount > 0) {
                context.getString(R.string.msg_parts_read, readCount, parts.size)
            } else {
                context.getString(if (expectsAck) R.string.msg_parts_acked else R.string.msg_parts_sent,
                    completed, parts.size)
            }
            status.visibility = View.VISIBLE
            status.setOnClickListener { showPacketDetails(id) }
            return
        }
        status.setOnClickListener(null)
        status.isClickable = false
        status.text = when (type) {
            Message.TYPE_OUT_NEW -> if (attempts == 0) context.getString(R.string.msg_queued)
                else if (kind == MessageKind.GROUP) {
                    val limit = if (cursor.getInt(cursor.getColumnIndexOrThrow(Message.REPEAT_EXTRA)) == 1) 1
                        else cursor.getInt(cursor.getColumnIndexOrThrow(Message.REPEAT_LIMIT))
                    context.getString(R.string.msg_group_repeat_count, attempts - 1, limit)
                }
                else if (kind == MessageKind.BULLETIN)
                    context.getString(R.string.msg_broadcast_repeating)
                else if (cursor.getInt(cursor.getColumnIndexOrThrow(Message.REPEAT_CONFIGURED)) == 0)
                    context.getString(R.string.msg_waiting_ack, attempts, retries)
                else if (cursor.getString(Message.COLUMN_MSGID).isNullOrEmpty())
                    context.getString(R.string.msg_broadcast_repeating)
                else context.getString(R.string.msg_direct_waiting_ack, attempts)
            Message.TYPE_OUT_ACKED -> if (acknowledged) "" else context.getString(R.string.msg_sent)
            Message.TYPE_OUT_READ -> ""
            Message.TYPE_OUT_SENT -> context.getString(R.string.msg_sent)
            Message.TYPE_OUT_REJECTED -> context.getString(R.string.msg_rejected)
            Message.TYPE_OUT_ABORTED -> context.getString(R.string.msg_stopped)
            else -> ""
        }
        status.visibility = if (status.text.isEmpty()) View.GONE else View.VISIBLE
    }
}
