package org.aprsdroid.app

import java.util.ArrayList

import android.app.{Activity, AlertDialog}
import android.content.{Context, DialogInterface}
import android.net.ConnectivityManager
import android.graphics.{Bitmap, Canvas, Color, Paint, Typeface}
import android.os.Bundle
import android.view.{KeyEvent, View}
import android.widget.{FrameLayout, Toast}
import org.json.{JSONArray, JSONObject}
import org.maplibre.android.MapLibre
import org.maplibre.android.camera.CameraUpdateFactory
import org.maplibre.android.geometry.LatLng
import org.maplibre.android.maps.{MapLibreMap, MapView, OnMapReadyCallback, Style}
import org.maplibre.android.style.expressions.Expression.{eq => matches, get, image, literal}
import org.maplibre.android.style.layers.{CircleLayer, LineLayer, SymbolLayer}
import org.maplibre.android.style.layers.PropertyFactory._
import org.maplibre.android.style.sources.GeoJsonSource

import scala.collection.JavaConverters._
import scala.collection.mutable

class MapLibreAct extends Activity with MapLoaderBase {
	private val styleUrl = "https://tiles.openfreemap.org/styles/liberty"
	private val emptyStyle = """{"version":8,"sources":{},"layers":[{"id":"background","type":"background","paint":{"background-color":"#eee"}}]}"""
	private var mapView: MapView = _
	private val dataSource = "aprs-station-data"
	private val registeredSymbols = mutable.Set.empty[String]
	private val registeredLabels = mutable.Set.empty[String]
	private lazy val metrics = getResources.getDisplayMetrics
	private var map: MapLibreMap = _
	private var style: Style = _
	private var stations = new ArrayList[Station]()
	private var zoomToStation = false
	private var usingEmptyStyle = false
	private lazy val loading = findViewById[View](R.id.loading)
	private val styleTimeout = new Runnable {
		override def run(): Unit = loadFallback(showMessage = true)
	}
	override protected def loadMovementHistory = true

	override def onCreate(savedState: Bundle): Unit = {
		super.onCreate(savedState)
		if (!(new MapLibreMode).isAvailable(this)) {
			val controls = new FrameLayout(this)
			getLayoutInflater.inflate(R.layout.mapcontrols, controls, true)
			setContentView(controls)
			Toast.makeText(this, R.string.map_maplibre_unavailable, Toast.LENGTH_LONG).show()
			finish()
			return
		}
		MapLibre.getInstance(this)
		setContentView(R.layout.maplibreview)
		mapView = findViewById[MapView](R.id.mapview)
		mapView.onCreate(savedState)
		mapView.addOnDidFailLoadingMapListener(new MapView.OnDidFailLoadingMapListener {
			override def onDidFailLoadingMap(error: String): Unit =
				loadFallback(showMessage = true)
		})
		mapView.getMapAsync(new OnMapReadyCallback {
			override def onMapReady(ready: MapLibreMap): Unit = {
				if (isFinishing) return
				map = ready
				loadMapViewPosition()
				showCoordinates()
				if (targetcall.nonEmpty) startFollowStation(targetcall)
				map.addOnCameraMoveListener(new MapLibreMap.OnCameraMoveListener {
					override def onCameraMove(): Unit = showCoordinates()
				})
				map.addOnCameraMoveStartedListener(new MapLibreMap.OnCameraMoveStartedListener {
					override def onCameraMoveStarted(reason: Int): Unit = {
						if (reason == MapLibreMap.OnCameraMoveStartedListener.REASON_API_GESTURE && targetcall.nonEmpty) {
							stopFollowStation()
							reloadMap()
						}
					}
				})
				map.addOnMapClickListener(new MapLibreMap.OnMapClickListener {
					override def onMapClick(point: LatLng): Boolean = selectStation(point) { call =>
						if (call == targetcall) openDetails(call)
						else {
							startFollowStation(call)
							followStation()
							reloadMap()
						}
					}
				})
				map.addOnMapLongClickListener(new MapLibreMap.OnMapLongClickListener {
					override def onMapLongClick(point: LatLng): Boolean =
						selectStation(point)(openDetails)
				})
				val connectivity = getSystemService(Context.CONNECTIVITY_SERVICE).asInstanceOf[ConnectivityManager]
				if (Option(connectivity.getActiveNetworkInfo).exists(_.isConnected)) {
					mapView.postDelayed(styleTimeout, 12000)
					map.setStyle(new Style.Builder().fromUri(styleUrl), styleLoaded)
				} else {
					loadFallback(showMessage = false)
				}
				startLoading()
			}
		})
	}

	private def loadFallback(showMessage: Boolean): Unit = {
		if (map == null || style != null || usingEmptyStyle || isFinishing) return
		usingEmptyStyle = true
		mapView.removeCallbacks(styleTimeout)
		if (showMessage)
			Toast.makeText(this, R.string.map_maplibre_style_failed, Toast.LENGTH_LONG).show()
		map.setStyle(new Style.Builder().fromJson(emptyStyle), styleLoaded)
	}

	private val styleLoaded = new Style.OnStyleLoaded {
		override def onStyleLoaded(loaded: Style): Unit = {
			if (isFinishing) return
			mapView.removeCallbacks(styleTimeout)
			style = loaded
			registeredSymbols.clear()
			registeredLabels.clear()
			style.addSource(new GeoJsonSource(dataSource))
			style.addLayer(new LineLayer("aprs-trails", dataSource)
				.withProperties(lineColor(0xffc43d32), lineWidth(2.5f), lineOpacity(0.75f)))
			style.addLayer(new CircleLayer("aprs-trail-points", dataSource)
				.withFilter(matches(get("role"), literal("trail")))
				.withProperties(circleColor(0xffc43d32), circleRadius(2f), circleOpacity(0.75f)))
			if (!isCoordinateChooser) {
				val stationFilter = matches(get("role"), literal("station"))
				style.addLayer(new SymbolLayer("aprs-symbols", dataSource)
					.withFilter(stationFilter)
					.withProperties(iconImage(image(get("symbol"))),
						iconAllowOverlap(true), iconIgnorePlacement(true),
						iconPitchAlignment("viewport"), iconRotationAlignment("viewport")))
				val callsigns = new SymbolLayer("aprs-callsigns", dataSource)
					.withFilter(stationFilter)
					.withProperties(iconImage(image(get("label"))), iconAnchor("top"),
						iconOffset(Array[java.lang.Float](0f, 14f)),
						iconAllowOverlap(true), iconIgnorePlacement(true),
						iconPitchAlignment("viewport"), iconRotationAlignment("viewport"))
				callsigns.setMinZoom(8f)
				style.addLayer(callsigns)
			}
			renderStations()
		}
	}

	private def selectStation(point: LatLng)(selected: String => Unit): Boolean = {
		if (isCoordinateChooser || map == null) return false
		val projection = map.getProjection
		val screen = projection.toScreenLocation(point)
		val radius = 14 * getResources.getDisplayMetrics.density
		val calls = stations.asScala.filter { station =>
			val marker = projection.toScreenLocation(new LatLng(station.lat, station.lon))
			math.abs(marker.x - screen.x) <= radius && math.abs(marker.y - screen.y) <= radius
		}.map(_.call).distinct
		if (calls.size == 1) selected(calls.head)
		else if (calls.nonEmpty) {
			new AlertDialog.Builder(this).setTitle(R.string.map_select)
				.setItems(calls.map(_.asInstanceOf[CharSequence]).toArray, new DialogInterface.OnClickListener {
					override def onClick(dialog: DialogInterface, which: Int): Unit = selected(calls(which))
				})
				.setNegativeButton(android.R.string.cancel, null).show()
		}
		calls.nonEmpty
	}

	private def coordinates(lat: Double, lon: Double): JSONArray =
		new JSONArray().put(lon).put(lat)

	private def feature(kind: String, points: JSONArray, role: String): JSONObject =
		new JSONObject().put("type", "Feature")
			.put("geometry", new JSONObject().put("type", kind).put("coordinates", points))
			.put("properties", new JSONObject().put("role", role))

	// Use a local bitmap for the callsign so the renderer does not need to fetch glyphs.
	private def callsignBitmap(call: String): Bitmap = {
		val density = metrics.density
		val paint = new Paint(Paint.ANTI_ALIAS_FLAG)
		paint.setTextSize(12 * density)
		paint.setTypeface(Typeface.DEFAULT_BOLD)
		paint.setStrokeWidth(2 * density)
		val font = paint.getFontMetrics
		val padding = 2 * density
		val width = math.ceil(paint.measureText(call) + 2 * padding).toInt
		val height = math.ceil(font.descent - font.ascent + 2 * padding).toInt
		val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
		bitmap.setDensity(metrics.densityDpi)
		val canvas = new Canvas(bitmap)
		val baseline = padding - font.ascent
		paint.setStyle(Paint.Style.STROKE)
		paint.setColor(Color.WHITE)
		canvas.drawText(call, padding, baseline, paint)
		paint.setStyle(Paint.Style.FILL)
		paint.setColor(Color.BLACK)
		canvas.drawText(call, padding, baseline, paint)
		bitmap
	}

	private def renderStations(): Unit = {
		if (style == null || isFinishing) return
		val features = new JSONArray()
		val activeLabels = mutable.Set.empty[String]
		for (station <- stations.asScala) {
			if (station.movelog.size >= 2) {
				val points = new JSONArray()
				station.movelog.foreach(p => points.put(coordinates(p.lat, p.lon)))
				features.put(feature("LineString", points, "trail"))
				features.put(feature("MultiPoint", points, "trail"))
			}
			if (!isCoordinateChooser) {
				val symbol = if (station.symbol != null && station.symbol.length == 2)
					validateSymbol(station.symbol) else "/."
				val symbolId = "aprs-symbol-" + symbol(0).toInt + "-" + symbol(1).toInt
				val labelId = "aprs-call-" + station.call
				if (registeredSymbols.add(symbolId)) {
					val icon = symbol2bitmap(symbol, math.max(1, (24 * metrics.density).round))
					icon.setDensity(metrics.densityDpi)
					style.addImage(symbolId, icon)
				}
				if (registeredLabels.add(labelId)) style.addImage(labelId, callsignBitmap(station.call))
				activeLabels += labelId
				val marker = feature("Point", coordinates(station.lat, station.lon), "station")
				marker.getJSONObject("properties").put("symbol", symbolId).put("label", labelId)
				features.put(marker)
			}
		}
		style.getSourceAs[GeoJsonSource](dataSource).setGeoJson(
			new JSONObject().put("type", "FeatureCollection").put("features", features).toString)
		(registeredLabels -- activeLabels).foreach { label =>
			style.removeImage(label)
			registeredLabels -= label
		}
	}

	override def onStationUpdate(updated: ArrayList[Station]): Unit = {
		stations = updated
		renderStations()
		followStation()
	}

	override def startFollowStation(call: String): Unit = {
		zoomToStation = true
		super.startFollowStation(call)
	}

	private def followStation(): Unit = {
		if (map == null || targetcall.isEmpty || isCoordinateChooser) return
		stations.asScala.find(_.call == targetcall).foreach { station =>
			val position = new LatLng(station.lat, station.lon)
			val update = if (zoomToStation) CameraUpdateFactory.newLatLngZoom(position, 14)
				else CameraUpdateFactory.newLatLng(position)
			zoomToStation = false
			map.moveCamera(update)
		}
	}

	override def onNewIntent(intent: android.content.Intent): Unit = {
		super.onNewIntent(intent)
		setIntent(intent)
		val call = getTargetCall()
		if (call.nonEmpty) startFollowStation(call) else stopFollowStation()
		if (map != null) reloadMap()
	}

	override def setMapMode(mode: MapMode): Unit = {
		if (!mode.isInstanceOf[MapLibreMode]) super.setMapMode(mode)
	}

	override def loadMapViewPosition(lat: Float, lon: Float, zoom: Float): Unit =
		map.moveCamera(CameraUpdateFactory.newLatLngZoom(new LatLng(lat, lon), zoom))

	private def showCoordinates(): Unit = {
		if (map != null && isCoordinateChooser) {
			val center = map.getCameraPosition.target
			updateCoordinateInfo(center.getLatitude.toFloat, center.getLongitude.toFloat)
		}
	}

	override def changeZoom(delta: Int): Unit =
		if (map != null) map.animateCamera(CameraUpdateFactory.zoomBy(delta.toDouble))

	override def onKeyDown(code: Int, event: KeyEvent): Boolean = code match {
		case KeyEvent.KEYCODE_MEDIA_FAST_FORWARD | KeyEvent.KEYCODE_MEDIA_NEXT => changeZoom(1); true
		case KeyEvent.KEYCODE_MEDIA_REWIND | KeyEvent.KEYCODE_MEDIA_PREVIOUS => changeZoom(-1); true
		case KeyEvent.KEYCODE_DPAD_CENTER | KeyEvent.KEYCODE_ENTER if isCoordinateChooser && accept.isEnabled =>
			onClick(accept); true
		case _ => super.onKeyDown(code, event)
	}

	override def onStartLoading(): Unit = loading.setVisibility(View.VISIBLE)
	override def onStopLoading(): Unit = loading.setVisibility(View.GONE)
	override def onStart(): Unit = { super.onStart(); if (mapView != null) mapView.onStart() }
	override def onResume(): Unit = {
		super.onResume()
		if (mapView != null) {
			setKeepScreenOn()
			setVolumeControls()
			mapView.onResume()
			showCoordinates()
			if (map != null) reloadMap()
		}
	}
	override def onPause(): Unit = {
		if (map != null) {
			val position = map.getCameraPosition
			saveMapViewPosition(position.target.getLatitude.toFloat, position.target.getLongitude.toFloat, position.zoom.toFloat)
		}
		if (mapView != null) mapView.onPause()
		super.onPause()
	}
	override def onStop(): Unit = { if (mapView != null) mapView.onStop(); super.onStop() }
	override def onDestroy(): Unit = {
		if (mapView != null) {
			mapView.removeCallbacks(styleTimeout)
			mapView.onDestroy()
		}
		super.onDestroy()
	}
	override def onLowMemory(): Unit = { super.onLowMemory(); if (mapView != null) mapView.onLowMemory() }
	override def onSaveInstanceState(state: Bundle): Unit = {
		super.onSaveInstanceState(state)
		if (mapView != null) mapView.onSaveInstanceState(state)
	}
}
