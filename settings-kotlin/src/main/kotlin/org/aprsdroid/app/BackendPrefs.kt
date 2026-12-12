package org.aprsdroid.app

import android.Manifest
import android.content.SharedPreferences
import android.os.Bundle
import android.preference.CheckBoxPreference
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class BackendPrefs : XmlPreferenceActivity(R.xml.backend), SharedPreferences.OnSharedPreferenceChangeListener {
    private val prefs by lazy { PrefsWrapper(this) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        loadBackendPreferences()
        preferenceScreen.sharedPreferences.registerOnSharedPreferenceChangeListener(this)
    }

    override fun onDestroy() {
        preferenceScreen.sharedPreferences.unregisterOnSharedPreferenceChangeListener(this)
        super.onDestroy()
    }

    private fun loadBackendPreferences() {
        addPreferencesFromResource(AprsBackend.protocolPreferenceResource(prefs))
        val backend = AprsBackend.defaultBackendInfo(prefs)
        if (backend.preferenceResource != 0) {
            addPreferencesFromResource(backend.preferenceResource)
            findPreference("passcode")?.setOnPreferenceClickListener {
                PasscodeDialog(this, false).show()
                true
            }
            findPreference("kenwood.gps")?.setOnPreferenceClickListener { preference ->
                val gps = preference as CheckBoxPreference
                if (gps.isChecked) {
                    gps.isChecked = false
                    if (PermissionRequests.request(this, GPS_PERMISSIONS, REQUEST_GPS)) gps.isChecked = true
                }
                true
            }
        }
        val permissions = AprsBackend.defaultBackendPermissions(prefs)
        if (permissions.isNotEmpty()) PermissionRequests.request(this, permissions.toTypedArray(), BACKEND_PERMISSION)
    }

    override fun onSharedPreferenceChanged(preferences: SharedPreferences, key: String?) {
        if (key in RELOAD_KEYS) {
            preferenceScreen = null
            loadPreferences()
            loadBackendPreferences()
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, results: IntArray) {
        val denied = PermissionRequests.denied(permissions, results)
        if (denied.isNotEmpty()) {
            PermissionRequests.showFailure(this, R.string.p_conn_kwd_gps, denied, Runnable {})
        } else if (requestCode == REQUEST_GPS) {
            (findPreference("kenwood.gps") as? CheckBoxPreference)?.isChecked = true
        }
    }

    private companion object {
        const val BACKEND_PERMISSION = 1000
        const val REQUEST_GPS = 1010
        val RELOAD_KEYS = setOf("proto", "link", "aprsis", "afsk", "afsk300.ptt", "varahf.ptt")
        val GPS_PERMISSIONS = arrayOf(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION)
    }
}
