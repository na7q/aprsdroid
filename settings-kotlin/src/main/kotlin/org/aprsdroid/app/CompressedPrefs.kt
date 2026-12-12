package org.aprsdroid.app

import org.aprsdroid.app.settings.R

import android.content.SharedPreferences
import android.os.Bundle
import android.preference.CheckBoxPreference
import android.preference.ListPreference
import android.util.Log

@Suppress("DEPRECATION")
class CompressedPrefs : XmlPreferenceActivity(R.xml.compressed), SharedPreferences.OnSharedPreferenceChangeListener {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        preferenceScreen.sharedPreferences.registerOnSharedPreferenceChangeListener(this)
        updateCheckBoxState()
    }

    override fun onDestroy() {
        preferenceScreen.sharedPreferences.unregisterOnSharedPreferenceChangeListener(this)
        super.onDestroy()
    }

    override fun onSharedPreferenceChanged(preferences: SharedPreferences, key: String?) {
        when (key) {
            "compressed_location", "compressed_mice" -> updateCheckBoxState()
            "p__location_mice_status" -> {
                val status = findPreference(key) as ListPreference
                Log.d("CompressedPrefs", "Selected Location Mice Status: ${status.value}")
            }
        }
    }

    private fun updateCheckBoxState() {
        val compressedLocation = findPreference("compressed_location") as CheckBoxPreference
        val compressedMice = findPreference("compressed_mice") as CheckBoxPreference
        val miceStatus = findPreference("p__location_mice_status") as ListPreference
        miceStatus.isEnabled = !compressedLocation.isChecked
        compressedMice.isEnabled = !compressedLocation.isChecked
        compressedLocation.isEnabled = !compressedMice.isChecked
    }
}
