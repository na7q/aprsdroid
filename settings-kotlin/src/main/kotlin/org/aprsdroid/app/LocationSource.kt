package org.aprsdroid.app

import android.Manifest
import org.aprsdroid.app.settings.R

object LocationSource {
    private fun selection(prefs: PrefsWrapper): String? = prefs.getString("loc_source", "smartbeaconing")

    @JvmStatic
    fun create(host: LocationTrackingHost, prefs: PrefsWrapper): LocationTracker =
        when (selection(prefs)) {
            "periodic" -> PeriodicGPS(host)
            "manual" -> FixedPosition(host)
            else -> SmartBeaconing(host)
        }

    fun preferenceResource(prefs: PrefsWrapper): Int = when (selection(prefs)) {
        "periodic" -> if (prefs.isMetric()) R.xml.location_periodic else R.xml.location_periodic_imperial
        "manual" -> R.xml.location_manual
        else -> if (prefs.isMetric()) R.xml.location_smartbeaconing else R.xml.location_smartbeaconing_imperial
    }

    @JvmStatic
    fun getPermissions(prefs: PrefsWrapper): Set<String> =
        if (selection(prefs) == "manual") emptySet() else setOf(
            Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION)
}
