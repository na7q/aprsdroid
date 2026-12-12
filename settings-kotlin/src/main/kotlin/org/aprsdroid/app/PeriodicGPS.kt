package org.aprsdroid.app

import android.content.Context
import android.location.Criteria
import android.location.Location
import android.location.LocationManager
import android.util.Log
import android.widget.Toast
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class PeriodicGPS(host: LocationTrackingHost) :
    GpsLocationTracker(host, "APRSdroid.PeriodicGPS") {
    private var fastLocation: Location? = null

    override fun start(singleShot: Boolean): String {
        fastLocation = null
        lastLocation = null
        stop()
        requestLocations(singleShot)
        return host.context.getString(R.string.p_source_periodic)
    }

    override fun stop() {
        locationManager.removeUpdates(this)
    }

    private fun updateDistance(): Float {
        val distance = host.getInt("distance", 10)
        return if (isMetric) distance.toFloat() else (distance * 0.621371).toFloat()
    }

    private fun fastLaneInterval(): Int =
        if (host.getString("gps_activation", "med") == "med") FAST_LANE_MS else 0

    private fun requestLocations(stayOn: Boolean) {
        val interval = host.getInt("interval", 10) * 60000
        val distance = updateDistance() * 1000
        try {
            val provider = requireNotNull(bestProvider(locationManager))
            if (stayOn || host.getString("gps_activation", "med") == "always") {
                locationManager.requestLocationUpdates(provider, 0, 0f, this)
            } else {
                locationManager.requestLocationUpdates(provider,
                    (interval - fastLaneInterval()).toLong(), distance, this)
            }
            if (host.getBoolean("netloc", false)) {
                locationManager.requestLocationUpdates(LocationManager.NETWORK_PROVIDER,
                    interval.toLong(), distance, this)
            }
        } catch (error: IllegalArgumentException) {
            reportLocationError(error)
        } catch (error: SecurityException) {
            reportLocationError(error)
        }
    }

    private fun reportLocationError(error: RuntimeException) {
        host.postAbort(host.context.getString(R.string.service_no_location) + "\n" + error.message)
    }

    private fun startFastLane() {
        Log.d(tag, "switching to fast lane")
        locationManager.removeUpdates(this)
        requestLocations(true)
        host.handler.postDelayed({ stopFastLane() }, FAST_LANE_MS.toLong())
    }

    private fun stopFastLane() {
        if (!host.running) return
        Log.d(tag, "switching to slow lane")
        fastLocation?.let { postLocation(it) }
        fastLocation = null
        locationManager.removeUpdates(this)
        requestLocations(false)
    }

    override fun onLocationChanged(location: Location) {
        val interval = host.getInt("interval", 10) * 60000
        val distance = updateDistance()
        val previous = lastLocation
        if (previous != null && (location.time - previous.time < interval - fastLaneInterval() ||
                location.distanceTo(previous) < distance)) return

        if (host.getString("gps_activation", "med") == "med" &&
                location.provider == LocationManager.GPS_PROVIDER) {
            val alreadyFast = fastLocation != null
            fastLocation = location
            if (!alreadyFast) startFastLane()
            return
        }
        postLocation(location)
    }

    override fun onProviderDisabled(provider: String) {
        Log.d(tag, "onProviderDisabled: $provider")
        val networkAvailable = LocationManager.NETWORK_PROVIDER in locationManager.getProviders(true)
        if (provider == LocationManager.GPS_PROVIDER &&
            !(networkAvailable && host.getBoolean("netloc", false))) {
            Toast.makeText(host.context, R.string.service_no_location, Toast.LENGTH_LONG).show()
        }
    }

    companion object {
        private const val FAST_LANE_MS = 30000

        @JvmStatic
        fun bestProvider(manager: LocationManager): String? =
            manager.getBestProvider(Criteria().apply { accuracy = Criteria.ACCURACY_FINE }, false)

        @JvmStatic
        fun bestProvider(context: Context): String? =
            bestProvider(context.getSystemService(Context.LOCATION_SERVICE) as LocationManager)
    }
}
