package org.aprsdroid.app

import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.database.Cursor
import android.text.format.DateUtils
import android.view.View
import android.widget.SimpleCursorAdapter
import android.widget.TextView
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
        owner.registerReceiver(receiver, IntentFilter("org.aprsdroid.app.MESSAGE"))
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

    fun onDestroy() {
        destroyed = true
        owner.unregisterReceiver(receiver)
        changeCursor(null)
    }

    protected fun color(type: Int): Int = COLORS[type]

    private companion object {
        val COLORS = intArrayOf(0, 0xff8080b0.toInt(), 0xff80a080.toInt(), 0xff30b030.toInt(),
            0xffb03030.toInt(), 0xffa08080.toInt())
    }
}

class ConversationListAdapter(context: Context) : MessageCursorAdapter(context, R.layout.conversationview,
    arrayOf(Message.CALL, Message.TEXT), intArrayOf(R.id.call, R.id.message)) {

    init {
        startLoading()
    }

    override fun load(intent: Intent?): Cursor = database.getConversations().apply { count }

    override fun bindView(view: View, context: Context, cursor: Cursor) {
        val type = cursor.getInt(Message.COLUMN_TYPE)
        val timestamp = cursor.getLong(Message.COLUMN_TS)
        (view.findViewById(R.id.message) as TextView).setTextColor(color(type))
        (view.findViewById(R.id.ts) as TextView).text = DateUtils.getRelativeTimeSpanString(context, timestamp)
        super.bindView(view, context, cursor)
    }
}

class MessageListAdapter(context: Context, private val prefs: PrefsWrapper,
                         private val myCall: String, private val targetCall: String) :
    MessageCursorAdapter(context, R.layout.listitem, arrayOf("TSS", Message.CALL, Message.TEXT),
        intArrayOf(R.id.listts, R.id.liststatus, R.id.listmessage)) {

    private val retries by lazy { prefs.getStringInt("p.messaging", 7) }

    init {
        startLoading()
    }

    override fun load(intent: Intent?): Cursor = database.getMessages(targetCall).apply { count }

    override fun bindView(view: View, context: Context, cursor: Cursor) {
        val type = cursor.getInt(Message.COLUMN_TYPE)
        val attempts = cursor.getInt(Message.COLUMN_RETRYCNT)
        val status = view.findViewById(R.id.liststatus) as TextView
        (view.findViewById(R.id.listmessage) as TextView).setTextColor(color(type))
        status.setTextColor(color(type))
        super.bindView(view, context, cursor)
        status.text = when (type) {
            Message.TYPE_INCOMING -> targetCall
            Message.TYPE_OUT_NEW -> "$myCall $attempts/$retries"
            Message.TYPE_OUT_ACKED -> myCall
            Message.TYPE_OUT_REJECTED -> "$myCall ${context.getString(R.string.msg_type_rejected)}"
            Message.TYPE_OUT_ABORTED -> "$myCall ${context.getString(R.string.msg_type_aborted)}"
            else -> myCall
        }
    }
}
