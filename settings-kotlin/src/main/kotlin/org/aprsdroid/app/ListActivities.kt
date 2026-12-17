package org.aprsdroid.app

import android.app.AlertDialog
import android.app.ListActivity
import android.content.ActivityNotFoundException
import android.content.BroadcastReceiver
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.res.Configuration
import android.database.Cursor
import android.graphics.Bitmap
import android.os.Bundle
import android.provider.ContactsContract.Contacts
import android.provider.MediaStore
import android.text.ClipboardManager
import android.text.Editable
import android.text.InputFilter
import android.text.TextWatcher
import android.view.ContextMenu
import android.view.KeyEvent
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.view.Window
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.TextView
import android.widget.Button
import android.widget.EditText
import android.widget.ImageView
import android.widget.ListView
import android.widget.Toast
import java.io.IOException
import org.aprsdroid.app.StorageDatabase.Message
import org.aprsdroid.app.StorageDatabase.Post
import org.aprsdroid.app.StorageDatabase.Station
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
open class LoadingListActivity(private val menuId: Int = -1) : ListActivity(), LoadingIndicator {
    protected val ui by lazy { ActivityUi(this, this) }
    protected val prefs get() = ui.prefs

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        requestWindowFeature(Window.FEATURE_INDETERMINATE_PROGRESS)
        requestWindowFeature(Window.FEATURE_PROGRESS)
    }

    override fun onStartLoading() { setProgressBarIndeterminateVisibility(true) }
    override fun onStopLoading() { setProgressBarIndeterminateVisibility(false) }

    override fun onResume() {
        super.onResume()
        ui.setKeepScreenOn()
        ui.setVolumeControls()
    }

    override fun onCreateOptionsMenu(menu: Menu): Boolean = ui.createMenu(menu, menuId)
    override fun onPrepareOptionsMenu(menu: Menu): Boolean = ui.prepareMenu(menu)
    override fun onOptionsItemSelected(item: MenuItem): Boolean = ui.menuAction(item) || super.onOptionsItemSelected(item)

    override fun onCreateContextMenu(menu: ContextMenu, view: View, info: ContextMenu.ContextMenuInfo?) {
        super.onCreateContextMenu(menu, view, info)
        ui.contextMenu(menu, info)
    }

    override fun onContextItemSelected(item: MenuItem): Boolean {
        val call = ui.cursor(item.menuInfo)?.let { StorageDatabase.cursor2call(it) } ?: return false
        return ui.callAction(item.itemId, call)
    }

    override fun onRequestPermissionsResult(action: Int, permissions: Array<String>, results: IntArray) {
        if (!ui.permissionResult(action, permissions, results)) super.onRequestPermissionsResult(action, permissions, results)
    }
}

@Suppress("DEPRECATION")
open class MainListActivity(private val launchName: String, menuId: Int) : LoadingListActivity(menuId) {
    private val mic = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            setProgress(intent.getIntExtra("level", 100) * 99)
        }
    }
    private val link = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = updateLinkStatus()
    }

    protected fun onContentViewLoaded() {
        registerForContextMenu(listView)
    }

    override fun onResume() {
        super.onResume()
        ui.checkConfig()
        updateLinkStatus()
        ui.makeLaunchActivity(launchName)
        registerReceiver(mic, IntentFilter(AprsService.MICLEVEL))
        registerReceiver(link, IntentFilter().apply {
            addAction(AprsService.SERVICE_STOPPED)
            addAction(AprsService.LINK_OFF)
            addAction(AprsService.LINK_ON)
        })
    }

    override fun onPause() {
        unregisterReceiver(mic)
        unregisterReceiver(link)
        super.onPause()
    }

    private fun updateLinkStatus() {
        val status = findViewById<TextView>(R.id.aprs_link_status)
        val error = AprsService.link_error
        status.visibility = if (error == 0) View.GONE else View.VISIBLE
        if (error != 0) status.text = getString(R.string.status_linkoff, getString(error))
    }
}

class LogActivity : MainListActivity("log", R.id.log) {
    private val database by lazy { StorageDatabase.open(this) }
    private val rows by lazy { PostListAdapter(this, modernLog = true) }
    private var resumed = false
    @Volatile private var query = ""
    private val loader = LocationReceiver2(object : LocationReceiver2.Loader<Pair<String, Cursor>> {
        override fun load(intent: Intent?): Pair<String, Cursor> {
            val request = query
            return request to database.getFilteredPosts(request, "300").apply { count }
        }

        override fun finish(result: Pair<String, Cursor>) {
            val (request, cursor) = result
            if (!resumed || request != query) {
                cursor.close()
                return
            }
            rows.changeCursor(cursor)
            findViewById<TextView>(android.R.id.empty).setText(
                if (request.isEmpty()) R.string.log_no_packets else R.string.log_no_results)
            onStopLoading()
        }

        override fun cancel(result: Pair<String, Cursor>) = result.second.close()
    })

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        SectionNavigation.setContent(this, R.layout.log_feed, R.id.log, ui)
        onContentViewLoaded()
        listAdapter = rows
        val input = findViewById<EditText>(R.id.message_search_input)
        val capsule = findViewById<View>(R.id.message_search_capsule)
        val clear = findViewById<View>(R.id.message_search_clear)
        input.setHint(R.string.log_search_hint)
        input.setText(savedInstanceState?.getString("logQuery").orEmpty())
        query = input.text.toString().trim()
        clear.visibility = if (input.text.isEmpty()) View.GONE else View.VISIBLE
        input.setOnFocusChangeListener { _, focused -> capsule.isActivated = focused }
        input.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(text: CharSequence?, start: Int, count: Int, after: Int) = Unit
            override fun onTextChanged(text: CharSequence?, start: Int, before: Int, count: Int) = Unit
            override fun afterTextChanged(text: Editable?) {
                query = text.toString().trim()
                clear.visibility = if (text.isNullOrEmpty()) View.GONE else View.VISIBLE
                if (resumed) loader.startTask(null)
            }
        })
        clear.setOnClickListener { input.text.clear() }
        findViewById<View>(R.id.log_export).setOnClickListener {
            onStartLoading()
            ui.exportLog(null)
        }
    }

    override fun onSaveInstanceState(state: Bundle) {
        super.onSaveInstanceState(state)
        state.putString("logQuery", findViewById<EditText>(R.id.message_search_input).text.toString())
    }

    override fun onResume() {
        super.onResume()
        resumed = true
        registerReceiver(loader, IntentFilter(AprsService.UPDATE))
        loader.startTask(null)
    }

    override fun onPause() {
        resumed = false
        unregisterReceiver(loader)
        super.onPause()
    }

    override fun onDestroy() {
        rows.changeCursor(null)
        super.onDestroy()
    }

    override fun onListItemClick(list: ListView, view: View, position: Int, id: Long) {
        val cursor = list.getItemAtPosition(position) as Cursor
        when (cursor.getInt(Post.COLUMN_TYPE)) {
            Post.TYPE_POST, Post.TYPE_INCMG, Post.TYPE_DIGI, Post.TYPE_IG ->
                ui.openDetails(cursor.getString(Post.COLUMN_MESSAGE).substringBefore('>'))
        }
    }
}

class HubActivity : MainListActivity("hub", R.id.hub) {
    private var filter = HubFilter.ALL
    private val rows by lazy {
        val call = prefs.getCallSsid()
        StationListAdapter(this, prefs, call, call, StationListAdapter.NEIGHBORS)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        SectionNavigation.setContent(this, R.layout.hub_feed, R.id.hub, ui)
        onContentViewLoaded()
        onStartLoading()
        val input = findViewById<EditText>(R.id.message_search_input)
        val clear = findViewById<View>(R.id.message_search_clear)
        val capsule = findViewById<View>(R.id.message_search_capsule)
        val empty = findViewById<TextView>(android.R.id.empty)
        val sort = findViewById<TextView>(R.id.hub_sort)
        val filterButton = findViewById<TextView>(R.id.hub_filter)
        filter = HubFilter.values().getOrElse(savedInstanceState?.getInt("hubFilter") ?: 0) { HubFilter.ALL }
        input.setText(savedInstanceState?.getString("hubQuery").orEmpty())
        listAdapter = rows

        fun applyQuery() {
            val query = input.text.toString().trim()
            val messages = filter == HubFilter.HEARD_MESSAGES
            empty.setText(when {
                query.isNotEmpty() -> if (messages) R.string.hub_heard_no_results else R.string.hub_no_results
                messages -> R.string.hub_heard_empty
                else -> R.string.hub_no_stations
            })
            input.setHint(if (messages) R.string.hub_heard_search_hint else R.string.hub_search_hint)
            sort.visibility = if (messages) View.GONE else View.VISIBLE
            filterButton.text = getString(R.string.hub_filter_current, getString(filter.label))
            clear.visibility = if (input.text.isEmpty()) View.GONE else View.VISIBLE
            rows.filter(query, filter)
        }

        input.setOnFocusChangeListener { _, focused -> capsule.isActivated = focused }
        input.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(text: CharSequence?, start: Int, count: Int, after: Int) = Unit
            override fun onTextChanged(text: CharSequence?, start: Int, before: Int, count: Int) = Unit
            override fun afterTextChanged(text: Editable?) = applyQuery()
        })
        clear.setOnClickListener { input.text.clear() }
        sort.setOnClickListener { ui.sortDialog() }
        filterButton.setOnClickListener { anchor ->
            val popup = android.widget.PopupMenu(this, anchor)
            for (option in HubFilter.values()) {
                popup.menu.add(0, option.ordinal, option.ordinal, option.label).isCheckable = true
            }
            popup.menu.setGroupCheckable(0, true, true)
            popup.menu.findItem(filter.ordinal).isChecked = true
            popup.setOnMenuItemClickListener { item ->
                filter = HubFilter.values()[item.itemId]
                applyQuery()
                true
            }
            popup.show()
        }
        applyQuery()
    }

    override fun onSaveInstanceState(state: Bundle) {
        super.onSaveInstanceState(state)
        state.putInt("hubFilter", filter.ordinal)
        state.putString("hubQuery", findViewById<EditText>(R.id.message_search_input).text.toString())
    }

    override fun onDestroy() {
        rows.onDestroy()
        super.onDestroy()
    }

    override fun onListItemClick(list: ListView, view: View, position: Int, id: Long) {
        val cursor = list.getItemAtPosition(position) as Cursor
        ui.openDetails(cursor.getString(cursor.getColumnIndexOrThrow(Station.CALL)))
    }
}

open class StationHelper(private val titleId: Int) : LoadingListActivity() {
    protected val targetCall by lazy { intent.dataString.orEmpty() }

    override fun onResume() {
        super.onResume()
        ui.setLongTitle(titleId, targetCall)
    }

    override fun onConfigurationChanged(configuration: Configuration) {
        super.onConfigurationChanged(configuration)
        ui.setLongTitle(titleId, targetCall)
    }

    protected fun setDetailContent(layout: Int, section: Int) {
        SectionNavigation.setContent(this, layout, section, ui, detail = true)
    }

    override fun onCreateOptionsMenu(menu: Menu): Boolean {
        menuInflater.inflate(R.menu.context_call, menu)
        TrackingToolbar.addTrackingAction(this, menu, ui)
        return true
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean {
        if (item.itemId == android.R.id.home) {
            finish()
            return true
        }
        return ui.callAction(item.itemId, targetCall)
    }
}

class StationActivity : StationHelper(R.string.app_sta) {
    private val database by lazy { StorageDatabase.open(this) }
    private val stations by lazy { StationListAdapter(this, prefs, prefs.getCallSsid(), targetCall, StationListAdapter.SSIDS) }
    private val posts by lazy { PostListAdapter(this, modernLog = true) }
    private var closed = false
    private val loader = LocationReceiver2(object : LocationReceiver2.Loader<Cursor> {
        override fun load(intent: Intent?) = database.getStaPosts(targetCall, "300").apply { count }
        override fun finish(result: Cursor) {
            if (closed) result.close() else posts.changeCursor(result)
        }
        override fun cancel(result: Cursor) = result.close()
    })

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setDetailContent(R.layout.stationactivity, R.id.hub)
        findViewById<TextView>(R.id.station_info_callsign).text = targetCall
        listView.setOnCreateContextMenuListener(this)
        onStartLoading()
        listAdapter = stations
        findViewById<ListView>(R.id.postlist).apply {
            emptyView = findViewById<View>(R.id.station_history_empty)
            adapter = posts
        }
        registerReceiver(loader, IntentFilter(AprsService.UPDATE))
        loader.startTask(null)
        for (id in listOf(R.id.map, R.id.qrzcom, R.id.aprsfi)) {
            findViewById<View>(id).setOnClickListener { ui.callAction(it.id, targetCall) }
        }
    }

    override fun onPrepareOptionsMenu(menu: Menu): Boolean {
        menu.findItem(R.id.details).isVisible = false
        menu.findItem(R.id.messagesclear).isVisible = false
        return true
    }

    override fun onListItemClick(list: ListView, view: View, position: Int, id: Long) {
        val call = (list.getItemAtPosition(position) as Cursor).getString(Station.COLUMN_CALL)
        if (targetCall == call) ui.trackOnMap(call)
        else {
            ui.openDetails(call)
            finish()
        }
    }

    override fun onDestroy() {
        closed = true
        unregisterReceiver(loader)
        stations.onDestroy()
        posts.changeCursor(null)
        super.onDestroy()
    }
}

class ConversationsActivity : LoadingListActivity(R.id.conversations) {
    private val conversations by lazy { ConversationListAdapter(this) }
    private var search: EditText? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        SectionNavigation.setContent(this, R.layout.conversations, R.id.conversations, ui)
        registerForContextMenu(listView)
        findViewById<View>(R.id.new_conversation).setOnClickListener { ui.openNewMessage() }
        onStartLoading()
        listAdapter = conversations
        setUpSearch(savedInstanceState?.getString("conversationSearch").orEmpty())
    }

    private fun setUpSearch(query: String) {
        val capsule = findViewById<View>(R.id.message_search_capsule)
        val input = findViewById<EditText>(R.id.message_search_input)
        val clear = findViewById<View>(R.id.message_search_clear)
        search = input
        input.setOnFocusChangeListener { _, focused -> capsule.isActivated = focused }
        input.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(text: CharSequence?, start: Int, count: Int, after: Int) = Unit
            override fun onTextChanged(text: CharSequence?, start: Int, before: Int, count: Int) = Unit
            override fun afterTextChanged(text: Editable?) {
                val filter = text?.toString().orEmpty()
                conversations.search(filter)
                clear.visibility = if (filter.isEmpty()) View.GONE else View.VISIBLE
                findViewById<TextView>(android.R.id.empty).setText(
                    if (filter.isBlank()) R.string.msg_empty_list else R.string.msg_search_empty)
            }
        })
        input.setOnEditorActionListener { _, action, _ ->
            if (action == EditorInfo.IME_ACTION_SEARCH) {
                val keyboard = getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
                keyboard.hideSoftInputFromWindow(input.windowToken, 0)
                input.clearFocus()
                true
            } else false
        }
        clear.setOnClickListener { input.text.clear() }
        input.setText(query)
        input.clearFocus()
    }

    override fun onSaveInstanceState(state: Bundle) {
        super.onSaveInstanceState(state)
        search?.text?.toString()?.takeIf { it.isNotEmpty() }?.let {
            state.putString("conversationSearch", it)
        }
    }

    override fun onResume() {
        super.onResume()
        conversations.reload()
    }

    override fun onDestroy() {
        conversations.onDestroy()
        super.onDestroy()
    }

    override fun onListItemClick(list: ListView, view: View, position: Int, id: Long) {
        ui.openMessaging((list.getItemAtPosition(position) as Cursor).getString(Message.COLUMN_CALL))
    }
}

@Suppress("DEPRECATION")
class MessageActivity : StationHelper(R.string.app_messages), TextWatcher {
    private val database by lazy { StorageDatabase.open(this) }
    private val messages by lazy { MessageListAdapter(this, prefs, targetCall) }
    private val input by lazy {
        findViewById<EditText>(R.id.msginput).apply {
            // Allow visual wrapping while retaining the single-line input type and IME Send action.
            maxLines = Int.MAX_VALUE
            setHorizontallyScrolling(false)
        }
    }
    private val send by lazy { findViewById<View>(R.id.msgsend) }
    private val count by lazy { findViewById(R.id.message_count) as TextView }
    private val recipient by lazy { findViewById(R.id.message_recipient) as EditText }
    private val avatar by lazy { findViewById<ImageView>(R.id.message_contact_avatar) }
    private val packetLimit by lazy { resources.getInteger(R.integer.aprs_message_limit) }
    private val composing get() = targetCall.isEmpty()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (composing) {
            setContentView(R.layout.message_act)
            actionBar?.setDisplayShowHomeEnabled(false)
            findViewById<View>(R.id.message_recipient_row).visibility = View.VISIBLE
            recipient.filters = arrayOf(InputFilter.AllCaps(), *recipient.filters)
            recipient.addTextChangedListener(this)
            recipient.setOnEditorActionListener { _, action, _ ->
                if (action == EditorInfo.IME_ACTION_NEXT) {
                    input.requestFocus()
                    true
                } else false
            }
            actionBar?.setDisplayHomeAsUpEnabled(true)
            window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE or
                WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE)
            if (savedInstanceState == null) recipient.requestFocus()
        } else {
            setDetailContent(R.layout.message_act, R.id.conversations)
            window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
            findViewById<View>(R.id.message_contact_header).visibility = View.VISIBLE
            findViewById<TextView>(R.id.message_contact_callsign).text = targetCall
            avatar.setOnClickListener { showContactPhotoOptions() }
            listView.setOnCreateContextMenuListener(this)
            onStartLoading()
            listAdapter = messages
        }
        input.addTextChangedListener(this)
        afterTextChanged(input.text)
        input.setOnEditorActionListener { _, action, event ->
            if (action == EditorInfo.IME_ACTION_SEND && event == null) {
                sendMessage(input.text.toString())
                true
            } else false
        }
        input.setOnKeyListener { _, key, event ->
            if (key == KeyEvent.KEYCODE_ENTER && event.action == KeyEvent.ACTION_DOWN) {
                sendMessage(input.text.toString())
                true
            } else false
        }
        send.setOnClickListener { sendMessage(input.text.toString()) }
        if (!composing && savedInstanceState == null) intent.getStringExtra("message")?.let { sendMessage(it) }
    }

    override fun onResume() {
        super.onResume()
        if (composing) {
            setTitle(R.string.msg_new_conversation)
        } else {
            setThreadTitle()
            MessageAvatars.bind(avatar, targetCall)
            ServiceNotifier.cancelMessage(this, targetCall)
            messages.setThreadVisible(true)
        }
    }

    override fun onConfigurationChanged(configuration: Configuration) {
        super.onConfigurationChanged(configuration)
        if (composing) setTitle(R.string.msg_new_conversation) else setThreadTitle()
    }

    private fun setThreadTitle() {
        setTitle(R.string.app_messages)
        actionBar?.subtitle = null
    }

    private fun showContactPhotoOptions() {
        val sources = listOf(
            Triple(R.string.msg_choose_contact_photo, PICK_CONTACT_PHOTO, Intent(Intent.ACTION_PICK, Contacts.CONTENT_URI)),
            Triple(R.string.msg_choose_gallery_photo, PICK_GALLERY_PHOTO, Intent(Intent.ACTION_GET_CONTENT).apply {
                type = "image/*"
                addCategory(Intent.CATEGORY_OPENABLE)
            }),
            Triple(R.string.msg_take_avatar_photo, TAKE_AVATAR_PHOTO, Intent(MediaStore.ACTION_IMAGE_CAPTURE))
        )
        val options = sources.map { getString(it.first) }.toMutableList()
        if (MessageAvatars.photo(this, targetCall) != null) options.add(getString(R.string.msg_remove_contact_photo))
        AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme).setTitle(R.string.msg_contact_photo)
            .setItems(options.toTypedArray()) { _, which ->
                val source = sources.getOrNull(which)
                if (source == null) {
                    MessageAvatars.clear(this, targetCall)
                    MessageAvatars.bind(avatar, targetCall)
                } else {
                    try {
                        startActivityForResult(source.third, source.second)
                    } catch (_: ActivityNotFoundException) {
                        Toast.makeText(this, R.string.msg_photo_app_unavailable, Toast.LENGTH_SHORT).show()
                    }
                }
            }.show()
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (composing || resultCode != RESULT_OK) return
        val saved = try {
            when (requestCode) {
                PICK_CONTACT_PHOTO -> data?.data?.let { MessageAvatars.saveContactPhoto(this, targetCall, it) }
                PICK_GALLERY_PHOTO -> data?.data?.let { MessageAvatars.saveGalleryPhoto(this, targetCall, it) }
                TAKE_AVATAR_PHOTO -> data?.getParcelableExtra<Bitmap>("data")
                    ?.let { MessageAvatars.savePhoto(this, targetCall, it) }
                else -> return
            } == true
        } catch (_: SecurityException) {
            false
        } catch (_: IOException) {
            false
        }
        if (saved) MessageAvatars.bind(avatar, targetCall)
        else Toast.makeText(this, R.string.msg_contact_photo_unavailable, Toast.LENGTH_SHORT).show()
    }

    private companion object {
        const val PICK_CONTACT_PHOTO = 310
        const val PICK_GALLERY_PHOTO = 311
        const val TAKE_AVATAR_PHOTO = 312
    }

    override fun onPause() {
        if (!composing) messages.setThreadVisible(false)
        super.onPause()
    }

    override fun onDestroy() {
        if (!composing) messages.onDestroy()
        super.onDestroy()
    }

    override fun onCreateOptionsMenu(menu: Menu): Boolean =
        !composing && super.onCreateOptionsMenu(menu)

    override fun onPrepareOptionsMenu(menu: Menu): Boolean {
        menu.findItem(R.id.message)?.isVisible = false
        return true
    }

    override fun onCreateContextMenu(menu: ContextMenu, view: View, info: ContextMenu.ContextMenuInfo?) {
        val cursor = ui.cursor(info) ?: return
        val incoming = cursor.getInt(Message.COLUMN_TYPE) == Message.TYPE_INCOMING
        menuInflater.inflate(R.menu.context_msg, menu)
        menu.setGroupVisible(R.id.msg_menu_out, !incoming)
        menu.findItem(R.id.abort).isVisible = cursor.getInt(Message.COLUMN_TYPE) == Message.TYPE_OUT_NEW
        menu.setHeaderTitle(getString(if (incoming) R.string.msg_from else R.string.msg_to,
            cursor.getString(Message.COLUMN_CALL)))
    }

    override fun onContextItemSelected(item: MenuItem): Boolean {
        val cursor = ui.cursor(item.menuInfo) ?: return false
        val type = cursor.getInt(Message.COLUMN_TYPE)
        val id = cursor.getLong(0)
        when (item.itemId) {
            R.id.copy -> (getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager)
                .setText(cursor.getString(Message.COLUMN_TEXT))
            R.id.abort -> if (type == Message.TYPE_OUT_NEW) {
                database.updateMessageType(id, Message.TYPE_OUT_ABORTED)
                sendBroadcast(AprsService.MSG_PRIV_INTENT)
            }
            R.id.resend -> if (type != Message.TYPE_INCOMING) {
                database.updateMessage(id, ContentValues().apply {
                    put(Message.TYPE, Message.TYPE_OUT_NEW)
                    put(Message.RETRYCNT, 0)
                    put(Message.TS, System.currentTimeMillis())
                })
                sendBroadcast(AprsService.MSG_TX_PRIV_INTENT)
            }
            else -> return false
        }
        return true
    }

    private fun sendMessage(text: String) {
        if (text.isEmpty()) return
        val destination = if (composing) recipient.text.toString() else targetCall
        if (destination.isEmpty()) {
            recipient.requestFocus()
            return
        }
        val parts = MessagePacketParts.split(text, packetLimit)
        database.queueOutgoingMessage(destination, parts, !prefs.getBoolean("p.msgidoff", false))
        input.text.clear()
        ui.sendMessageBroadcast(destination, text)
        sendBroadcast(AprsService.MSG_PRIV_INTENT)
        if (!AprsService.running) Toast.makeText(this, R.string.msg_stored_offline, Toast.LENGTH_SHORT).show()
        if (composing) {
            ui.openMessaging(destination)
            finish()
        }
    }

    override fun afterTextChanged(text: Editable?) {
        send.isEnabled = input.text.isNotEmpty() && (!composing || recipient.text.isNotEmpty())
        send.alpha = if (send.isEnabled) 1f else 0.38f
        val draft = input.text.toString()
        val parts = MessagePacketParts.split(draft, packetLimit).size
        count.text = if (parts == 1) {
            getString(R.string.msg_character_count, draft.toByteArray(Charsets.UTF_8).size, packetLimit)
        } else {
            resources.getQuantityString(R.plurals.msg_packet_count, parts, parts)
        }
    }
    override fun beforeTextChanged(text: CharSequence?, start: Int, count: Int, after: Int) {}
    override fun onTextChanged(text: CharSequence?, start: Int, before: Int, count: Int) {}
}
