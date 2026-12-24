package org.aprsdroid.app

import android.content.Context
import android.location.Location
import android.location.LocationManager

internal object OtaLocation {
    private const val MAX_AGE_MS = 15 * 60_000L

    /** The manual position, or the newest recent fix Android already has. */
    fun lastKnown(context: Context, prefs: PrefsWrapper): Location? {
        if (prefs.getString("loc_source", "smartbeaconing") == "manual") {
            return Location("manual").apply {
                latitude = prefs.getStringFloat("manual_lat", 0f).toDouble()
                longitude = prefs.getStringFloat("manual_lon", 0f).toDouble()
            }
        }
        val manager = context.getSystemService(Context.LOCATION_SERVICE) as LocationManager
        return manager.getProviders(true).mapNotNull {
            try {
                manager.getLastKnownLocation(it)
            } catch (_: SecurityException) {
                null
            }
        }.filter { System.currentTimeMillis() - it.time < MAX_AGE_MS }.maxByOrNull { it.time }
    }
}
