package org.aprsdroid.app

import android.app.AlertDialog
import android.app.Dialog
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.PointF
import android.graphics.RectF
import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.drawable.BitmapDrawable
import android.graphics.drawable.ColorDrawable
import android.net.ConnectivityManager
import android.os.Bundle
import org.aprsdroid.app.settings.R
import org.aprsdroid.app.MapControllerUi.Station
import android.text.format.Formatter
import android.util.Log
import android.view.Gravity
import android.view.KeyEvent
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.widget.ArrayAdapter
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.ProgressBar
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
    private lateinit var downloads: OfflineMapDownloads
    private var downloadDialog: AlertDialog? = null
    private var restoreDownloadDialog = false
    private var downloadProgressBar: ProgressBar? = null
    private var downloadProgressLabel: TextView? = null
    private data class AreaSelection(
        val snapshot: Bitmap?, val width: Int, val height: Int, val minZoom: Int
    ) {
        val aspect get() = width.toFloat() / height
    }

    private var areaDialog: AlertDialog? = null
    private var capturingArea = false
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
    private var mapPreferences: Pair<String, Boolean>? = null
    private val zoomLevel by lazy { findViewById<TextView>(R.id.maplibre_zoom_level) }
    private val osmAttribution by lazy { findViewById<TextView>(R.id.maplibre_osm_attribution) }
    private var displayedZoom = -1
    private val loading by lazy { findViewById<View>(R.id.loading) }
    private val styleTimeout = Runnable { loadFallback(isOnline()) }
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
        downloads = OfflineMapDownloads.INSTANCE
        restoreDownloadDialog = savedState?.getBoolean("offlineDownloadDialogVisible") == true
        if (isCoordinateChooser) setContentView(R.layout.maplibreview)
        else SectionNavigation.setContent(this, R.layout.maplibreview, R.id.map, ui)
        mapView = findViewById(R.id.mapview)
        mapView.onCreate(savedState)
        mapView.addOnDidFailLoadingMapListener { loadFallback(isOnline()) }
        mapView.getMapAsync { ready ->
            if (isFinishing) return@getMapAsync
            map = ready
            ready.uiSettings.isCompassEnabled = isCoordinateChooser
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
            MapLibreGeometry.setTapListeners(ready, ::placeObjectAt, { point ->
                val selected = selectStation(point) { showStationPreview(it) }
                if (!selected) hideStationPreview()
                selected
            }, { point -> pickingObjectLocation || selectStation(point, ui::openDetails) })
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

    private fun usesOpenStreetMap() = prefs.getString("mapmode", "maplibre") == "osm"

    private fun reloadBasemap() {
        val ready = map ?: return
        val path = if (prefs.isOfflineMap()) prefs.getTilePath() else ""
        val selection = path to usesOpenStreetMap()
        if (selection == mapPreferences) return
        mapPreferences = selection
        mapView.removeCallbacks(styleTimeout)
        style = null
        usingEmptyStyle = false
        osmAttribution.visibility = View.GONE
        closeOfflineTiles()
        if (path.isNotEmpty()) {
            try {
                val tiles = OfflineRasterTiles.open(path)
                offlineTiles = tiles
                MapLibre.setConnected(true)
                ready.setStyle(rasterBasemap(tiles.url(), tiles.maxZoom()), ::onStyleLoaded)
                return
            } catch (error: Exception) {
                Log.w("MapLibreAct", "Could not open offline map", error)
                closeOfflineTiles()
                Toast.makeText(this, R.string.map_maplibre_offline_failed, Toast.LENGTH_LONG).show()
            }
        }
        if (selection.second) {
            osmAttribution.visibility = View.VISIBLE
            ready.setStyle(rasterBasemap(
                "https://tile.openstreetmap.org/{z}/{x}/{y}.png", 19,
                """<a href="https://www.openstreetmap.org/copyright">${getString(R.string.map_osm_attribution)}</a>"""
            ), ::onStyleLoaded)
            return
        }
        // MapLibre can load the URL from its offline database when the network is unavailable.
        mapView.postDelayed(styleTimeout, if (isOnline()) 12000 else 4000)
        ready.setStyle(Style.Builder().fromUri(OfflineMapDownloads.STYLE_URL), ::onStyleLoaded)
    }

    private fun rasterBasemap(url: String, maxZoom: Int, attribution: String? = null): Style.Builder {
        val basemap = JSONObject(emptyStyle)
        val raster = JSONObject().put("type", "raster").put("tileSize", 256).put("maxzoom", maxZoom)
            .put("tiles", JSONArray().put(url))
        if (attribution != null) raster.put("attribution", attribution)
        basemap.getJSONObject("sources").put("raster-basemap", raster)
        basemap.getJSONArray("layers").put(JSONObject()
            .put("id", "raster-basemap").put("type", "raster").put("source", "raster-basemap")
            .put("paint", JSONObject().put("raster-fade-duration", 0)))
        return Style.Builder().fromJson(basemap.toString())
    }

    private fun isOnline(): Boolean {
        val connectivity = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        return connectivity.activeNetworkInfo?.isConnected == true
    }

    override fun onCreateOptionsMenu(menu: Menu): Boolean {
        val created = super.onCreateOptionsMenu(menu)
        if (!isCoordinateChooser) {
            menu.findItem(R.id.map_downloads).isVisible = true
            menu.findItem(R.id.overlays).setShowAsAction(MenuItem.SHOW_AS_ACTION_ALWAYS)
        }
        return created
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean {
        if (item.itemId != R.id.map_downloads) return super.onOptionsItemSelected(item)
        showOfflineMaps()
        return true
    }

    private fun showOfflineMaps() {
        downloads.list(this, object : OfflineMapDownloads.ListCallback {
            override fun listed(saved: List<OfflineMapDownloads.SavedArea>) {
                if (isFinishing || isDestroyed) return
                val action = getString(if (downloads.isBusy) R.string.map_download_progress_title
                    else R.string.map_download_area)
                val entries = listOf(action) + saved.map { it.name }
                offlineDialog().setTitle(R.string.map_downloads)
                    .setItems(entries.toTypedArray()) { _, which ->
                        when {
                            which == 0 && downloads.isBusy -> showDownloadProgress()
                            which == 0 -> editDownloadArea()
                            else -> showSavedMap(saved[which - 1])
                        }
                    }.setNegativeButton(android.R.string.cancel, null).show()
            }

            override fun failed(error: String?) = downloadError(error)
        })
    }

    private fun canDownloadArea(): Boolean {
        if (downloads.isBusy) {
            showDownloadProgress()
            return false
        }
        if (offlineTiles != null || usesOpenStreetMap() || !isOnline()) {
            Toast.makeText(this, R.string.map_download_online, Toast.LENGTH_LONG).show()
            return false
        }
        return true
    }

    private fun editDownloadArea(preferredZoom: Int? = null) {
        val ready = map ?: return
        if (capturingArea || !canDownloadArea()) return
        val width = mapView.width
        val height = mapView.height
        if (width <= 0 || height <= 0) return
        val current = floor(MapLibreGeometry.cameraPosition(ready)?.get(2) ?: return).toInt()
            .coerceAtLeast(0)
        val min = (current - 2).coerceIn(0, OfflineMapDownloads.MAX_TILE_ZOOM)
        hideStationPreview()
        capturingArea = true
        MapLibreGeometry.snapshot(ready) { bitmap ->
            capturingArea = false
            if (!isFinishing && !isDestroyed && map === ready) {
                val snapshot = bitmap?.let {
                    val scale = 768f / maxOf(it.width, it.height)
                    if (scale >= 1f) it else Bitmap.createScaledBitmap(it,
                        (it.width * scale).roundToInt().coerceAtLeast(1),
                        (it.height * scale).roundToInt().coerceAtLeast(1), true)
                }
                showAreaEditor(AreaSelection(snapshot, width, height, min), RectF(.12f, .12f, .88f, .88f),
                    preferredZoom ?: minOf(current + 2, OfflineMapDownloads.MAX_TILE_ZOOM))
            }
        }
    }

    private fun showAreaDialog(builder: AlertDialog.Builder) {
        val dialog = builder.show()
        areaDialog = dialog
        dialog.setOnDismissListener { if (areaDialog === dialog) areaDialog = null }
    }

    private fun showAreaEditor(frame: AreaSelection, bounds: RectF, selectedZoom: Int) {
        val ready = map ?: return
        val dialog = offlineDialog().setTitle(R.string.map_download_select_area)
        val preview = OfflineAreaPreview(dialog.context, frame.snapshot, frame.aspect, bounds).apply {
            contentDescription = getString(R.string.map_download_select_area)
        }
        dialog.setView(areaPreviewPanel(dialog.context, preview, getString(R.string.map_download_resize_help)))
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(R.string.map_download_next, null)
        showAreaDialog(dialog)
        val shown = areaDialog ?: return
        shown.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
            if (mapView.width != frame.width || mapView.height != frame.height) {
                shown.dismiss()
                editDownloadArea(selectedZoom)
                return@setOnClickListener
            }
            val selected = RectF(preview.selection)
            val screen = RectF(selected.left * frame.width, selected.top * frame.height,
                selected.right * frame.width, selected.bottom * frame.height)
            val area = OfflineMapDownloads.screenArea(ready, screen)
            if (area == null) {
                Toast.makeText(this, R.string.map_download_smaller, Toast.LENGTH_LONG).show()
            } else {
                shown.dismiss()
                chooseDownloadZoom(frame, selected, area, selectedZoom)
            }
        }
    }

    private fun areaPreviewPanel(context: Context, preview: OfflineAreaPreview, help: String): LinearLayout =
        downloadPanel(context).apply {
            addView(preview, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                minOf((420 * metrics.density).roundToInt(), metrics.heightPixels / 2)))
            addView(TextView(context).apply {
                setPadding(0, (10 * metrics.density).roundToInt(), 0, 0)
                text = help
            })
        }

    private fun chooseDownloadZoom(frame: AreaSelection, selection: RectF,
        area: OfflineMapDownloads.Area, selectedZoom: Int) {
        val min = frame.minZoom
        val levels = (min..OfflineMapDownloads.MAX_TILE_ZOOM).toList()
        val options = levels.map { zoom ->
            val tiles = OfflineMapDownloads.tileCount(area, min, zoom)
            getString(R.string.map_download_detail, min, zoom, tiles)
        }
        var selected = levels.indexOf(selectedZoom.coerceIn(levels.first(), levels.last()))
        val dialog = offlineDialog().setTitle(R.string.map_download_area)
            .setSingleChoiceItems(options.toTypedArray(), selected) { _, which -> selected = which }
            .setNegativeButton(R.string.map_download_resize) { _, _ -> showAreaEditor(frame, selection, levels[selected]) }
            .setPositiveButton(R.string.map_download_next, null)
        showAreaDialog(dialog)
        val shown = areaDialog ?: return
        shown.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
            val max = levels[selected]
            if (mapView.width != frame.width || mapView.height != frame.height) {
                shown.dismiss()
                editDownloadArea(max)
                return@setOnClickListener
            }
            val sections = OfflineMapDownloads.sections(area, min, max)
            if (sections.isEmpty()) {
                Toast.makeText(this, R.string.map_download_split_too_large, Toast.LENGTH_LONG).show()
                return@setOnClickListener
            }
            shown.dismiss()
            nameDownload(area, sections, min, max)
        }
    }

    private fun offlineDialog() = AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)

    private fun downloadPanel(context: Context) = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        val inset = (24 * metrics.density).roundToInt()
        setPadding(inset, inset / 2, inset, inset / 2)
    }

    private fun nameDownload(area: OfflineMapDownloads.Area, sections: List<OfflineMapDownloads.Area>,
        min: Int, max: Int) {
        val initial = getString(R.string.map_download_name, area.latitude, area.longitude, min, max)
        editAreaName(initial, R.string.map_download_name_title, R.string.map_download_start) { name ->
            if (canDownloadArea()) {
                downloads.startSections(this, sections, min, max, metrics.density, name)
                showDownloadProgress()
            }
        }
    }

    private fun editAreaName(initial: String, title: Int, action: Int, onSave: (String) -> Unit) {
        val dialog = offlineDialog().setTitle(title)
        val name = EditText(dialog.context).apply {
            isSingleLine = true
            setText(initial)
            selectAll()
        }
        dialog.setView(downloadPanel(dialog.context).apply { addView(name) })
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(action) { _, _ -> onSave(name.text.toString().trim().ifEmpty { initial }) }
            .show()
    }

    private fun showDownloadProgress() {
        if (!downloads.isBusy || downloadDialog?.isShowing == true) return
        val dialog = offlineDialog().setTitle(R.string.map_download_progress_title)
        val panel = downloadPanel(dialog.context)
        downloadProgressBar = ProgressBar(dialog.context, null, android.R.attr.progressBarStyleHorizontal).apply {
            max = 100
            panel.addView(this)
        }
        downloadProgressLabel = TextView(dialog.context).apply {
            setPadding(0, (8 * metrics.density).roundToInt(), 0, 0)
            panel.addView(this)
        }
        updateDownloadProgress()
        downloadDialog = dialog.setView(panel).setCancelable(false)
            .setNegativeButton(R.string.map_download_cancel) { _, _ -> downloads.cancel() }
            .setPositiveButton(R.string.map_download_hide, null)
            .show().apply {
                setOnDismissListener { dismissed ->
                    if (downloadDialog === dismissed) {
                        downloadDialog = null
                        downloadProgressBar = null
                        downloadProgressLabel = null
                    }
                }
            }
    }

    private fun updateDownloadProgress() {
        val total = downloads.requiredResources()
        val completed = if (downloads.hasProgress()) downloads.completedResources() else 0
        val batch = downloads.sectionCount() > 1
        val percent = downloads.areaPercent()
        downloadProgressBar?.apply {
            isIndeterminate = !batch && total == 0L
            progress = percent
        }
        val summary = if (downloads.hasProgress() || downloads.completedTiles() > 0) getString(R.string.map_download_progress, downloads.completedTiles(),
            Formatter.formatShortFileSize(this, downloads.completedBytes())) else getString(R.string.map_download_preparing)
        val lines = mutableListOf<String>()
        if (downloads.sectionCount() > 1) lines.add(getString(R.string.map_download_batch_progress,
            downloads.currentSection(), downloads.sectionCount()))
        lines.add(summary)
        if (batch) lines.add(getString(R.string.map_download_area_progress, percent))
        else if (total > 0) lines.add(getString(R.string.map_download_remaining, percent, (total - completed).coerceAtLeast(0)))
        if (downloads.isRetrying) lines.add(getString(R.string.map_download_retrying))
        downloadProgressLabel?.text = lines.joinToString("\n")
    }

    private fun downloadError(error: String?) {
        Log.w("MapLibreAct", error ?: "Unknown offline map error")
        if (!isFinishing && !isDestroyed) {
            Toast.makeText(this, R.string.map_download_failed, Toast.LENGTH_LONG).show()
        }
    }

    private fun showSavedMap(area: OfflineMapDownloads.SavedArea) {
        area.status(object : OfflineMapDownloads.StatusCallback {
            override fun loaded(complete: Boolean, bytes: Long) {
                if (isFinishing || isDestroyed) return
                val dialog = offlineDialog().setTitle(area.name)
                val rename = android.widget.Button(dialog.context, null, 0, R.style.RoundedDialogButton).apply {
                    setText(R.string.map_download_rename)
                }
                val panel = downloadPanel(dialog.context).apply {
                    addView(TextView(context).apply {
                        text = if (complete) Formatter.formatShortFileSize(context, bytes)
                            else getString(R.string.map_download_incomplete)
                    })
                    addView(rename)
                }
                dialog.setView(panel)
                    .setNegativeButton(android.R.string.cancel, null)
                    .setNeutralButton(R.string.map_download_delete) { _, _ -> deleteSavedMap(area) }
                if (complete && offlineTiles == null) {
                    dialog.setPositiveButton(R.string.map_download_show) { _, _ ->
                        if (targetcall.isNotEmpty()) {
                            stopFollowStation()
                            reloadMap()
                        }
                        map?.let(area::show)
                        val switchBasemap = usesOpenStreetMap()
                        if (switchBasemap) {
                            MapModes.setDefault(prefs, "maplibre")
                            invalidateOptionsMenu()
                        }
                        if (switchBasemap || usingEmptyStyle) {
                            mapPreferences = null
                            reloadBasemap()
                        }
                    }
                }
                val shown = dialog.show()
                rename.setOnClickListener {
                    shown.dismiss()
                    editAreaName(area.name, R.string.map_download_rename, R.string.map_download_save) { name ->
                        area.rename(name) { error -> downloadError(error) }
                    }
                }
            }

            override fun failed(error: String?) = downloadError(error)
        })
    }

    private fun deleteSavedMap(area: OfflineMapDownloads.SavedArea) {
        offlineDialog().setMessage(getString(R.string.map_download_confirm_delete, area.name))
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(R.string.map_download_delete) { _, _ -> area.delete { error -> downloadError(error) } }
            .show()
    }

    private fun loadFallback(showMessage: Boolean) {
        val ready = map ?: return
        if (style != null || usingEmptyStyle || isFinishing) return
        usingEmptyStyle = true
        osmAttribution.visibility = View.GONE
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
        if (isCoordinateChooser || capturingArea || areaDialog != null) return false
        val radius = 14 * metrics.density
        val candidates = stations.filter {
            val marker = MapLibreGeometry.toScreen(ready, it.lat, it.lon)
            abs(marker.x - screen.x) <= radius && abs(marker.y - screen.y) <= radius
        }.distinctBy { it.call }
        if (candidates.size == 1) selected(candidates.first().call)
        else if (candidates.isNotEmpty()) showStationPicker(candidates, selected)
        return candidates.isNotEmpty()
    }

    private fun showStationPicker(candidates: List<Station>, selected: (String) -> Unit) {
        hideStationPreview()
        val dialog = Dialog(this).apply {
            requestWindowFeature(Window.FEATURE_NO_TITLE)
            setContentView(R.layout.map_station_picker)
            setCanceledOnTouchOutside(true)
        }
        val list = dialog.findViewById<ListView>(R.id.map_station_choices)
        val iconSize = (24 * metrics.density).roundToInt()
        list.adapter = object : ArrayAdapter<Station>(
            this@MapLibreAct, R.layout.map_station_picker_row, android.R.id.text1, candidates
        ) {
            override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
                val row = super.getView(position, convertView, parent) as TextView
                val station = candidates[position]
                row.text = station.call
                val icon = BitmapDrawable(resources, symbolBitmap(validateSymbol(station.symbol), iconSize))
                icon.setBounds(0, 0, iconSize, iconSize)
                row.setCompoundDrawablesRelative(icon, null, null, null)
                return row
            }
        }
        list.setOnItemClickListener { _, _, position, _ ->
            dialog.dismiss()
            selected(candidates[position].call)
        }
        dialog.findViewById<View>(R.id.map_station_picker_close).setOnClickListener { dialog.cancel() }
        dialog.show()
        dialog.window?.apply {
            setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
            setGravity(Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL)
            val margin = (12 * metrics.density).roundToInt()
            val maxWidth = (480 * metrics.density).roundToInt()
            setLayout(minOf(metrics.widthPixels - 2 * margin, maxWidth), ViewGroup.LayoutParams.WRAP_CONTENT)
            attributes = attributes.apply { y = (88 * metrics.density).roundToInt() }
        }
        list.layoutParams = list.layoutParams.apply {
            val rowHeight = resources.getDimensionPixelSize(R.dimen.map_station_picker_row_height)
            val contentHeight = rowHeight * candidates.size + list.dividerHeight * (candidates.size - 1)
            height = minOf(contentHeight, maxOf(rowHeight, metrics.heightPixels * 2 / 5))
        }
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
        if (capturingArea || areaDialog != null) return
        val ready = map ?: return
        if (targetcall.isEmpty() || isCoordinateChooser) return
        val station = stations.find { it.call == targetcall } ?: return
        val zoom = if (zoomToStation) 14.0 else null
        zoomToStation = false
        MapLibreGeometry.move(ready, station.lat, station.lon, zoom)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        hideStationPreview()
        setIntent(intent)
        val call = getTargetCall()
        if (call.isNotEmpty()) startFollowStation(call) else stopFollowStation()
        if (map != null) reloadMap()
    }

    override fun setMapMode(mode: MapMode) {
        if (mode.activityClassName == MapLibreAct::class.java.name) reloadBasemap()
        else super.setMapMode(mode)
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

    override fun isMapReady() = map != null

    override fun resetNorth() {
        map?.let(MapLibreGeometry::resetNorth)
    }

    override fun centerMap(lat: Double, lon: Double) {
        map?.let { MapLibreGeometry.move(it, lat, lon, null) }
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
        downloads.setListener { complete, error ->
            if (downloads.isBusy) updateDownloadProgress()
            else {
                downloadDialog?.dismiss()
                error?.let(::downloadError)
                if (complete) Toast.makeText(this, R.string.map_download_complete, Toast.LENGTH_SHORT).show()
            }
        }
        if (downloads.isBusy) {
            if (restoreDownloadDialog) showDownloadProgress()
            updateDownloadProgress()
        } else {
            downloadDialog?.dismiss()
        }
        restoreDownloadDialog = false
        updateCameraReadouts()
        if (map != null) {
            if (usingEmptyStyle && isOnline()) mapPreferences = null
            reloadBasemap()
            reloadMap()
        }
    }
    override fun onPause() {
        map?.let(MapLibreGeometry::cameraPosition)?.let {
            saveMapViewPosition(it[0].toFloat(), it[1].toFloat(), it[2].toFloat())
        }
        if (::mapView.isInitialized) {
            downloads.setListener(null)
            mapView.onPause()
        }
        super.onPause()
    }
    override fun onStop() {
        if (::mapView.isInitialized) mapView.onStop()
        super.onStop()
    }
    override fun onDestroy() {
        downloadDialog?.dismiss()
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
        state.putBoolean("offlineDownloadDialogVisible", downloadDialog?.isShowing == true)
        if (::mapView.isInitialized) mapView.onSaveInstanceState(state)
    }
}
