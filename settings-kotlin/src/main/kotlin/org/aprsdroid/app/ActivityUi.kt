package org.aprsdroid.app

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.app.Dialog
import android.app.ListActivity
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.database.Cursor
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.net.Uri
import android.os.AsyncTask
import android.os.Build
import android.view.ContextMenu
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.view.Window
import android.view.WindowManager
import android.widget.AdapterView
import android.widget.Toast
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.math.roundToInt
import org.aprsdroid.app.StorageDatabase.Post
import org.aprsdroid.app.StorageDatabase.Station
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class ActivityUi(private val activity: Activity, private val loading: LoadingIndicator) {
    val prefs by lazy { PrefsWrapper(activity) }

    private fun toast(text: CharSequence?) = Toast.makeText(activity, text, Toast.LENGTH_SHORT).show()
    fun openDetails(call: String) =
        openAppScreen(Intent(activity, StationActivity::class.java).setData(Uri.parse(call)))

    fun openMessaging(call: String, kind: MessageKind = MessageKind.DIRECT) =
        openAppScreen(Intent(activity, MessageActivity::class.java).setData(Uri.parse(call))
            .putExtra(MessageKind.EXTRA, kind.id))

    fun openNewMessage(kind: MessageKind = MessageKind.DIRECT) =
        openAppScreen(Intent(activity, MessageActivity::class.java).putExtra(MessageKind.EXTRA, kind.id))

    private fun openAppScreen(intent: Intent) {
        // The navigation bars belong to each activity window.
        activity.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NO_ANIMATION))
        activity.overridePendingTransition(0, 0)
    }

    fun trackOnMap(call: String) {
        toast(activity.getString(R.string.map_track_call, call))
        MapModes.startMap(activity, prefs, call)
    }

    fun startAprsService(action: Int) {
        if (!checkConfig(true)) return
        val locationPermissions = LocationSource.getPermissions(prefs).ifEmpty {
            if (Build.VERSION.SDK_INT >= 34) setOf(Manifest.permission.ACCESS_COARSE_LOCATION) else emptySet()
        }
        val permissions = AprsBackend.defaultBackendPermissions(prefs) + locationPermissions
        if (PermissionRequests.request(activity, permissions.toTypedArray(), action)) startService(action)
    }

    private fun startService(action: Int) {
        val name = if (action == START_SERVICE_ONCE) AprsService.SERVICE_ONCE else AprsService.SERVICE
        activity.startService(AprsService.intent(activity, name))
    }

    fun permissionResult(action: Int, permissions: Array<String>, results: IntArray): Boolean {
        if (action != START_SERVICE && action != START_SERVICE_ONCE) return false
        val denied = PermissionRequests.denied(permissions, results)
        if (denied.isEmpty()) startService(action)
        else PermissionRequests.showFailure(activity,
            if (action == START_SERVICE) R.string.startlog else R.string.singlelog, denied, Runnable {})
        return true
    }

    fun stopAprsService() {
        prefs.setBoolean("service_running", false)
        activity.stopService(AprsService.intent(activity, AprsService.SERVICE))
    }

    fun checkConfig(openSettings: Boolean = false): Boolean {
        val callsign = prefs.getCallsign()
        if (callsign.isEmpty() || prefs.getBoolean("firstrun", true)) {
            PasscodeDialog(activity, true).show()
            return false
        }
        if (prefs.getString("loc_source", null) == null &&
            !activity.packageManager.hasSystemFeature(PackageManager.FEATURE_LOCATION_GPS)) {
            if (PeriodicGPS.bestProvider(activity) == "passive") {
                prefs.set("loc_source", "manual")
                if (openSettings) {
                    activity.startActivity(Intent(activity, LocationPrefs::class.java))
                    return false
                }
            } else {
                prefs.prefs.edit().putString("loc_source", "periodic").putBoolean("netloc", true).commit()
            }
        }
        if (prefs.getString("proto", null) == null) {
            val connection = AprsBackend.upgradeBackend(prefs.getString("backend", "tcp")).split('-')
            prefs.prefs.edit().putString("proto", connection[0]).putString("link", connection[1])
                .putString("aprsis", connection[2]).commit()
        }
        val need = AprsBackend.defaultBackendInfo(prefs).needPasscode
        if (need != AprsBackend.PASSCODE_NONE &&
            !AprsPacket.passcodeAllowed(callsign, prefs.getPasscode(), need == AprsBackend.PASSCODE_OPTIONAL)) {
            if (openSettings) {
                activity.startActivity(Intent(activity, BackendPrefs::class.java))
                toast(activity.getString(R.string.wrongpasscode))
            }
            return false
        }
        if (prefs.getStringInt("interval", 10) < 1) {
            if (openSettings) {
                activity.startActivity(Intent(activity, PrefsAct::class.java))
                toast(activity.getString(R.string.mininterval))
            }
            return false
        }
        return true
    }

    fun keyboardNavDialog(force: Boolean = false) {
        if (activity.packageManager.hasSystemFeature("android.hardware.touchscreen") ||
            (!force && prefs.getBoolean("kbdnav_shown", false))) return
        val keys = arrayOf("←→↑↓", "⏪⏩", "⏯️", "⏎🆗")
        val labels = activity.resources.getStringArray(R.array.kbdnav_lines)
        AlertDialog.Builder(activity).setTitle(R.string.kbdnav_title)
            .setMessage(keys.zip(labels).joinToString("\n\n") { (key, label) -> "$key\t$label" })
            .setIcon(android.R.drawable.ic_dialog_info)
            .setPositiveButton(android.R.string.ok) { _, _ -> prefs.setBoolean("kbdnav_shown", true) }.show()
    }

    fun setLongTitle(title: Int, call: String?) {
        val portrait = activity.resources.configuration.orientation == Configuration.ORIENTATION_PORTRAIT
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.HONEYCOMB && portrait) {
            activity.setTitle(title)
            activity.actionBar?.subtitle = call
        } else {
            activity.title = activity.getString(title) + ": " + call
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.HONEYCOMB) activity.actionBar?.subtitle = null
        }
    }

    fun makeLaunchActivity(name: String) { prefs.set("activity", name) }

    fun setKeepScreenOn() {
        val flag = WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
        if (prefs.getBoolean("keepscreen", false)) activity.window.addFlags(flag)
        else activity.window.clearFlags(flag)
    }

    fun setVolumeControls() {
        if (prefs.getString("backend", AprsBackend.DEFAULT_CONNTYPE) == "afsk") {
            activity.volumeControlStream = prefs.getAfskOutput()
        }
    }

    fun aboutDialog() {
        val dialog = Dialog(activity).apply {
            requestWindowFeature(Window.FEATURE_NO_TITLE)
            setContentView(R.layout.about_dialog)
            setCanceledOnTouchOutside(true)
        }
        dialog.findViewById<View>(R.id.about_home_page).setOnClickListener {
            dialog.dismiss()
            openUrl("https://aprsdroid.org/")
        }
        dialog.findViewById<View>(R.id.about_done).setOnClickListener { dialog.dismiss() }
        dialog.show()
        val metrics = activity.resources.displayMetrics
        val margin = (16 * metrics.density).roundToInt()
        dialog.window?.apply {
            setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
            setLayout(
                minOf(metrics.widthPixels - 2 * margin, (520 * metrics.density).roundToInt()),
                minOf((metrics.heightPixels * 0.84).roundToInt(), (740 * metrics.density).roundToInt())
            )
        }
    }

    private fun updatedChoices() {
        loading.onStartLoading()
        PacketUpdates.notifyChanged()
    }

    internal fun ageDialog() {
        val minutes = activity.resources.getStringArray(R.array.age_minutes)
        val selected = minutes.indexOf(prefs.getString("show_age", "30"))
        AlertDialog.Builder(activity, R.style.RoundedAlertDialogTheme).setTitle(R.string.hub_time)
            .setSingleChoiceItems(R.array.ages, selected) { dialog, option ->
                prefs.set("show_age", minutes[option])
                updatedChoices()
                dialog.dismiss()
            }.show()
    }

    internal fun sortDialog() {
        val selected = if (prefs.getSortByHubDistance()) 0 else 1
        val modes = arrayOf<CharSequence>(activity.getString(R.string.sort_distance), activity.getString(R.string.sort_newest))
        AlertDialog.Builder(activity, R.style.RoundedAlertDialogTheme).setTitle(R.string.p_sortby)
            .setSingleChoiceItems(modes, selected) { dialog, option ->
                prefs.setBoolean("sort_by_hub_distance", option == 0)
                updatedChoices()
                dialog.dismiss()
            }.show()
    }

    fun createMenu(menu: Menu, own: Int): Boolean {
        val inflater = activity.menuInflater
        inflater.inflate(R.menu.options_activities, menu)
        inflater.inflate(R.menu.options_map, menu)
        inflater.inflate(R.menu.custom, menu)
        inflater.inflate(R.menu.options, menu)
        val mainSections = listOf(R.id.hub, R.id.map, R.id.log, R.id.conversations)
        for (id in mainSections) menu.findItem(id).isVisible = own !in mainSections
        if (own in mainSections) {
            TrackingToolbar.addTrackingAction(activity, menu, this)
            menu.findItem(R.id.startstopbtn).isVisible = false
            menu.findItem(R.id.singlebtn).isVisible = false
        }
        menu.findItem(R.id.age).isVisible = own == R.id.map
        menu.findItem(R.id.sortby).isVisible = own == R.id.hub
        menu.findItem(R.id.overlays).isVisible = own == R.id.map
        return true
    }

    fun prepareMenu(menu: Menu): Boolean {
        menu.findItem(R.id.startstopbtn)?.apply {
            setTitle(if (AprsService.running) R.string.stoplog else R.string.startlog)
            setIcon(if (AprsService.running) android.R.drawable.ic_menu_close_clear_cancel
                else android.R.drawable.ic_menu_compass)
        }
        menu.findItem(R.id.objects)?.isChecked = prefs.getShowObjects()
        menu.findItem(R.id.satellite)?.isChecked = prefs.getShowSatellite()
        return true
    }

    fun menuAction(item: MenuItem): Boolean {
        when (item.itemId) {
            R.id.export -> { loading.onStartLoading(); exportLog(null) }
            R.id.clear -> {
                loading.onStartLoading()
                editDatabase(Intent(AprsService.UPDATE)) { it.trimPosts(Long.MAX_VALUE) }
            }
            R.id.clearallmessages -> {
                loading.onStartLoading()
                editDatabase(AprsService.MSG_PRIV_INTENT) { it.deleteAllMessages() }
            }
            R.id.about -> aboutDialog()
            R.id.aprsota -> openAppScreen(Intent(activity, OtaActivity::class.java))
            R.id.age -> ageDialog()
            R.id.sortby -> sortDialog()
            R.id.hub, R.id.log, R.id.conversations, R.id.map, R.id.preferences -> openSection(item.itemId)
            R.id.startstopbtn -> if (AprsService.running) stopAprsService() else startAprsService(START_SERVICE)
            R.id.singlebtn -> startAprsService(START_SERVICE_ONCE)
            android.R.id.home -> {
                if (!activity.isTaskRoot) return false
                openAppScreen(Intent(activity, HubActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP))
                activity.finish()
            }
            else -> return false
        }
        return true
    }

    internal fun openSection(id: Int) {
        val intent = when (id) {
            R.id.hub -> Intent(activity, HubActivity::class.java)
            R.id.log -> Intent(activity, LogActivity::class.java)
            R.id.conversations -> Intent(activity, ConversationsActivity::class.java)
            R.id.map -> MapModes.defaultMapMode(activity, prefs).intent(activity)
            R.id.preferences -> Intent(activity, PrefsAct::class.java)
            else -> return
        }.addFlags(Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)

        openAppScreen(intent)
    }

    fun cursor(info: ContextMenu.ContextMenuInfo?): Cursor? {
        val index = (info as? AdapterView.AdapterContextMenuInfo)?.position ?: return null
        return (activity as? ListActivity)?.listView?.getItemAtPosition(index) as? Cursor
    }

    fun contextMenu(menu: ContextMenu, info: ContextMenu.ContextMenuInfo?) {
        val call = cursor(info)?.let { StorageDatabase.cursor2call(it) } ?: return
        activity.menuInflater.inflate(R.menu.context_call, menu)
        menu.setHeaderTitle(call)
    }

    fun callAction(id: Int, call: String): Boolean {
        val baseCall = call.split('-', ' ').firstOrNull().orEmpty()
        when (id) {
            R.id.details -> openDetails(call)
            R.id.message -> openMessaging(call)
            R.id.messagesclear -> editDatabase(AprsService.MSG_PRIV_INTENT) { it.deleteMessages(call) }
            R.id.map -> trackOnMap(call)
            R.id.extmap -> {
                val coords = stationCoordinates(call)
                if (coords != null) {
                    val (lat, lon) = coords
                    val uri = "geo:%1.6f,%1.6f?q=%1.6f,%1.6f(%s)".format(Locale.ROOT, lat, lon, lat, lon, call)
                    activity.startActivity(Intent.createChooser(Intent(Intent.ACTION_VIEW, Uri.parse(uri)), call))
                }
            }
            R.id.aprsfi -> openUrl("https://aprs.fi/info/a/$call?utm_source=aprsdroid&utm_medium=inapp&utm_campaign=aprsfi")
            R.id.qrzcom -> openUrl("https://qrz.com/db/$baseCall")
            R.id.sta_export -> exportLog(baseCall)
            else -> return false
        }
        return true
    }

    fun stationCoordinates(call: String): Pair<Double, Double>? {
        val result = StorageDatabase.open(activity).getStaPosition(call).use {
            if (it.moveToFirst()) it.getInt(Station.COLUMN_LAT) / 1_000_000.0 to
                it.getInt(Station.COLUMN_LON) / 1_000_000.0 else null
        }
        if (result == null) toast(activity.getString(R.string.map_track_unknown, call))
        return result
    }

    private fun openUrl(url: String) {
        try {
            activity.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
        } catch (error: Exception) {
            toast(error.localizedMessage)
        }
    }

    internal fun editDatabase(result: Intent, operation: (StorageDatabase) -> Unit) {
        val storage = StorageDatabase.open(activity)
        object : AsyncTask<Void, Void, Unit>() {
            override fun doInBackground(vararg args: Void?) = operation(storage)
            override fun onPostExecute(resultUnit: Unit) {
                if (result.action == AprsService.UPDATE) PacketUpdates.notifyChanged()
                else activity.sendAppBroadcast(result)
            }
        }.execute()
    }

    internal fun exportLog(call: String?) {
        val stamp = SimpleDateFormat("yyyyMMdd-HHmm", Locale.getDefault()).format(Date())
        val file = File(ExportFiles.directory(), "aprsdroid-$stamp.log")
        val storage = StorageDatabase.open(activity)
        object : AsyncTask<Void, Void, String?>() {
            override fun doInBackground(vararg args: Void?): String? = try {
                storage.getExportPosts(call).use { cursor ->
                    if (!cursor.moveToFirst()) return activity.getString(R.string.export_empty)
                    file.parentFile?.mkdirs()
                    file.printWriter().use { output ->
                        do {
                            val direction = when (cursor.getInt(Post.COLUMN_TYPE)) {
                                Post.TYPE_INCMG -> "RX"
                                Post.TYPE_DIGI -> "DP"
                                Post.TYPE_IG -> "IG"
                                else -> "TX"
                            }
                            output.println("${cursor.getString(Post.COLUMN_TSS)}\t$direction\t${cursor.getString(Post.COLUMN_MESSAGE)}")
                        } while (cursor.moveToNext())
                    }
                }
                null
            } catch (error: Exception) {
                error.message ?: error.toString()
            }

            override fun onPostExecute(error: String?) {
                loading.onStopLoading()
                if (error == null) ExportFiles.share(activity, file, file.name) else toast(error)
            }
        }.execute()
    }

    companion object {
        const val START_SERVICE = 1001
        const val START_SERVICE_ONCE = 1002
    }
}
