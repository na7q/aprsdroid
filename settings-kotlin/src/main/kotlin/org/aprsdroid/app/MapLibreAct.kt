package org.aprsdroid.app

import android.app.AlertDialog
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.PointF
import android.graphics.Paint
import android.graphics.Typeface
import android.net.ConnectivityManager
import android.os.Bundle
import org.aprsdroid.app.settings.R
import org.aprsdroid.app.MapControllerUi.Station
import android.util.Log
import android.view.KeyEvent
import android.view.View
import android.widget.FrameLayout
import android.widget.TextView
import android.widget.Toast
import org.json.JSONArray
import org.json.JSONObject
import org.maplibre.android.MapLibre
import org.maplibre.android.maps.MapLibreMap
import org.maplibre.android.maps.MapView
import org.maplibre.android.maps.Style
import org.maplibre.android.style.expressions.Expression.eq
import org.maplibre.android.style.expressions.Expression.get
import org.maplibre.android.style.expressions.Expression.literal
import org.maplibre.android.style.layers.CircleLayer
import org.maplibre.android.style.layers.CustomLayer
import org.maplibre.android.style.layers.LineLayer
import org.maplibre.android.style.layers.PropertyFactory.*
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.roundToInt

class MapLibreAct : MapScreen() {
    private val styleUrl = "https://tiles.openfreemap.org/styles/liberty"
    private val emptyStyle = """{"version":8,"sources":{},"layers":[{"id":"background","type":"background","paint":{"background-color":"#eee"}}]}"""
    private val dataSource = "aprs-station-data"
    private lateinit var mapView: MapView
    private var map: MapLibreMap? = null
    private var style: Style? = null
    private val metrics get() = resources.displayMetrics
    private val stationSprites = mutableMapOf<Pair<String, String>, Bitmap>()
    private var aprsLayer: MapLibreAprsLayer? = null
    private var stations = emptyList<Station>()
    private var zoomToStation = false
    private var usingEmptyStyle = false
    private var offlineTiles: OfflineRasterTiles? = null
    private var mapPreferences: String? = null
    private val zoomLevel by lazy { findViewById<TextView>(R.id.maplibre_zoom_level) }
    private var displayedZoom = -1
    private val loading by lazy { findViewById<View>(R.id.loading) }
    private val styleTimeout = Runnable { loadFallback(true) }
    override val loadMovementHistory = true

    override fun onCreate(savedState: Bundle?) {
        super.onCreate(savedState)
        if (!MapLibreMode().isAvailable(this)) {
            val controls = FrameLayout(this)
            layoutInflater.inflate(R.layout.mapcontrols, controls, true)
            setContentView(controls)
            Toast.makeText(this, R.string.map_maplibre_unavailable, Toast.LENGTH_LONG).show()
            finish()
            return
        }
        MapLibre.getInstance(this)
        setContentView(R.layout.maplibreview)
        mapView = findViewById(R.id.mapview)
        mapView.onCreate(savedState)
        mapView.addOnDidFailLoadingMapListener { loadFallback(true) }
        mapView.getMapAsync { ready ->
            if (isFinishing) return@getMapAsync
            map = ready
            loadMapViewPosition()
            updateCameraReadouts()
            if (targetcall.isNotEmpty()) startFollowStation(targetcall)
            ready.addOnCameraMoveListener { updateCameraReadouts() }
            ready.addOnCameraMoveStartedListener { reason ->
                if (reason == MapLibreMap.OnCameraMoveStartedListener.REASON_API_GESTURE && targetcall.isNotEmpty()) {
                    stopFollowStation()
                    reloadMap()
                }
            }
            MapLibreGeometry.setTapListeners(ready, { point ->
                selectStation(point) { call ->
                    if (call == targetcall) ui.openDetails(call) else {
                        startFollowStation(call)
                        followStation()
                        reloadMap()
                    }
                }
            }, { point -> selectStation(point, ui::openDetails) })
            reloadBasemap()
            startLoading()
        }
    }

    private fun closeOfflineTiles() {
        offlineTiles?.let {
            it.close()
            offlineTiles = null
            MapLibre.setConnected(null)
        }
    }

    private fun reloadBasemap() {
        val ready = map ?: return
        val path = if (prefs.isOfflineMap()) prefs.getTilePath() else ""
        if (path == mapPreferences) return
        mapPreferences = path
        mapView.removeCallbacks(styleTimeout)
        style = null
        usingEmptyStyle = false
        closeOfflineTiles()
        if (path.isNotEmpty()) {
            try {
                val tiles = OfflineRasterTiles.open(path)
                offlineTiles = tiles
                val local = JSONObject(emptyStyle)
                local.getJSONObject("sources").put("offline-aprs", JSONObject()
                    .put("type", "raster").put("tileSize", 256).put("maxzoom", tiles.maxZoom())
                    .put("tiles", JSONArray().put(tiles.url())))
                local.getJSONArray("layers").put(JSONObject()
                    .put("id", "offline-basemap").put("type", "raster").put("source", "offline-aprs")
                    .put("paint", JSONObject().put("raster-fade-duration", 0)))
                MapLibre.setConnected(true)
                ready.setStyle(Style.Builder().fromJson(local.toString()), ::onStyleLoaded)
                return
            } catch (error: Exception) {
                Log.w("MapLibreAct", "Could not open offline map", error)
                closeOfflineTiles()
                Toast.makeText(this, R.string.map_maplibre_offline_failed, Toast.LENGTH_LONG).show()
            }
        }
        val connectivity = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        if (connectivity.activeNetworkInfo?.isConnected == true) {
            mapView.postDelayed(styleTimeout, 12000)
            ready.setStyle(Style.Builder().fromUri(styleUrl), ::onStyleLoaded)
        } else loadFallback(false)
    }

    private fun loadFallback(showMessage: Boolean) {
        val ready = map ?: return
        if (style != null || usingEmptyStyle || isFinishing) return
        usingEmptyStyle = true
        mapView.removeCallbacks(styleTimeout)
        if (showMessage) Toast.makeText(this, R.string.map_maplibre_style_failed, Toast.LENGTH_LONG).show()
        ready.setStyle(Style.Builder().fromJson(emptyStyle), ::onStyleLoaded)
    }

    private fun onStyleLoaded(loaded: Style) {
        if (isFinishing) return
        mapView.removeCallbacks(styleTimeout)
        style = loaded
        MapLibreGeometry.addGeoJsonSource(loaded, dataSource)
        loaded.addLayer(LineLayer("aprs-trails", dataSource).withFilter(eq(get("role"), literal("line")))
            .withProperties(lineColor(0xffc43d32.toInt()), lineWidth(2.5f), lineOpacity(0.75f)))
        loaded.addLayer(CircleLayer("aprs-trail-points", dataSource).withFilter(eq(get("role"), literal("trail")))
            .withProperties(circleColor(0xffc43d32.toInt()), circleRadius(2f), circleOpacity(0.75f)))
        if (!isCoordinateChooser) {
            val layer = aprsLayer ?: MapLibreAprsLayer().also { aprsLayer = it }
            loaded.addLayer(CustomLayer("aprs-symbols", layer.newRenderHost(metrics.density)))
        }
        renderStations()
    }

    private fun selectStation(screen: PointF, selected: (String) -> Unit): Boolean {
        val ready = map ?: return false
        if (isCoordinateChooser) return false
        val radius = 14 * metrics.density
        val calls = stations.filter {
            val marker = MapLibreGeometry.toScreen(ready, it.lat, it.lon)
            abs(marker.x - screen.x) <= radius && abs(marker.y - screen.y) <= radius
        }.map { it.call }.distinct()
        if (calls.size == 1) selected(calls.first())
        else if (calls.isNotEmpty()) AlertDialog.Builder(this).setTitle(R.string.map_select)
            .setItems(calls.toTypedArray()) { _, which -> selected(calls[which]) }
            .setNegativeButton(android.R.string.cancel, null).show()
        return calls.isNotEmpty()
    }

    private fun feature(kind: String, points: JSONArray, role: String): JSONObject =
        JSONObject().put("type", "Feature")
            .put("geometry", JSONObject().put("type", kind).put("coordinates", points))
            .put("properties", JSONObject().put("role", role))

    private fun stationBitmap(symbol: String, call: String): Bitmap {
        val density = metrics.density
        val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            textSize = 12 * density
            typeface = Typeface.DEFAULT_BOLD
            strokeWidth = 2 * density
        }
        val font = paint.fontMetrics
        val padding = 2 * density
        val iconSize = (24 * density).roundToInt().coerceAtLeast(1)
        val textWidth = paint.measureText(call)
        val width = maxOf(iconSize, ceil(textWidth + 2 * padding).toInt())
        val height = 2 * ceil(iconSize / 2f + font.descent - font.ascent + 2 * padding).toInt()
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        bitmap.density = metrics.densityDpi
        val canvas = Canvas(bitmap)
        val icon = symbolBitmap(symbol, iconSize).apply { this.density = metrics.densityDpi }
        canvas.drawBitmap(icon, (width - iconSize) / 2f, (height - iconSize) / 2f, null)
        val x = (width - textWidth) / 2f
        val baseline = (height + iconSize) / 2f + padding - font.ascent
        paint.style = Paint.Style.STROKE
        paint.color = Color.WHITE
        canvas.drawText(call, x, baseline, paint)
        paint.style = Paint.Style.FILL
        paint.color = Color.BLACK
        canvas.drawText(call, x, baseline, paint)
        return bitmap
    }

    private fun renderStations() {
        val loaded = style ?: return
        if (isFinishing) return
        val features = JSONArray()
        for (station in stations) if (station.movelog.size >= 2) {
            val points = JSONArray()
            station.movelog.forEach { points.put(JSONArray().put(it.lon).put(it.lat)) }
            features.put(feature("LineString", points, "line"))
            features.put(feature("MultiPoint", points, "trail"))
        }
        MapLibreGeometry.setGeoJson(loaded, dataSource,
            JSONObject().put("type", "FeatureCollection").put("features", features).toString()
        )
        aprsLayer?.let { layer ->
            val active = mutableSetOf<Pair<String, String>>()
            val locations = DoubleArray(stations.size * 2)
            val bitmaps = Array(stations.size) { index ->
                val station = stations[index]
                val symbol = validateSymbol(station.symbol)
                val key = symbol to station.call
                active.add(key)
                locations[index * 2] = station.lat
                locations[index * 2 + 1] = station.lon
                stationSprites.getOrPut(key) { stationBitmap(symbol, station.call) }
            }
            stationSprites.keys.retainAll(active)
            layer.setStations(locations, bitmaps)
            map?.triggerRepaint()
        }
    }

    internal override fun onStationUpdate(stations: List<Station>) {
        this.stations = stations
        renderStations()
        followStation()
    }

    override fun startFollowStation(call: String) {
        zoomToStation = true
        super.startFollowStation(call)
    }

    private fun followStation() {
        val ready = map ?: return
        if (targetcall.isEmpty() || isCoordinateChooser) return
        val station = stations.find { it.call == targetcall } ?: return
        val zoom = if (zoomToStation) 14.0 else null
        zoomToStation = false
        MapLibreGeometry.move(ready, station.lat, station.lon, zoom)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        val call = getTargetCall()
        if (call.isNotEmpty()) startFollowStation(call) else stopFollowStation()
        if (map != null) reloadMap()
    }

    override fun setMapMode(mode: MapMode) {
        if (mode.activityClassName != MapLibreAct::class.java.name) super.setMapMode(mode)
    }

    override fun loadMapViewPosition(lat: Float, lon: Float, zoom: Float) {
        map?.let { MapLibreGeometry.move(it, lat.toDouble(), lon.toDouble(), zoom.toDouble()) }
    }

    private fun updateCameraReadouts() {
        val ready = map ?: return
        val position = MapLibreGeometry.cameraPosition(ready) ?: return
        if (isCoordinateChooser) {
            zoomLevel.visibility = View.GONE
            updateCoordinateInfo(position[0].toFloat(), position[1].toFloat())
        } else {
            val zoom = floor(position[2]).toInt()
            if (zoom != displayedZoom) {
                displayedZoom = zoom
                zoomLevel.text = getString(R.string.map_zoom_level, zoom)
                zoomLevel.visibility = View.VISIBLE
            }
        }
    }

    override fun changeZoom(delta: Int) {
        map?.let { MapLibreGeometry.zoomBy(it, delta.toDouble()) }
    }

    override fun onKeyDown(code: Int, event: KeyEvent): Boolean {
        when (code) {
            KeyEvent.KEYCODE_MEDIA_FAST_FORWARD, KeyEvent.KEYCODE_MEDIA_NEXT -> changeZoom(1)
            KeyEvent.KEYCODE_MEDIA_REWIND, KeyEvent.KEYCODE_MEDIA_PREVIOUS -> changeZoom(-1)
            KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER ->
                if (isCoordinateChooser && accept.isEnabled) acceptCoordinates() else return super.onKeyDown(code, event)
            else -> return super.onKeyDown(code, event)
        }
        return true
    }

    override fun onStartLoading() { loading.visibility = View.VISIBLE }
    override fun onStopLoading() { loading.visibility = View.GONE }
    override fun onStart() {
        super.onStart()
        if (::mapView.isInitialized) mapView.onStart()
    }
    override fun onResume() {
        super.onResume()
        if (!::mapView.isInitialized) return
        ui.setKeepScreenOn()
        ui.setVolumeControls()
        mapView.onResume()
        updateCameraReadouts()
        if (map != null) {
            reloadBasemap()
            reloadMap()
        }
    }
    override fun onPause() {
        map?.let(MapLibreGeometry::cameraPosition)?.let {
            saveMapViewPosition(it[0].toFloat(), it[1].toFloat(), it[2].toFloat())
        }
        if (::mapView.isInitialized) mapView.onPause()
        super.onPause()
    }
    override fun onStop() {
        if (::mapView.isInitialized) mapView.onStop()
        super.onStop()
    }
    override fun onDestroy() {
        if (::mapView.isInitialized) {
            mapView.removeCallbacks(styleTimeout)
            mapView.onDestroy()
        }
        closeOfflineTiles()
        aprsLayer?.close()
        super.onDestroy()
    }
    override fun onLowMemory() {
        super.onLowMemory()
        if (::mapView.isInitialized) mapView.onLowMemory()
    }
    override fun onSaveInstanceState(state: Bundle) {
        super.onSaveInstanceState(state)
        if (::mapView.isInitialized) mapView.onSaveInstanceState(state)
    }
}
