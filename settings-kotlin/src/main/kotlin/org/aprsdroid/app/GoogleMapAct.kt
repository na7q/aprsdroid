package org.aprsdroid.app

import android.os.Bundle
import org.aprsdroid.app.settings.R
import org.aprsdroid.app.MapControllerUi.Station
import android.view.View
import com.google.android.gms.maps.CameraUpdateFactory
import com.google.android.gms.maps.GoogleMap
import com.google.android.gms.maps.MapView
import com.google.android.gms.maps.model.BitmapDescriptor
import com.google.android.gms.maps.model.BitmapDescriptorFactory
import com.google.android.gms.maps.model.LatLng
import com.google.android.gms.maps.model.Marker
import com.google.android.gms.maps.model.MarkerOptions
import com.google.maps.android.ui.IconGenerator

class GoogleMapAct : MapScreen() {
    private val loading by lazy { findViewById<View>(R.id.loading) }
    private val mapView by lazy { findViewById<MapView>(R.id.mapview) }
    private var map: GoogleMap? = null
    private val icons = mutableMapOf<String, BitmapDescriptor>()
    private var visibleCallsigns = true
    private var firstLoad = true
    private val markers = mutableMapOf<String, MarkerInfo>()
    private data class MarkerInfo(val icon: Marker, val label: Marker)
    private val drawSize by lazy { (resources.displayMetrics.density * 24).toInt().coerceAtLeast(1) }
    private val iconGenerator by lazy {
        IconGenerator(this).apply {
            setBackground(null)
            setTextAppearance(R.style.MapCallSign)
            setContentPadding(0, 0, 0, 0)
        }
    }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        MapModes.applyGoogleMapsKey(this)
        if (isCoordinateChooser) setContentView(R.layout.googlemapview)
        else SectionNavigation.setContent(this, R.layout.googlemapview, R.id.map, ui)
        mapView.onCreate(state)
        mapView.getMapAsync { ready ->
            if (isFinishing) return@getMapAsync
            map = ready
            loadMapViewPosition()
            setMapMode(MapModes.defaultMapMode(this, prefs))
            ready.setOnMarkerClickListener { marker ->
                if (placeObjectAt(marker.position.latitude, marker.position.longitude)) {
                    return@setOnMarkerClickListener true
                }
                val station = marker.tag as? Station
                if (station == null) false else if (isCoordinateChooser) {
                    startFollowStation(station.call)
                    false
                } else {
                    showStationPreview(station.call, station)
                    true
                }
            }
            ready.setOnMapClickListener { point ->
                if (!placeObjectAt(point.latitude, point.longitude)) hideStationPreview()
            }
            ready.setOnInfoWindowClickListener { marker ->
                if (!placeObjectAt(marker.position.latitude, marker.position.longitude)) {
                    (marker.tag as? Station)?.let { ui.openDetails(it.call) }
                }
            }
            ready.setOnCameraMoveListener { updateCamera(ready) }
            ready.uiSettings.isCompassEnabled = isCoordinateChooser
            ready.uiSettings.isZoomControlsEnabled = true
            if (!isCoordinateChooser) {
                val controlsInset = (72 * resources.displayMetrics.density).toInt()
                ready.setPadding(0, 0, 0, controlsInset)
            }
            visibleCallsigns = ready.cameraPosition.zoom > 8
            startLoading()
        }
    }

    override fun onLowMemory() {
        super.onLowMemory()
        mapView.onLowMemory()
    }
    override fun onStart() {
        super.onStart()
        mapView.onStart()
    }
    override fun onResume() {
        super.onResume()
        ui.setKeepScreenOn()
        ui.setVolumeControls()
        mapView.onResume()
        if (targetcall.isNotEmpty()) startFollowStation(targetcall)
    }
    override fun onSaveInstanceState(state: Bundle) {
        super.onSaveInstanceState(state)
        mapView.onSaveInstanceState(state)
    }
    override fun onPause() {
        super.onPause()
        mapView.onPause()
        map?.cameraPosition?.let { saveMapViewPosition(it.target.latitude.toFloat(), it.target.longitude.toFloat(), it.zoom) }
    }
    override fun onStop() {
        super.onStop()
        mapView.onStop()
    }
    override fun onDestroy() {
        super.onDestroy()
        mapView.onDestroy()
    }
    override fun loadMapViewPosition(lat: Float, lon: Float, zoom: Float) {
        map?.moveCamera(CameraUpdateFactory.newLatLngZoom(LatLng(lat.toDouble(), lon.toDouble()), zoom))
    }
    override fun setMapMode(mode: MapMode) {
        if (mode is GoogleMapMode) map?.mapType = mode.mapType else super.setMapMode(mode)
    }
    override fun onStartLoading() { loading.visibility = View.VISIBLE }
    override fun onStopLoading() {
        loading.visibility = View.GONE
        val marker = markers[targetcall]?.icon ?: return
        if (firstLoad) {
            map?.animateCamera(CameraUpdateFactory.newLatLngZoom(marker.position, 14f))
            marker.showInfoWindow()
            firstLoad = false
        } else map?.animateCamera(CameraUpdateFactory.newLatLng(marker.position))
    }
    override fun isMapReady() = map != null

    override fun resetNorth() {
        val ready = map ?: return
        val camera = com.google.android.gms.maps.model.CameraPosition.Builder(ready.cameraPosition).bearing(0f).build()
        ready.animateCamera(CameraUpdateFactory.newCameraPosition(camera))
    }
    override fun centerMap(lat: Double, lon: Double) {
        map?.animateCamera(CameraUpdateFactory.newLatLng(LatLng(lat, lon)))
    }
    override fun changeZoom(delta: Int) = Unit

    internal override fun onStationUpdate(stations: List<Station>) {
        val ready = map ?: return
        for (station in stations) {
            val position = LatLng(station.lat, station.lon)
            val existing = markers[station.call]
            if (existing != null) {
                existing.icon.position = position
                existing.label.position = position
                existing.icon.tag = station
                existing.label.tag = station
                continue
            }
            val symbol = validateSymbol(station.symbol)
            val descriptor = icons.getOrPut(symbol) {
                BitmapDescriptorFactory.fromBitmap(symbolBitmap(symbol, drawSize))
            }
            val icon = ready.addMarker(MarkerOptions().position(position).anchor(0.5f, 0.5f)
                .flat(true).icon(descriptor).title(station.callQrg()).snippet(station.comment)) ?: continue
            val label = ready.addMarker(MarkerOptions().position(position).anchor(0f, -0.2f)
                .icon(BitmapDescriptorFactory.fromBitmap(iconGenerator.makeIcon(station.call)))
                .visible(visibleCallsigns))
            if (label == null) {
                icon.remove()
                continue
            }
            icon.tag = station
            label.tag = station
            markers[station.call] = MarkerInfo(icon, label)
        }
    }

    private fun updateCamera(ready: GoogleMap) {
        val position = ready.cameraPosition
        val visible = position.zoom > 8
        if (visible != visibleCallsigns) {
            visibleCallsigns = visible
            markers.values.forEach { it.label.isVisible = visible }
        }
        if (isCoordinateChooser) updateCoordinateInfo(position.target.latitude.toFloat(), position.target.longitude.toFloat())
    }
}
