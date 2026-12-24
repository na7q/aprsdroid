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
import android.provider.Settings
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
import android.view.ViewTreeObserver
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
    protected fun onContentViewLoaded() {
        registerForContextMenu(listView)
    }

    override fun onResume() {
        super.onResume()
        ui.checkConfig()
        ui.makeLaunchActivity(launchName)
        registerAppReceiver(mic, IntentFilter(AprsService.MICLEVEL))
    }

    override fun onPause() {
        unregisterReceiver(mic)
        super.onPause()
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
        PacketUpdates.subscribe(loader)
        loader.startTask(null)
    }

    override fun onPause() {
        resumed = false
        PacketUpdates.unsubscribe(loader)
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
        StationListAdapter(this, prefs, call, call, StationListAdapter.NEIGHBORS, ui::openDetails)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        SectionNavigation.setContent(this, R.layout.hub_feed, R.id.hub, ui)
        onStartLoading()
        val input = findViewById<EditText>(R.id.message_search_input)
        val clear = findViewById<View>(R.id.message_search_clear)
        val capsule = findViewById<View>(R.id.message_search_capsule)
        val empty = findViewById<TextView>(android.R.id.empty)
        val sort = findViewById<TextView>(R.id.hub_sort)
        findViewById<View>(R.id.hub_time).setOnClickListener { ui.ageDialog() }
        val sendStatus = findViewById<View>(R.id.hub_send_status)
        sendStatus.setOnClickListener { showStatusComposer(this) }
        val filterButton = findViewById<TextView>(R.id.hub_filter)
        filter = HubFilter.values().getOrElse(savedInstanceState?.getInt("hubFilter") ?: 0) { HubFilter.ALL }
        input.setText(savedInstanceState?.getString("hubQuery").orEmpty())
        listAdapter = rows
        listView.setOnItemLongClickListener { list, _, position, _ ->
            val row = list.getItemAtPosition(position) as? Cursor ?: return@setOnItemLongClickListener false
            val call = StorageDatabase.cursor2call(row) ?: return@setOnItemLongClickListener false
            val menu = android.widget.PopupMenu(this, list).apply { inflate(R.menu.context_call) }.menu
            val actions = List(menu.size()) { menu.getItem(it) }.filter { it.isVisible }
            AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
                .setTitle(call)
                .setItems(actions.map { it.title }.toTypedArray()) { _, which ->
                    ui.callAction(actions[which].itemId, call)
                }
                .setNegativeButton(android.R.string.cancel, null)
                .show()
            true
        }

        fun applyQuery() {
            val query = input.text.toString().trim()
            val messages = filter == HubFilter.HEARD_MESSAGES
            val statuses = filter == HubFilter.STATUSES
            empty.setText(when {
                statuses -> if (query.isEmpty()) R.string.hub_statuses_empty else R.string.hub_statuses_no_results
                messages -> if (query.isEmpty()) R.string.hub_heard_empty else R.string.hub_heard_no_results
                query.isNotEmpty() -> R.string.hub_no_results
                else -> R.string.hub_no_stations
            })
            input.setHint(when {
                statuses -> R.string.hub_statuses_search_hint
                messages -> R.string.hub_heard_search_hint
                else -> R.string.hub_search_hint
            })
            sort.visibility = if (messages) View.GONE else View.VISIBLE
            sendStatus.visibility = if (statuses) View.VISIBLE else View.GONE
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
        sort.setOnClickListener {
            if (filter == HubFilter.STATUSES) {
                val choices = arrayOf(getString(R.string.sort_newest), getString(R.string.hub_sort_oldest))
                val selected = if (prefs.getBoolean("sort_status_oldest", false)) 1 else 0
                AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme).setTitle(R.string.p_sortby)
                    .setSingleChoiceItems(choices, selected) { dialog, option ->
                        prefs.setBoolean("sort_status_oldest", option == 1)
                        rows.reload()
                        dialog.dismiss()
                    }.show()
            } else {
                ui.sortDialog()
            }
        }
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
        val call = cursor.getString(cursor.getColumnIndexOrThrow(Station.CALL))
        if (!rows.toggleWeather(call)) ui.openDetails(call)
    }
}

open class StationHelper(private val titleId: Int) : LoadingListActivity() {
    protected open val targetCall by lazy { intent.dataString.orEmpty() }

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
        PacketUpdates.subscribe(loader)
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
        PacketUpdates.unsubscribe(loader)
        stations.onDestroy()
        posts.changeCursor(null)
        super.onDestroy()
    }
}

class ConversationsActivity : LoadingListActivity(R.id.conversations) {
    private val swipeList get() = listView as SwipeActionList
    private val conversations by lazy { ConversationListAdapter(this, swipeList, ::confirmDeleteThread) }
    private var search: EditText? = null
    private var filterIndex = 0

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        SectionNavigation.setContent(this, R.layout.conversations, R.id.conversations, ui)
        listView.setOnItemLongClickListener { list, _, position, _ ->
            val row = list.getItemAtPosition(position) as? Cursor ?: return@setOnItemLongClickListener false
            showThreadActions(row)
            true
        }
        findViewById<View>(R.id.new_conversation).setOnClickListener {
            ui.openNewMessage(MessageKind.fromId(filterIndex - 1))
        }
        onStartLoading()
        listAdapter = conversations
        setUpSearch(savedInstanceState?.getString("conversationSearch").orEmpty())
        val filters = listOf(R.id.message_filter_all, R.id.message_filter_direct, R.id.message_filter_groups,
            R.id.message_filter_bulletins).map { findViewById<TextView>(it) }
        val labels = filters.map { it.text }
        SectionNavigation.observeUnreadCounts(filters.first()) { counts ->
            for ((index, button) in filters.withIndex()) {
                val unread = if (index == 0) counts.values.sum()
                    else counts[MessageKind.fromId(index - 1)] ?: 0
                val label = labels[index]
                button.text = if (unread == 0) label else getString(R.string.msg_filter_unread, label,
                    SectionNavigation.unreadBadgeText(this, unread))
                button.contentDescription = if (unread == 0) null else getString(R.string.section_messages_unread,
                    label, resources.getQuantityString(R.plurals.msg_unread_count, unread, unread))
            }
        }
        val manage = findViewById<View>(R.id.message_manage_groups)
        val bulletins = findViewById<android.widget.Switch>(R.id.message_receive_bulletins)
        bulletins.isChecked = prefs.getBoolean(MessageBulletins.APRS_IS_PREFERENCE, false)
        bulletins.setOnCheckedChangeListener { _, checked ->
            prefs.prefs.edit().putBoolean(MessageBulletins.APRS_IS_PREFERENCE, checked).apply()
            if (AprsService.running) Toast.makeText(this, R.string.msg_bulletin_reconnect, Toast.LENGTH_SHORT).show()
        }
        fun select(index: Int) {
            filterIndex = index
            swipeList.closeSwipe()
            invalidateOptionsMenu()
            filters.forEachIndexed { position, button -> button.isSelected = position == index }
            manage.visibility = if (index == 2) View.VISIBLE else View.GONE
            bulletins.visibility = if (index == 3) View.VISIBLE else View.GONE
            conversations.filterKind(if (index == 0) null else MessageKind.fromId(index - 1))
            updateEmpty()
        }
        for ((index, button) in filters.withIndex()) button.setOnClickListener { select(index) }
        manage.setOnClickListener { editFollowedGroups() }
        select(savedInstanceState?.getInt("conversationFilter") ?: 0)
    }

    private fun updateEmpty() {
        findViewById<TextView>(android.R.id.empty).setText(when {
            search?.text?.isNotBlank() == true -> R.string.msg_search_empty
            filterIndex == 2 -> R.string.msg_empty_groups
            filterIndex == 3 -> R.string.msg_empty_bulletins
            else -> R.string.msg_empty_list
        })
    }

    private fun editFollowedGroups() {
        val editor = EditText(this).apply {
            setSingleLine()
            filters = arrayOf(InputFilter.AllCaps())
            setHint(R.string.msg_follow_groups_hint)
            setText(MessageGroups.followed(prefs).sorted().joinToString(", "))
            setSelection(text.length)
        }
        val form = android.widget.FrameLayout(this).apply {
            val inset = (24 * resources.displayMetrics.density).toInt()
            setPadding(inset, 0, inset, 0)
            addView(editor)
        }
        val dialog = AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
            .setTitle(R.string.msg_follow_groups)
            .setMessage(R.string.msg_follow_groups_help)
            .setView(form)
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(android.R.string.ok, null)
            .show()
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
            val groups = editor.text.split(',').map(MessageGroups::normalize).filter(String::isNotEmpty).toSet()
            if (groups.all(MessageGroups::isValid)) {
                MessageGroups.save(prefs, groups)
                dialog.dismiss()
            } else editor.error = getString(R.string.msg_group_invalid)
        }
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
                swipeList.closeSwipe()
                conversations.search(filter)
                clear.visibility = if (filter.isEmpty()) View.GONE else View.VISIBLE
                updateEmpty()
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
        state.putInt("conversationFilter", filterIndex)
        search?.text?.toString()?.takeIf { it.isNotEmpty() }?.let {
            state.putString("conversationSearch", it)
        }
    }

    override fun onResume() {
        super.onResume()
        conversations.reload()
    }

    override fun onPause() {
        swipeList.resetSwipe()
        super.onPause()
    }

    override fun onDestroy() {
        conversations.onDestroy()
        super.onDestroy()
    }

    private fun showThreadActions(row: Cursor) {
        swipeList.closeSwipe()
        val call = row.getString(Message.COLUMN_CALL)
        val kind = MessageKind.fromId(row.getInt(Message.COLUMN_KIND))
        val actions = mutableListOf<Pair<Int, () -> Unit>>()
        if (kind == MessageKind.DIRECT) {
            val stationActions = listOf(
                R.string.app_sta to R.id.details,
                R.string.app_messages to R.id.message,
                R.string.sta_map to R.id.map,
                R.string.sta_extmap to R.id.extmap,
                R.string.sta_aprsfi to R.id.aprsfi,
                R.string.sta_qrzcom to R.id.qrzcom,
                R.string.export_log to R.id.sta_export
            )
            for ((label, id) in stationActions) {
                val action: () -> Unit = { ui.callAction(id, call) }
                actions.add(label to action)
            }
            if (ServiceNotifier.canPopOut(prefs.prefs)) {
                val preview = if (row.getInt(Message.COLUMN_TYPE) == Message.TYPE_INCOMING)
                    row.getString(Message.COLUMN_TEXT) else getString(R.string.msg_bubble_direct_conversation)
                actions.add(R.string.msg_bubble_pop_out to { popOutThread(call, preview) })
            }
        }
        actions.add(R.string.msg_delete to { confirmDeleteThread(call, kind) })
        AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
            .setTitle(call)
            .setItems(actions.map { getString(it.first) }.toTypedArray()) { _, which -> actions[which].second() }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun popOutThread(call: String, preview: String) {
        if (!ServiceNotifier.popOut(this, prefs.prefs, call, preview)) {
            Toast.makeText(this, R.string.msg_bubble_pop_out_unavailable, Toast.LENGTH_SHORT).show()
            return
        }
        // Posting the notification and Android accepting it as a bubble are separate events.
        listView.postDelayed({
            if (!isFinishing && !isDestroyed && hasWindowFocus() && !ServiceNotifier.isBubbled(this, call)) {
                AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
                    .setTitle(R.string.msg_bubble_pop_out)
                    .setMessage(R.string.msg_bubble_first_pop_out)
                    .setNegativeButton(android.R.string.ok, null)
                    .setPositiveButton(R.string.msg_bubble_open_settings) { _, _ ->
                        val settings = Intent(Settings.ACTION_APP_NOTIFICATION_BUBBLE_SETTINGS)
                            .putExtra(Settings.EXTRA_APP_PACKAGE, packageName)
                        try {
                            startActivity(settings)
                        } catch (_: ActivityNotFoundException) {
                            Toast.makeText(this, R.string.msg_bubble_settings_unavailable, Toast.LENGTH_LONG).show()
                        }
                    }.show()
            }
        }, 750L)
    }

    override fun onPrepareOptionsMenu(menu: Menu): Boolean {
        menu.findItem(R.id.delete_all_bulletins)?.isVisible = filterIndex == 3
        return super.onPrepareOptionsMenu(menu)
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean {
        if (item.itemId != R.id.delete_all_bulletins) return super.onOptionsItemSelected(item)
        confirmDeleteAllBulletins()
        return true
    }

    private fun confirmDeleteAllBulletins() {
        LocationReceiver2(object : LocationReceiver2.Loader<Pair<Int, Long>> {
            override fun load(intent: Intent?) = StorageDatabase.open(this@ConversationsActivity).bulletinDeletionSnapshot()

            override fun finish(result: Pair<Int, Long>) {
                if (isFinishing || isDestroyed || filterIndex != 3) return
                val (count, throughId) = result
                if (count == 0) {
                    Toast.makeText(this@ConversationsActivity, R.string.msg_no_bulletins_to_delete, Toast.LENGTH_SHORT).show()
                    return
                }
                AlertDialog.Builder(this@ConversationsActivity, R.style.RoundedAlertDialogTheme)
                    .setTitle(R.string.msg_delete_all_bulletins)
                    .setMessage(resources.getQuantityString(R.plurals.msg_delete_all_bulletins_confirm, count, count))
                    .setNegativeButton(android.R.string.cancel, null)
                    .setPositiveButton(R.string.msg_delete) { _, _ ->
                        swipeList.closeSwipe()
                        ui.editDatabase(AprsService.MSG_PRIV_INTENT) { it.deleteBulletins(throughId) }
                    }.show()
            }

            override fun cancel(result: Pair<Int, Long>) = Unit
        }).startTask(null)
    }

    private fun confirmDeleteThread(call: String, kind: MessageKind) {
        val bulletin = kind == MessageKind.BULLETIN
        AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
            .setTitle(if (bulletin) R.string.msg_delete_bulletin_thread else R.string.msg_delete_thread)
            .setMessage(getString(if (bulletin) R.string.msg_delete_bulletin_thread_confirm
                else R.string.msg_delete_thread_confirm, call))
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(R.string.msg_delete) { _, _ ->
                ServiceNotifier.cancelMessage(this, call, kind)
                ui.editDatabase(AprsService.MSG_PRIV_INTENT) { it.deleteMessages(call, kind) }
            }.show()
    }

    override fun onListItemClick(list: ListView, view: View, position: Int, id: Long) {
        val row = list.getItemAtPosition(position) as Cursor
        swipeList.closeSwipe()
        ui.openMessaging(row.getString(Message.COLUMN_CALL), MessageKind.fromId(row.getInt(Message.COLUMN_KIND)))
    }
}

@Suppress("DEPRECATION")
open class MessageActivity : StationHelper(R.string.app_messages), TextWatcher {
    protected open val bubbleThread = false
    private val database by lazy { StorageDatabase.open(this) }
    private lateinit var messages: MessageListAdapter
    private var selectedBubbleCall: String? = null
    private var bubbleDrafts = Bundle()
    override val targetCall get() = selectedBubbleCall ?: super.targetCall
    private var messageKind = MessageKind.DIRECT
    private var broadcastRepeat = BroadcastRepeat()
    private var customRepeatTiming = false
    private val groupMessage get() = messageKind == MessageKind.GROUP
    private val bulletinMessage get() = messageKind == MessageKind.BULLETIN
    private val bulletinDigiPath by lazy { findViewById<EditText>(R.id.message_bulletin_digi_path) }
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
    private val repeatButton by lazy {
        findViewById<TextView>(if (composing) R.id.message_composer_repeat else R.id.message_thread_repeat)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (bubbleThread) {
            selectedBubbleCall = savedInstanceState?.getString("bubble.selected_call")
            bubbleDrafts = savedInstanceState?.getBundle("bubble.drafts") ?: Bundle()
        }
        messageKind = MessageKind.fromId(savedInstanceState?.getInt(MessageKind.EXTRA)
            ?: intent.getIntExtra(MessageKind.EXTRA,
                if (intent.getBooleanExtra(MessageGroups.EXTRA_GROUP, false)) MessageKind.GROUP.id
                else MessageKind.DIRECT.id))
        val savedRepeat = savedInstanceState?.getIntArray("broadcast_repeat")
        if (savedRepeat != null) {
            broadcastRepeat = BroadcastRepeat.restore(savedRepeat)
            customRepeatTiming = savedInstanceState.getBoolean("custom_repeat_timing")
        } else {
            loadRepeatChoice()
        }
        if (composing) {
            setContentView(R.layout.message_act)
            actionBar?.setDisplayShowHomeEnabled(false)
            findViewById<View>(R.id.message_recipient_row).visibility = View.VISIBLE
            recipient.filters = arrayOf(InputFilter.AllCaps(), *recipient.filters)
            bulletinDigiPath.filters = arrayOf(InputFilter.AllCaps())
            recipient.addTextChangedListener(this)
            findViewById<View>(R.id.message_type_direct).setOnClickListener { selectType(MessageKind.DIRECT) }
            findViewById<View>(R.id.message_type_group).setOnClickListener { selectType(MessageKind.GROUP) }
            findViewById<View>(R.id.message_type_bulletin).setOnClickListener { selectType(MessageKind.BULLETIN) }
            val groups = MessageGroups.followed(prefs).sorted()
            findViewById<View>(R.id.message_pick_group).setOnClickListener {
                AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme).setTitle(R.string.msg_follow_groups)
                    .setItems(groups.toTypedArray()) { _, index -> recipient.setText(groups[index]) }.show()
            }
            selectType(messageKind)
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
            if (bubbleThread) {
                setContentView(R.layout.message_act)
                actionBar?.hide()
            } else {
                setDetailContent(R.layout.message_act, R.id.conversations)
            }
            window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
            findViewById<View>(R.id.message_contact_header).visibility = View.VISIBLE
            findViewById<TextView>(R.id.message_contact_callsign).text =
                when (messageKind) {
                    MessageKind.DIRECT -> targetCall
                    MessageKind.GROUP -> getString(R.string.msg_group_title, targetCall)
                    MessageKind.BULLETIN -> getString(R.string.msg_bulletin_title, targetCall)
                }
            if (messageKind != MessageKind.DIRECT) {
                avatar.setImageResource(if (bulletinMessage) R.drawable.message_bulletin_icon
                    else R.drawable.message_group_icon)
                avatar.setBackgroundResource(R.drawable.new_chat_button_background)
                avatar.contentDescription = getString(if (bulletinMessage) R.string.msg_type_bulletin
                    else R.string.msg_type_group)
                if (bulletinMessage && !MessageBulletins.isNumbered(targetCall)) {
                    findViewById<View>(R.id.buttonlayout).visibility = View.GONE
                }
            } else avatar.setOnClickListener { showContactPhotoOptions() }
            listView.setOnCreateContextMenuListener(this)
            attachThread()
        }
        repeatButton.setOnClickListener {
            showBroadcastRepeatSettings(this, prefs, broadcastRepeat, messageKind, customRepeatTiming) { repeat, custom ->
                broadcastRepeat = repeat
                customRepeatTiming = custom
            }
        }
        updateScheduleButtonVisibility()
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
        if (!composing && savedInstanceState == null) intent.getStringExtra("message")?.takeUnless { bulletinMessage }?.let { sendMessage(it) }
    }

    private val visibleReceiptListener = ViewTreeObserver.OnPreDrawListener {
        messages.reportVisibleReceipts(listView)
        true
    }

    private fun attachThread() {
        listView.viewTreeObserver.removeOnPreDrawListener(visibleReceiptListener)
        listView.viewTreeObserver.addOnPreDrawListener(visibleReceiptListener)
        onStartLoading()
        messages = MessageListAdapter(this, prefs, targetCall, messageKind)
        listAdapter = messages
    }

    protected fun switchBubbleThread(call: String) {
        bubbleDrafts.putString(targetCall, input.text.toString())
        messages.setThreadVisible(false)
        messages.onDestroy()
        selectedBubbleCall = call
        loadRepeatChoice()
        findViewById<TextView>(R.id.message_contact_callsign).text = call
        MessageAvatars.bind(avatar, call)
        input.setText(bubbleDrafts.getString(call).orEmpty())
        input.setSelection(input.length())
        attachThread()
        messages.setThreadVisible(true)
    }

    override fun onResume() {
        super.onResume()
        if (composing) {
            setTitle(R.string.msg_new_conversation)
        } else {
            setThreadTitle()
            if (messageKind == MessageKind.DIRECT) MessageAvatars.bind(avatar, targetCall)
            if (!bubbleThread) ServiceNotifier.cancelMessage(this, targetCall, messageKind)
            messages.setThreadVisible(true)
        }
    }

    override fun onConfigurationChanged(configuration: Configuration) {
        super.onConfigurationChanged(configuration)
        if (composing) setTitle(R.string.msg_new_conversation) else setThreadTitle()
    }

    override fun onSaveInstanceState(state: Bundle) {
        super.onSaveInstanceState(state)
        state.putInt(MessageKind.EXTRA, messageKind.id)
        if (bubbleThread) {
            state.putString("bubble.selected_call", selectedBubbleCall)
            state.putBundle("bubble.drafts", bubbleDrafts)
        }
        state.putIntArray("broadcast_repeat", broadcastRepeat.state())
        state.putBoolean("custom_repeat_timing", customRepeatTiming)
    }

    private fun loadRepeatChoice() {
        val (repeat, custom) = loadComposerRepeat(messageKind, prefs)
        broadcastRepeat = repeat
        customRepeatTiming = custom
    }

    private fun selectType(kind: MessageKind) {
        if (kind != messageKind) {
            messageKind = kind
            loadRepeatChoice()
        }
        updateScheduleButtonVisibility()
        findViewById<View>(R.id.message_type_direct).isSelected = kind == MessageKind.DIRECT
        findViewById<View>(R.id.message_type_group).isSelected = groupMessage
        findViewById<View>(R.id.message_type_bulletin).isSelected = bulletinMessage
        findViewById<View>(R.id.message_group_help).visibility = if (groupMessage) View.VISIBLE else View.GONE
        val bulletinVisibility = if (bulletinMessage) View.VISIBLE else View.GONE
        findViewById<View>(R.id.message_bulletin_help).visibility = bulletinVisibility
        bulletinDigiPath.visibility = bulletinVisibility
        findViewById<View>(R.id.message_pick_group).visibility =
            if (groupMessage && MessageGroups.followed(prefs).isNotEmpty()) View.VISIBLE else View.GONE
        recipient.setHint(when (kind) {
            MessageKind.DIRECT -> R.string.p_callsign
            MessageKind.GROUP -> R.string.msg_group_name
            MessageKind.BULLETIN -> R.string.msg_bulletin_address
        })
        recipient.error = null
        afterTextChanged(input.text)
    }

    private fun updateScheduleButtonVisibility() {
        repeatButton.visibility = if (composing || messageKind == MessageKind.DIRECT) View.VISIBLE else View.GONE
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
        if (!composing) {
            listView.viewTreeObserver.removeOnPreDrawListener(visibleReceiptListener)
            messages.onDestroy()
        }
        super.onDestroy()
    }

    override fun onCreateOptionsMenu(menu: Menu): Boolean =
        !composing && super.onCreateOptionsMenu(menu)

    override fun onPrepareOptionsMenu(menu: Menu): Boolean {
        if (messageKind != MessageKind.DIRECT) {
            menu.setGroupVisible(R.id.menu_context_call, false)
            menu.findItem(R.id.messagesclear)?.isVisible = true
        } else menu.findItem(R.id.message)?.isVisible = false
        return true
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean {
        if (messageKind != MessageKind.DIRECT && item.itemId == R.id.messagesclear) {
            AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
                .setTitle(R.string.app_messages_clear)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(android.R.string.ok) { _, _ ->
                    database.deleteMessages(targetCall, messageKind)
                    sendBroadcast(AprsService.MSG_PRIV_INTENT)
                }.show()
            return true
        }
        return super.onOptionsItemSelected(item)
    }

    override fun onCreateContextMenu(menu: ContextMenu, view: View, info: ContextMenu.ContextMenuInfo?) {
        val cursor = ui.cursor(info) ?: return
        val incoming = cursor.getInt(Message.COLUMN_TYPE) == Message.TYPE_INCOMING
        menuInflater.inflate(R.menu.context_msg, menu)
        if (bulletinMessage) {
            val id = cursor.getLong(0)
            menu.add(R.string.msg_delete_bulletin).setOnMenuItemClickListener {
                AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
                    .setTitle(R.string.msg_delete_bulletin)
                    .setMessage(R.string.msg_delete_bulletin_confirm)
                    .setNegativeButton(android.R.string.cancel, null)
                    .setPositiveButton(R.string.msg_delete) { _, _ ->
                        ui.editDatabase(AprsService.MSG_PRIV_INTENT) { it.deleteBulletin(id) }
                    }.show()
                true
            }
        }
        menu.setGroupVisible(R.id.msg_menu_out, !incoming)
        val pending = cursor.getInt(Message.COLUMN_TYPE) == Message.TYPE_OUT_NEW
        menu.findItem(R.id.abort).isVisible = pending
        if (bulletinMessage && pending && cursor.getInt(Message.COLUMN_RETRYCNT) > 0) {
            menu.findItem(R.id.abort).setTitle(R.string.msg_stop_repeating)
        }
        menu.setHeaderTitle(getString(if (incoming) R.string.msg_from else R.string.msg_to,
            cursor.getString(if (incoming && messageKind != MessageKind.DIRECT) Message.COLUMN_SENDER else Message.COLUMN_CALL)))
    }

    override fun onContextItemSelected(item: MenuItem): Boolean {
        val cursor = ui.cursor(item.menuInfo) ?: return false
        val type = cursor.getInt(Message.COLUMN_TYPE)
        val id = cursor.getLong(0)
        val multipart = cursor.getColumnIndex(Message.MULTIPART_ID)
        if (multipart >= 0 && !cursor.isNull(multipart) &&
            (item.itemId == R.id.abort || item.itemId == R.id.resend)) {
            database.updateMultipartMessage(id, resend = item.itemId == R.id.resend)
            sendBroadcast(AprsService.MSG_TX_PRIV_INTENT)
            sendBroadcast(AprsService.MSG_PRIV_INTENT)
            return true
        }
        when (item.itemId) {
            R.id.copy -> (getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager)
                .setText(cursor.getString(Message.COLUMN_TEXT))
            R.id.abort -> if (type == Message.TYPE_OUT_NEW) {
                if (bulletinMessage && cursor.getInt(Message.COLUMN_RETRYCNT) > 0) {
                    database.updateMessage(id, ContentValues().apply {
                        put(Message.TYPE, Message.TYPE_OUT_ACKED)
                        put(Message.REPEAT_MODE, BroadcastRepeat.Mode.OFF.ordinal)
                        put(Message.REPEAT_EXTRA, 0)
                    })
                    sendBroadcast(AprsService.MSG_TX_PRIV_INTENT)
                } else {
                    database.updateMessageType(id, Message.TYPE_OUT_ABORTED)
                }
                sendBroadcast(AprsService.MSG_PRIV_INTENT)
            }
            R.id.resend -> if (type != Message.TYPE_INCOMING) {
                database.updateMessage(id, ContentValues().apply {
                    put(Message.TYPE, Message.TYPE_OUT_NEW)
                    put(Message.RETRYCNT, 0)
                    if (messageKind != MessageKind.DIRECT) put(Message.REPEAT_END, 0)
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
        val destination = when {
            !composing -> targetCall
            bulletinMessage -> MessageGroups.normalize(recipient.text.toString())
                .ifEmpty { MessageBulletins.DEFAULT_ADDRESS }
            groupMessage -> MessageGroups.normalize(recipient.text.toString())
            else -> recipient.text.toString()
        }
        if (destination.isEmpty()) {
            recipient.requestFocus()
            return
        }
        if (groupMessage && !MessageGroups.isValid(destination)) {
            recipient.error = getString(R.string.msg_group_invalid)
            return
        }
        if (bulletinMessage && !MessageBulletins.isNumbered(destination)) {
            if (composing) recipient.error = getString(R.string.msg_bulletin_invalid)
            return
        }
        val parts = if (bulletinMessage) {
            if (text.toByteArray(Charsets.UTF_8).size > packetLimit) return
            listOf(text)
        } else messageParts(destination, text) ?: run {
            input.error = getString(R.string.msg_sms_split_invalid)
            return
        }
        val pathOverride = if (composing && bulletinMessage) {
            val normalized = MessageBulletins.normalizeDigiPath(bulletinDigiPath.text.toString())
            if (normalized == null) {
                bulletinDigiPath.error = getString(R.string.msg_bulletin_digi_path_invalid)
                bulletinDigiPath.requestFocus()
                return
            }
            normalized.takeIf { it.isNotEmpty() }
        } else null
        if (!database.queueOutgoingMessage(destination, parts, !prefs.getBoolean("p.msgidoff", false),
                messageKind, broadcastRepeat, pathOverride)) {
            input.error = getString(R.string.msg_read_id_unavailable)
            return
        }
        loadRepeatChoice()
        if (groupMessage && composing) {
            MessageGroups.save(prefs, MessageGroups.followed(prefs) + destination)
        }
        input.text.clear()
        OutgoingMessages.announce(this, prefs, destination, text)
        if (!AprsService.running) Toast.makeText(this, R.string.msg_stored_offline, Toast.LENGTH_SHORT).show()
        if (composing) {
            ui.openMessaging(destination, messageKind)
            finish()
        }
    }

    private fun messageParts(destination: String, text: String): List<String>? =
        MessagePacketParts.splitFor(destination, text, packetLimit,
            messageKind == MessageKind.DIRECT && prefs.getBoolean("p.sms_repeat_route", true))

    override fun afterTextChanged(text: Editable?) {
        val draft = input.text.toString()
        val bytes = draft.toByteArray(Charsets.UTF_8).size
        val destination = if (composing) recipient.text.toString() else targetCall
        val parts = if (bulletinMessage) 1 else messageParts(destination, draft)?.size
        val overLimit = (bulletinMessage && bytes > packetLimit) || parts == null
        send.isEnabled = draft.isNotEmpty() && !overLimit &&
            (!composing || bulletinMessage || recipient.text.isNotEmpty())
        send.alpha = if (send.isEnabled) 1f else 0.38f
        count.setTextColor(if (overLimit) 0xFFFF9999.toInt() else 0xFFB4BECF.toInt())
        count.text = if (parts == null) {
            getString(R.string.msg_sms_split_invalid)
        } else if (parts == 1) {
            getString(R.string.msg_character_count, bytes, packetLimit)
        } else {
            resources.getQuantityString(R.plurals.msg_packet_count, parts, parts)
        }
    }
    override fun beforeTextChanged(text: CharSequence?, start: Int, count: Int, after: Int) {}
    override fun onTextChanged(text: CharSequence?, start: Int, before: Int, count: Int) {}
}

open class BubbleMessageActivity : MessageActivity() {
    override val bubbleThread = true

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (targetCall.isEmpty()) {
            finish()
            return
        }
        findViewById<View>(R.id.message_switch_thread).apply {
            visibility = View.VISIBLE
            setOnClickListener { chooseThread() }
        }
    }

    private fun chooseThread() {
        val choices = mutableListOf<String>()
        StorageDatabase.open(this).getConversations("", MessageKind.DIRECT).use { rows ->
            while (rows.moveToNext()) {
                val call = rows.getString(Message.COLUMN_CALL)
                if (call != targetCall) choices.add(call)
            }
        }
        if (choices.isEmpty()) {
            Toast.makeText(this, R.string.msg_bubble_no_threads, Toast.LENGTH_SHORT).show()
            return
        }
        AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
            .setTitle(R.string.msg_bubble_switch)
            .setItems(choices.toTypedArray()) { _, which -> switchBubbleThread(choices[which]) }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }
}
