package org.aprsdroid.app

import android.app.Activity
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Rect
import android.graphics.drawable.BitmapDrawable
import android.os.Bundle
import android.os.Handler
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.widget.Button
import android.widget.TextView
import org.aprsdroid.app.settings.R

import org.aprsdroid.app.StorageDatabase.Position
import org.aprsdroid.app.StorageDatabase.Station as StationColumns

internal class MapControllerUi(
    private val activity: Activity,
    private val callbacks: Callbacks
) {
    interface Callbacks : LoadingIndicator {
        val loadMovementHistory: Boolean
        fun onStationUpdate(stations: List<Station>)
        fun loadMapViewPosition(lat: Float, lon: Float, zoom: Float)
        fun setMapMode(mode: MapMode)
    }
    val ui = ActivityUi(activity, callbacks)
    val prefs get() = ui.prefs
    val db by lazy { StorageDatabase.open(activity) }
    val handler = Handler()
    var targetcall = ""
    var showObjects = false
    val isCoordinateChooser get() = activity.callingActivity != null
    val accept by lazy { activity.findViewById<Button>(R.id.accept) }
    private val infoText by lazy { activity.findViewById<TextView>(R.id.info) }
    private val resultIntent = Intent()
    private var listening = false
    private var destroyed = false
    data class Point(val lat: Double, val lon: Double)
    data class Station(
        val call: String, val origin: String?, val symbol: String?, val lat: Double,
        val lon: Double, val qrg: String?, val comment: String?, val speed: Int,
        val course: Int, val movelog: List<Point>
    ) {
        fun callQrg() = if (qrg.isNullOrEmpty()) call else "$call $qrg"
    }

    private val receiver = LocationReceiver2(object : LocationReceiver2.Loader<List<Station>> {
        override fun load(intent: Intent?) = loadStations()
        override fun finish(result: List<Station>) {
            if (!destroyed && !activity.isFinishing) {
                callbacks.onStationUpdate(result)
                callbacks.onStopLoading()
            }
        }
        override fun cancel(result: List<Station>) = Unit
    })

    fun onCreate() {
        targetcall = getTargetCall()
        showObjects = prefs.getShowObjects()
        if (!isCoordinateChooser) ui.checkConfig()
        activity.setResult(Activity.RESULT_CANCELED)
    }

    fun onResume() {
        val visibility = if (isCoordinateChooser) View.VISIBLE else View.INVISIBLE
        activity.findViewById<View>(R.id.crosshair).visibility = visibility
        infoText.visibility = visibility
        accept.visibility = visibility
        if (isCoordinateChooser) {
            accept.setText(activity.intent.getIntExtra("info", 0))
            accept.setOnClickListener { acceptCoordinates() }
            accept.isEnabled = false
        }
        ui.keyboardNavDialog(isCoordinateChooser)
    }

    fun acceptCoordinates() {
        activity.setResult(Activity.RESULT_OK, resultIntent)
        activity.finish()
    }

    fun onCreateOptionsMenu(menu: Menu): Boolean {
        listOf(R.menu.options_map, R.menu.context_call, R.menu.options_activities, R.menu.options)
            .forEach { activity.menuInflater.inflate(it, menu) }
        menu.findItem(R.id.map).isVisible = false
        menu.findItem(R.id.startstopbtn).isVisible = false
        menu.findItem(R.id.singlebtn).isVisible = false
        if (isCoordinateChooser) for (index in 0 until menu.size()) menu.getItem(index).isVisible = false
        return true
    }

    fun onPrepareOptionsMenu(menu: Menu): Boolean {
        ui.prepareMenu(menu)
        if (isCoordinateChooser) return true
        val tracking = targetcall.isNotEmpty()
        menu.findItem(R.id.objects).isChecked = prefs.getShowObjects()
        menu.setGroupVisible(R.id.menu_context_call, tracking)
        menu.setGroupVisible(R.id.menu_options_activities, false)
        menu.setGroupVisible(R.id.menu_options, !tracking)
        menu.findItem(R.id.startstopbtn).isVisible = false
        menu.findItem(R.id.singlebtn).isVisible = false
        val modes = menu.findItem(R.id.overlays).subMenu ?: return true
        val current = MapModes.defaultMapMode(activity, prefs)
        for (mode in MapModes.modes()) {
            val item = modes.findItem(mode.menuId) ?: modes.add(R.id.mapmodes, mode.menuId, 0, null as CharSequence?)
            item.isCheckable = true
            if (mode == current) item.isChecked = true
            item.isEnabled = mode.isAvailable(activity)
        }
        return true
    }

    fun onOptionsItemSelected(item: MenuItem): Boolean {
        val mode = MapModes.fromMenuItem(activity, item)
        if (mode != null) {
            MapModes.setDefault(prefs, mode.tag)
            callbacks.setMapMode(mode)
            item.isChecked = true
            return true
        }
        if (item.itemId == R.id.objects) {
            showObjects = prefs.toggleBoolean("show_objects", true)
            item.isChecked = showObjects
            reloadMap()
            return true
        }
        return (targetcall.isNotEmpty() && ui.callAction(item.itemId, targetcall)) ||
            ui.menuAction(item)
    }

    fun getTargetCall() = activity.intent?.dataString.orEmpty()
    fun startFollowStation(call: String) {
        targetcall = call
        activity.setTitle(R.string.sta_map)
        activity.actionBar?.subtitle = call
        activity.invalidateOptionsMenu()
    }
    fun stopFollowStation() {
        targetcall = ""
        activity.setTitle(R.string.sta_map)
        activity.actionBar?.subtitle = null
        activity.invalidateOptionsMenu()
    }
    fun switchMapActivity() {
        MapModes.startMap(activity, prefs, targetcall)
        activity.finish()
    }
    fun reloadMap() {
        callbacks.onStartLoading()
        receiver.startTask(null)
    }
    fun loadMapViewPosition() {
        callbacks.loadMapViewPosition(
            prefs.prefs.getFloat("map_lat", 52.5075f),
            prefs.prefs.getFloat("map_lon", 13.39027f),
            prefs.prefs.getFloat("map_zoom", 12f)
        )
    }
    fun saveMapViewPosition(lat: Float, lon: Float, zoom: Float) {
        prefs.prefs.edit().putFloat("map_lat", lat).putFloat("map_lon", lon)
            .putFloat("map_zoom", zoom).commit()
    }
    fun updateCoordinateInfo(lat: Float, lon: Float) {
        resultIntent.putExtra("lat", lat).putExtra("lon", lon)
        val coordinates = AprsPacket.formatCoordinates(lat, lon)
        infoText.text = "${coordinates.latitude}\n${coordinates.longitude}"
        accept.isEnabled = true
    }
    fun startLoading() {
        if (!listening) {
            activity.registerReceiver(receiver, IntentFilter(AprsService.UPDATE))
            listening = true
        }
        receiver.startTask(null)
    }
    fun onDestroy() {
        destroyed = true
        if (listening) activity.unregisterReceiver(receiver)
    }

    private fun loadStations(): List<Station> {
        val age = (System.currentTimeMillis() - prefs.getShowAge()).toString()
        val filter = if (showObjects) "TS > ? OR CALL=?" else "(ORIGIN IS NULL AND TS > ?) OR CALL=?"
        val history = mutableMapOf<String, MutableList<Point>>()
        if (callbacks.loadMovementHistory) db.getAllStaPositions(age).use { cursor ->
            while (cursor.moveToNext()) {
                history.getOrPut(cursor.getString(Position.COLUMN_CALL)) { mutableListOf() }.add(
                    Point(cursor.getInt(Position.COLUMN_LAT) / 1e6, cursor.getInt(Position.COLUMN_LON) / 1e6)
                )
            }
        }
        val stations = mutableListOf<Station>()
        db.getStations(filter, arrayOf(age, targetcall), null).use { cursor ->
            while (cursor.moveToNext()) {
                val call = cursor.getString(StationColumns.COLUMN_MAP_CALL)
                if (call.isNullOrEmpty()) continue
                stations.add(Station(
                    call, cursor.getString(StationColumns.COLUMN_MAP_ORIGIN),
                    cursor.getString(StationColumns.COLUMN_MAP_SYMBOL),
                    cursor.getInt(StationColumns.COLUMN_MAP_LAT) / 1e6,
                    cursor.getInt(StationColumns.COLUMN_MAP_LON) / 1e6,
                    cursor.getString(StationColumns.COLUMN_MAP_QRG), cursor.getString(StationColumns.COLUMN_MAP_COMMENT),
                    cursor.getInt(StationColumns.COLUMN_MAP_SPEED), cursor.getInt(StationColumns.COLUMN_MAP_CSE),
                    history[call].orEmpty()
                ))
            }
        }
        return stations
    }

    val atlas by lazy { (activity.resources.getDrawable(R.drawable.allicons) as BitmapDrawable).bitmap }
    private val symbolSize get() = atlas.width / 16
    fun validateSymbol(symbol: String?) =
        if (symbol != null && symbol.length == 2 && symbol[1] in '!'..'~' &&
            symbol[0] in "\\/0123456789ABCDEFGHIJKLMNOPQRSTUVWXY") symbol else "/."
    fun symbolRect(index: Int, page: Int): Rect {
        if (index !in 0 until 96) return Rect(0, 0, symbolSize, symbolSize)
        val y = (index / 16 + 6 * page) * symbolSize
        val x = (index % 16) * symbolSize
        return Rect(x, y, x + symbolSize, y + symbolSize)
    }
    fun symbolRect(symbol: String) = symbolRect(symbol[1].toInt() - 33, if (symbol[0] == '/') 0 else 1)
    fun hasOverlay(symbol: String) = symbol[0] != '/' && symbol[0] != '\\'
    fun symbolBitmap(symbol: String, size: Int): Bitmap =
        Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888).also {
            val canvas = Canvas(it)
            val dest = Rect(0, 0, size, size)
            canvas.drawBitmap(atlas, symbolRect(symbol), dest, null)
            if (hasOverlay(symbol)) canvas.drawBitmap(atlas, symbolRect(symbol[0].toInt() - 33, 2), dest, null)
        }
}

abstract class MapScreen : Activity(), LoadingIndicator {
    private val controls = MapControllerUi(this, object : MapControllerUi.Callbacks {
        override val loadMovementHistory get() = this@MapScreen.loadMovementHistory
        override fun onStartLoading() = this@MapScreen.onStartLoading()
        override fun onStopLoading() = this@MapScreen.onStopLoading()
        override fun onStationUpdate(stations: List<MapControllerUi.Station>) = this@MapScreen.onStationUpdate(stations)
        override fun loadMapViewPosition(lat: Float, lon: Float, zoom: Float) =
            this@MapScreen.loadMapViewPosition(lat, lon, zoom)
        override fun setMapMode(mode: MapMode): Unit = this@MapScreen.setMapMode(mode)
    })
    protected val ui get() = controls.ui
    protected val prefs get() = controls.prefs
    protected val targetcall get() = controls.targetcall
    protected val isCoordinateChooser get() = controls.isCoordinateChooser
    protected val accept get() = controls.accept
    protected open val loadMovementHistory = false
    protected fun getTargetCall() = controls.getTargetCall()
    protected fun acceptCoordinates() = controls.acceptCoordinates()
    protected open fun startFollowStation(call: String) = controls.startFollowStation(call)
    protected fun stopFollowStation() = controls.stopFollowStation()
    protected open fun setMapMode(mode: MapMode): Unit = controls.switchMapActivity()
    protected fun startLoading() = controls.startLoading()
    protected fun reloadMap() = controls.reloadMap()
    protected fun loadMapViewPosition() = controls.loadMapViewPosition()
    protected fun saveMapViewPosition(lat: Float, lon: Float, zoom: Float) = controls.saveMapViewPosition(lat, lon, zoom)
    protected fun updateCoordinateInfo(lat: Float, lon: Float) = controls.updateCoordinateInfo(lat, lon)
    protected fun validateSymbol(symbol: String?) = controls.validateSymbol(symbol)
    protected fun symbolBitmap(symbol: String, size: Int) = controls.symbolBitmap(symbol, size)
    protected abstract fun changeZoom(delta: Int)
    protected abstract fun loadMapViewPosition(lat: Float, lon: Float, zoom: Float)
    internal abstract fun onStationUpdate(stations: List<MapControllerUi.Station>)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        controls.onCreate()
    }
    override fun onResume() {
        super.onResume()
        controls.onResume()
    }
    override fun onDestroy() {
        controls.onDestroy()
        super.onDestroy()
    }
    override fun onCreateOptionsMenu(menu: Menu) = controls.onCreateOptionsMenu(menu)
    override fun onPrepareOptionsMenu(menu: Menu) = controls.onPrepareOptionsMenu(menu)
    override fun onOptionsItemSelected(item: MenuItem) =
        controls.onOptionsItemSelected(item) || super.onOptionsItemSelected(item)
}
