package org.aprsdroid.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.location.LocationManager
import android.os.Bundle
import android.widget.Toast
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class LocationPrefs : XmlPreferenceActivity(R.xml.location), SharedPreferences.OnSharedPreferenceChangeListener {
    private val prefs by lazy { PrefsWrapper(this) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        addPreferencesFromResource(LocationSource.preferenceResource(prefs))
        preferenceScreen.sharedPreferences.registerOnSharedPreferenceChangeListener(this)
    }

    override fun onDestroy() {
        preferenceScreen.sharedPreferences.unregisterOnSharedPreferenceChangeListener(this)
        super.onDestroy()
    }

    override fun onSharedPreferenceChanged(preferences: SharedPreferences, key: String?) {
        when (key) {
            "loc_source", "manual_lat", "manual_lon" -> {
                preferenceScreen = null
                loadPreferences()
                addPreferencesFromResource(LocationSource.preferenceResource(prefs))
            }
        }
    }

    override fun onNewIntent(intent: Intent?) {
        when (intent?.dataString) {
            "gps2manual" -> if (PermissionRequests.request(this, GPS_PERMISSIONS, REQUEST_GPS)) useLastFix()
            "chooseOnMap" -> startActivityForResult(MapModes.defaultMapMode(this, prefs).intent(this)
                .putExtra("info", R.string.p_source_from_map_save), REQUEST_MAP)
        }
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == REQUEST_MAP && resultCode == RESULT_OK && data != null) {
            savePosition(data.getFloatExtra("lat", 0f).toString(), data.getFloatExtra("lon", 0f).toString())
        } else {
            super.onActivityResult(requestCode, resultCode, data)
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, results: IntArray) {
        if (requestCode != REQUEST_GPS) {
            super.onRequestPermissionsResult(requestCode, permissions, results)
            return
        }
        val denied = PermissionRequests.denied(permissions, results)
        if (denied.isEmpty()) useLastFix()
        else PermissionRequests.showFailure(this, R.string.p_source_get_last, denied, Runnable {})
    }

    private fun useLastFix() {
        val manager = getSystemService(Context.LOCATION_SERVICE) as LocationManager
        val fix = PeriodicGPS.bestProvider(manager)?.let { manager.getLastKnownLocation(it) }
        if (fix != null) savePosition(fix.latitude.toString(), fix.longitude.toString())
        else Toast.makeText(this, getString(R.string.map_track_unknown, prefs.getCallsign()), Toast.LENGTH_SHORT).show()
    }

    private fun savePosition(latitude: String, longitude: String) {
        prefs.prefs.edit().putString("manual_lat", latitude).putString("manual_lon", longitude).commit()
    }

    private companion object {
        const val REQUEST_GPS = 101
        const val REQUEST_MAP = 102
        val GPS_PERMISSIONS = arrayOf(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION)
    }
}
