package org.aprsdroid.app

import android.content.Context
import android.database.Cursor
import android.graphics.Typeface
import android.view.View
import android.widget.SimpleCursorAdapter
import android.widget.TextView
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class PostListAdapter(context: Context) : SimpleCursorAdapter(context, R.layout.listitem, null,
    arrayOf("TSS", StorageDatabase.Post.STATUS, StorageDatabase.Post.MESSAGE),
    intArrayOf(R.id.listts, R.id.liststatus, R.id.listmessage)) {

    init {
        viewBinder = ViewBinder { view, cursor, column -> bindPost(view, cursor, column) }
    }

    private fun bindPost(view: View, cursor: Cursor, column: Int): Boolean {
        if (column != StorageDatabase.Post.COLUMN_MESSAGE) return false
        val type = cursor.getInt(StorageDatabase.Post.COLUMN_TYPE)
        val text = view as TextView
        text.text = cursor.getString(column)
        text.setTextColor(COLORS[type])
        text.typeface = when (type) {
            StorageDatabase.Post.TYPE_POST, StorageDatabase.Post.TYPE_INCMG, StorageDatabase.Post.TYPE_TX,
            StorageDatabase.Post.TYPE_DIGI, StorageDatabase.Post.TYPE_IG -> Typeface.MONOSPACE
            else -> Typeface.DEFAULT
        }
        return true
    }

    private companion object {
        val COLORS = intArrayOf(0xff30b030.toInt(), 0xffc0c080.toInt(), 0xffffb0b0.toInt(),
            0xff8080b0.toInt(), 0xff30b030.toInt(), 0xfff38c0c.toInt(), 0xffe3d61c.toInt())
    }
}
