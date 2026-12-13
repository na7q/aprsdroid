package org.aprsdroid.app

import android.Manifest
import android.content.SharedPreferences
import android.os.Bundle
import android.preference.CheckBoxPreference
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class BackendPrefs : XmlPreferenceActivity(R.xml.backend), SharedPreferences.OnSharedPreferenceChangeListener {
    private val prefs by lazy { PrefsWrapper(this) }
    private var blePicker: BleDevicePicker? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        loadBackendPreferences()
        preferenceScreen.sharedPreferences.registerOnSharedPreferenceChangeListener(this)
    }

    override fun onStop() {
        blePicker?.close()
        super.onStop()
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
            if (backend.preferenceResource == R.xml.backend_ble) {
                findPreference(BleDevicePicker.ADDRESS_KEY)?.let { preference ->
                    val picker = BleDevicePicker(this, preference, preferenceScreen.sharedPreferences)
                    blePicker = picker
                    preference.setOnPreferenceClickListener {
                        if (PermissionRequests.request(this, BleDevicePicker.permissions(), REQUEST_BLE_SCAN)) {
                            picker.show()
                        }
                        true
                    }
                }
            }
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
            blePicker?.close()
            blePicker = null
            preferenceScreen = null
            loadPreferences()
            loadBackendPreferences()
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, results: IntArray) {
        val denied = PermissionRequests.denied(permissions, results)
        if (requestCode == REQUEST_BLE_SCAN) {
            if (results.isEmpty()) return
            if (denied.isEmpty()) blePicker?.show()
            else PermissionRequests.showFailure(this, R.string.p_link_ble, denied, Runnable {})
            return
        }
        if (denied.isNotEmpty()) {
            PermissionRequests.showFailure(this, R.string.p_conn_kwd_gps, denied, Runnable {})
        } else if (requestCode == REQUEST_GPS) {
            (findPreference("kenwood.gps") as? CheckBoxPreference)?.isChecked = true
        }
    }

    private companion object {
        const val BACKEND_PERMISSION = 1000
        const val REQUEST_GPS = 1010
        const val REQUEST_BLE_SCAN = 1020
        val RELOAD_KEYS = setOf("proto", "link", "aprsis", "afsk", "afsk300.ptt", "varahf.ptt")
        val GPS_PERMISSIONS = arrayOf(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION)
    }
}
