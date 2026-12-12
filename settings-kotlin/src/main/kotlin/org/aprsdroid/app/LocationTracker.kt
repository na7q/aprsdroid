package org.aprsdroid.app

import android.content.Context
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.os.Bundle
import android.os.Handler
import android.util.Log

interface LocationTracker {
    fun start(singleShot: Boolean): String
    fun stop()
}

interface LocationTrackingHost {
    val context: Context
    val handler: Handler
    val running: Boolean

    fun getString(key: String, defaultValue: String): String
    fun getInt(key: String, defaultValue: Int): Int
    fun getFloat(key: String, defaultValue: Float): Float
    fun getBoolean(key: String, defaultValue: Boolean): Boolean
    fun postLocation(location: Location)
    fun postAbort(message: String)
}

abstract class GpsLocationTracker(protected val host: LocationTrackingHost, protected val tag: String) :
    LocationTracker, LocationListener {
    protected val isMetric = host.getString("p.units", "1") == "1"
    protected val locationManager by lazy {
        host.context.getSystemService(Context.LOCATION_SERVICE) as LocationManager
    }
    protected var lastLocation: Location? = null

    protected fun postLocation(location: Location) {
        lastLocation = location
        host.postLocation(location)
    }

    override fun onProviderEnabled(provider: String) {
        Log.d(tag, "onProviderEnabled: $provider")
    }

    override fun onStatusChanged(provider: String, status: Int, extras: Bundle?) {
        Log.d(tag, "onStatusChanged: $provider")
    }
}
