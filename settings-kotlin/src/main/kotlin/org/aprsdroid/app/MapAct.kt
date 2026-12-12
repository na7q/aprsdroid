package org.aprsdroid.app

import android.app.AlertDialog
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Point
import android.graphics.Rect
import android.graphics.Typeface
import android.os.Bundle
import android.os.PowerManager
import android.util.Log
import android.view.KeyEvent
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.view.WindowManager
import android.widget.Toast
import java.io.File
import org.aprsdroid.app.MapControllerUi.Station
import org.aprsdroid.app.settings.R
import org.mapsforge.v3.android.maps.MapActivity
import org.mapsforge.v3.android.maps.MapView
import org.mapsforge.v3.android.maps.Projection
import org.mapsforge.v3.android.maps.overlay.ItemizedOverlay
import org.mapsforge.v3.android.maps.overlay.OverlayItem
import org.mapsforge.v3.core.GeoPoint

class MapAct : MapActivity(), LoadingIndicator {
    private val controls: MapControllerUi = MapControllerUi(this, object : MapControllerUi.Callbacks {
        override val loadMovementHistory = true
        override fun onStartLoading() = this@MapAct.onStartLoading()
        override fun onStopLoading() = this@MapAct.onStopLoading()
        override fun onStationUpdate(stations: List<Station>) = showStations(stations)
        override fun loadMapViewPosition(lat: Float, lon: Float, zoom: Float) {
            mapView.controller.setCenter(GeoPoint(lat.toDouble(), lon.toDouble()))
            mapView.controller.setZoom(zoom.toInt())
        }
        override fun setMapMode(mode: MapMode) = switchMapActivity()
    })
    private val mapView by lazy { findViewById<MapView>(R.id.mapview) }
    private val overlay by lazy { StationOverlay() }
    private val loading by lazy { findViewById<View>(R.id.loading) }
    private val ui get() = controls.ui
    private val prefs get() = controls.prefs

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        controls.onCreate()
        setContentView(R.layout.mapview)
        mapView.setBuiltInZoomControls(true)
        mapView.overlays.add(overlay)
        mapView.setTextScale(resources.displayMetrics.density)
        val hardware = WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED
        if (prefs.getBoolean("hardware_acceleration", true)) window.setFlags(hardware, hardware)
        else {
            window.clearFlags(hardware)
            mapView.setLayerType(View.LAYER_TYPE_SOFTWARE, null)
        }
        controls.startLoading()
    }

    override fun onResume() {
        super.onResume()
        controls.onResume()
        when {
            controls.isCoordinateChooser -> setTitle(R.string.p_source_from_map)
            controls.targetcall.isEmpty() -> ui.makeLaunchActivity("map")
            else -> ui.setLongTitle(R.string.app_map, controls.targetcall)
        }
        ui.setKeepScreenOn()
        ui.setVolumeControls()
        reloadMapAndTheme()
        mapView.requestFocus()
    }

    override fun onConfigurationChanged(configuration: Configuration) {
        super.onConfigurationChanged(configuration)
        if (controls.targetcall.isNotEmpty()) ui.setLongTitle(R.string.app_map, controls.targetcall)
    }

    override fun onPause() {
        super.onPause()
        val position = mapView.mapPosition.mapPosition ?: return
        val center = position.geoPoint ?: return
        controls.saveMapViewPosition(center.latitudeE6 / 1e6f, center.longitudeE6 / 1e6f, position.zoomLevel.toFloat())
        val power = getSystemService(Context.POWER_SERVICE) as PowerManager
        if (!power.isInteractive && !isFinishing) returnToHub()
    }

    override fun onDestroy() {
        controls.onDestroy()
        super.onDestroy()
    }

    private fun reloadMapAndTheme() {
        val path = prefs.getTilePath()
        val file = File(path)
        if (prefs.isOfflineMap() && path.endsWith(".map") && file.isFile && file.canRead()) {
            try {
                val result = mapView.setMapFile(file)
                if (!result.isSuccess) Toast.makeText(this, result.errorMessage, Toast.LENGTH_SHORT).show()
            } catch (error: Exception) {
                Log.e("MapAct", "Unexpected error during map reload", error)
                returnToHub()
            }
        } else {
            try {
                val generator = OsmTileDownloader.create(this)
                generator.setUserAgent(getString(R.string.build_version))
                mapView.setMapGenerator(generator)
            } catch (_: UnsupportedOperationException) {
            }
        }
        controls.loadMapViewPosition()
    }

    private fun switchMapActivity() = controls.switchMapActivity()

    private fun returnToHub() {
        startActivity(Intent(this, HubActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK))
        finish()
    }

    override fun onKeyDown(code: Int, event: KeyEvent): Boolean {
        when (code) {
            KeyEvent.KEYCODE_MEDIA_FAST_FORWARD, KeyEvent.KEYCODE_MEDIA_NEXT -> changeZoom(1)
            KeyEvent.KEYCODE_MEDIA_REWIND, KeyEvent.KEYCODE_MEDIA_PREVIOUS -> changeZoom(-1)
            KeyEvent.KEYCODE_MEDIA_PLAY, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE ->
                if (mapView.hasFocus()) mapView.focusSearch(View.FOCUS_FORWARD)?.requestFocus() else mapView.requestFocus()
            KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER ->
                if (controls.isCoordinateChooser) controls.acceptCoordinates()
            else -> return super.onKeyDown(code, event)
        }
        return true
    }

    private fun changeZoom(delta: Int) {
        mapView.controller.setZoom(mapView.mapPosition.zoomLevel + delta)
    }

    private fun updateCoordinateInfo() {
        if (!controls.isCoordinateChooser) return
        val center = mapView.mapPosition.mapPosition?.geoPoint ?: return
        controls.updateCoordinateInfo(center.latitudeE6 / 1e6f, center.longitudeE6 / 1e6f)
    }

    private fun showStations(stations: List<Station>) {
        overlay.replaceStations(stations)
        mapView.invalidate()
        if (controls.targetcall.isNotEmpty()) {
            ui.stationCoordinates(controls.targetcall)?.let { (lat, lon) ->
                mapView.controller.setCenter(GeoPoint(lat, lon))
            }
        }
    }
    override fun onStartLoading() { loading.visibility = View.VISIBLE }
    override fun onStopLoading() { loading.visibility = View.GONE }
    override fun onCreateOptionsMenu(menu: Menu) = controls.onCreateOptionsMenu(menu)
    override fun onPrepareOptionsMenu(menu: Menu) = controls.onPrepareOptionsMenu(menu)
    override fun onOptionsItemSelected(item: MenuItem) =
        controls.onOptionsItemSelected(item) || super.onOptionsItemSelected(item)

    private class LegacyStation(val station: Station) :
        OverlayItem(GeoPoint(station.lat, station.lon), station.call, station.origin) {
        val position = GeoPoint(station.lat, station.lon)
        val trail = station.movelog.map { GeoPoint(it.lat, it.lon) }
        fun inArea(bottomLeft: GeoPoint, topRight: GeoPoint): Boolean {
            val lon = position.longitudeE6
            val west = bottomLeft.longitudeE6
            val east = topRight.longitudeE6
            val latitude = position.latitudeE6 in bottomLeft.latitudeE6..topRight.latitudeE6
            return latitude && if (west <= east) lon in west..east else lon >= west || lon <= east
        }
    }

    private inner class StationOverlay : ItemizedOverlay<LegacyStation>(resources.getDrawable(R.drawable.allicons)) {
        @Volatile private var stations = emptyList<LegacyStation>()
        private val drawSize = (resources.displayMetrics.density * 24).toInt()
        private val fontSize = (drawSize * 7 / 8).toFloat()
        private val tracePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            setARGB(128, 100, 100, 255)
            style = Paint.Style.STROKE
            strokeJoin = Paint.Join.ROUND
            strokeCap = Paint.Cap.ROUND
            strokeWidth = (drawSize / 6).toFloat()
        }
        private val dotPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { setARGB(128, 255, 0, 0) }
        private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = 0xff000000.toInt()
            textAlign = Paint.Align.CENTER
            textSize = fontSize
            typeface = Typeface.MONOSPACE
        }
        private val strokePaint = Paint(textPaint).apply {
            color = 0xffc8ffc8.toInt()
            style = Paint.Style.STROKE
            strokeWidth = drawSize / 12f
            setShadowLayer(10f, 0f, 0f, 0x80c8ffc8.toInt())
        }
        private val zoomPaint = Paint(textPaint).apply { textSize = fontSize * 0.7f }

        init { populate() }

        override fun size() = stations.size
        override fun createItem(index: Int) = stations[index]
        fun replaceStations(updated: List<Station>) {
            stations = updated.map(::LegacyStation)
            populate()
        }

        override fun drawOverlayBitmap(canvas: Canvas, drawPosition: Point, projection: Projection, zoom: Byte) {
            if (!mapView.mapPosition.isValid) return
            val zoomText = "Zoom: $zoom"
            canvas.drawText(zoomText, 20 + zoomPaint.measureText(zoomText) / 2, (canvas.height - 20).toFloat(), zoomPaint)
            val half = drawSize / 2
            val point = Point()
            for (item in stations) {
                projection.toPixels(item.position, point)
                if (point.x !in 0 until canvas.width || point.y !in 0 until canvas.height) continue
                val symbol = controls.validateSymbol(item.station.symbol)
                val dest = Rect(point.x - half, point.y - half, point.x + half, point.y + half)
                if (zoom >= 10) {
                    drawTrail(canvas, projection, item.trail)
                    val baseline = point.y + half + fontSize
                    canvas.drawText(item.station.call, point.x.toFloat(), baseline, strokePaint)
                    canvas.drawText(item.station.call, point.x.toFloat(), baseline, textPaint)
                }
                canvas.drawBitmap(controls.atlas, controls.symbolRect(symbol), dest, null)
                if (controls.hasOverlay(symbol))
                    canvas.drawBitmap(controls.atlas, controls.symbolRect(symbol[0].toInt() - 33, 2), dest, null)
            }
            controls.handler.post { updateCoordinateInfo() }
        }

        private fun drawTrail(canvas: Canvas, projection: Projection, trail: List<GeoPoint>) {
            if (trail.size < 2) return
            val path = Path()
            val point = Point()
            trail.forEachIndexed { index, position ->
                projection.toPixels(position, point)
                val x = point.x.toFloat()
                val y = point.y.toFloat()
                if (index == 0) path.moveTo(x, y) else path.lineTo(x, y)
                canvas.drawCircle(x, y, (drawSize / 12).toFloat(), dotPaint)
            }
            canvas.drawPath(path, tracePaint)
        }

        override fun onTap(position: GeoPoint, view: MapView): Boolean {
            val projection = view.projection
            val point = projection.toPixels(position, null)
            val bottomLeft = projection.fromPixels(point.x - 50, point.y + 50) ?: return false
            val topRight = projection.fromPixels(point.x + 50, point.y - 50) ?: return false
            val calls = stations.filter { it.inArea(bottomLeft, topRight) }.map { it.station.call }
            if (calls.size == 1) ui.openDetails(calls.first())
            else if (calls.isNotEmpty()) AlertDialog.Builder(this@MapAct).setTitle(R.string.map_select)
                .setItems(calls.toTypedArray()) { _, which -> ui.openDetails(calls[which]) }
                .setNegativeButton(android.R.string.cancel, null).show()
            return calls.isNotEmpty()
        }

        override fun onTap(index: Int): Boolean {
            ui.openDetails(stations[index].station.call)
            return true
        }
    }
}
