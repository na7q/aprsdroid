package org.aprsdroid.app

import android.content.Context
import android.database.Cursor
import android.graphics.Typeface
import android.text.SpannableString
import android.text.Spanned
import android.text.format.DateUtils
import android.text.style.StyleSpan
import android.view.View
import android.widget.SimpleCursorAdapter
import android.widget.TextView
import org.aprsdroid.app.StorageDatabase.Post
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class PostListAdapter(context: Context, private val modernLog: Boolean = false) :
    SimpleCursorAdapter(context, if (modernLog) R.layout.log_packet_row else R.layout.listitem, null,
    arrayOf("TSS", Post.STATUS, Post.MESSAGE),
    intArrayOf(R.id.listts, R.id.liststatus, R.id.listmessage)) {

    init {
        viewBinder = ViewBinder { view, cursor, column -> bindPost(view, cursor, column) }
    }

    override fun bindView(view: View, context: Context, cursor: Cursor) {
        super.bindView(view, context, cursor)
        if (!modernLog) return

        val type = cursor.getInt(Post.COLUMN_TYPE)
        val label = when (type) {
            Post.TYPE_POST -> R.string.log_packet_outgoing
            Post.TYPE_INCMG -> R.string.post_incmg
            Post.TYPE_TX -> R.string.log_packet_transmit
            Post.TYPE_DIGI -> R.string.log_packet_digipeated
            Post.TYPE_IG -> R.string.hub_aprs_is
            Post.TYPE_ERROR -> R.string.post_error
            else -> R.string.log_packet_info
        }
        val title = context.getString(label)
        val timestamp = cursor.getString(Post.COLUMN_TSS).orEmpty()
        view.findViewById<TextView>(R.id.listts).apply {
            text = if (DateUtils.isToday(cursor.getLong(Post.COLUMN_TS))) timestamp.substringAfter(' ')
                else timestamp.replaceFirst(' ', '\n')
            contentDescription = timestamp
        }
        view.findViewById<TextView>(R.id.log_packet_type).apply {
            text = title
            setTextColor(if (type == Post.TYPE_ERROR) 0xffffaaa4.toInt() else 0xffb5c3d6.toInt())
        }
        view.findViewById<TextView>(R.id.liststatus).apply {
            visibility = if (text.isNullOrBlank() || text.toString().trim().equals(title, ignoreCase = true))
                View.GONE else View.VISIBLE
        }
    }

    private fun bindPost(view: View, cursor: Cursor, column: Int): Boolean {
        if (column != Post.COLUMN_MESSAGE) return false
        val type = cursor.getInt(Post.COLUMN_TYPE)
        val text = view as TextView
        val message = cursor.getString(column).orEmpty()
        val sender = if (modernLog) PACKET_SENDER.find(message) else null
        text.text = if (sender == null) message else SpannableString(message).apply {
            setSpan(StyleSpan(Typeface.BOLD), 0, sender.value.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        }
        if (!modernLog) text.setTextColor(COLORS.getOrElse(type) { COLORS[Post.TYPE_INFO] })
        text.typeface = when (type) {
            Post.TYPE_POST, Post.TYPE_INCMG, Post.TYPE_TX,
            Post.TYPE_DIGI, Post.TYPE_IG -> Typeface.MONOSPACE
            else -> Typeface.DEFAULT
        }
        return true
    }

    private companion object {
        val PACKET_SENDER = Regex("^[A-Z0-9]{1,9}(?:-[A-Z0-9]{1,2})?(?=>)", RegexOption.IGNORE_CASE)
        val COLORS = intArrayOf(0xff30b030.toInt(), 0xffc0c080.toInt(), 0xffffb0b0.toInt(),
            0xff8080b0.toInt(), 0xff30b030.toInt(), 0xfff38c0c.toInt(), 0xffe3d61c.toInt())
    }
}
