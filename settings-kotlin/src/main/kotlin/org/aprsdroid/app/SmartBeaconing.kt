package org.aprsdroid.app

import android.location.Location
import android.location.LocationManager
import android.util.Log
import android.widget.Toast
import kotlin.math.abs
import kotlin.math.max
import org.aprsdroid.app.settings.R

class SmartBeaconing(host: LocationTrackingHost) :
    GpsLocationTracker(host, "APRSdroid.SmartBeaconing") {
    private var started = false

    override fun start(singleShot: Boolean): String {
        lastLocation = null
        if (!started) {
            try {
                locationManager.requestLocationUpdates(LocationManager.GPS_PROVIDER, 0, 0f, this)
                started = true
            } catch (error: IllegalArgumentException) {
                reportGpsError(error)
            } catch (error: SecurityException) {
                reportGpsError(error)
            }
        }
        return host.context.getString(R.string.p_source_smart)
    }

    private fun reportGpsError(error: RuntimeException) {
        host.postAbort(host.context.getString(R.string.service_sm_no_gps) + "\n" + error.message)
    }

    override fun stop() {
        if (started) locationManager.removeUpdates(this)
        started = false
    }

    private fun convertSpeed(speed: Float): Float = speed / if (isMetric) 3.6f else 2.23694f

    private fun speedRate(speed: Float): Int {
        val converted = convertSpeed(speed)
        val fastSpeed = convertSpeed(host.getInt("sb.fastspeed", 100).toFloat())
        val fastRate = host.getInt("sb.fastrate", 60)
        val slowSpeed = convertSpeed(host.getInt("sb.slowspeed", 5).toFloat())
        val slowRate = host.getInt("sb.slowrate", 1200)
        return when {
            converted <= slowSpeed -> slowRate
            converted >= fastSpeed -> fastRate
            else -> (fastRate + (slowRate - fastRate) * (fastSpeed - converted) /
                (fastSpeed - slowSpeed)).toInt()
        }
    }

    private fun cornerPeg(location: Location, previous: Location): Boolean {
        val turnTime = host.getInt("sb.turntime", 15)
        val turnMin = host.getInt("sb.turnmin", 10)
        val turnSlope = host.getInt("sb.turnslope", 240).toDouble()
        val elapsed = (location.time - previous.time) / 1000
        if (!location.hasBearing() || location.speed == 0f) return false
        if (!previous.hasBearing()) return elapsed >= turnTime
        val delta = abs(location.bearing - previous.bearing) % 360
        val turn = if (delta <= 180) delta else 360 - delta
        val threshold = turnMin + turnSlope / (location.speed * if (isMetric) 3.6 else 2.23693629)
        return elapsed >= turnTime && turn > threshold
    }

    private fun shouldPost(location: Location): Boolean {
        val previous = lastLocation ?: return true
        if (cornerPeg(location, previous)) return true
        val time = location.time - previous.time
        val estimated = location.distanceTo(previous) * 1000 / time
        val speed = max(max(estimated, location.speed), previous.speed)
        return time / 1000 >= speedRate(speed)
    }

    override fun onLocationChanged(location: Location) {
        if (shouldPost(location)) postLocation(location)
    }

    override fun onProviderDisabled(provider: String) {
        Log.d(tag, "onProviderDisabled: $provider")
        if (provider == LocationManager.GPS_PROVIDER) {
            Toast.makeText(host.context, R.string.service_sm_no_gps, Toast.LENGTH_LONG).show()
        }
    }
}
