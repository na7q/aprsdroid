package org.aprsdroid.app

import android.content.SharedPreferences
import android.os.Bundle
import android.preference.CheckBoxPreference
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class DigiPrefs : XmlPreferenceActivity(R.xml.digi), SharedPreferences.OnSharedPreferenceChangeListener {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        preferenceScreen.sharedPreferences.registerOnSharedPreferenceChangeListener(this)
        updateCheckBoxes()
    }

    override fun onDestroy() {
        preferenceScreen.sharedPreferences.unregisterOnSharedPreferenceChangeListener(this)
        super.onDestroy()
    }

    override fun onSharedPreferenceChanged(preferences: SharedPreferences, key: String?) {
        if (key == "p.digipeating" || key == "p.regenerate") updateCheckBoxes()
    }

    private fun updateCheckBoxes() {
        val digipeat = findPreference("p.digipeating") as CheckBoxPreference
        val regenerate = findPreference("p.regenerate") as CheckBoxPreference
        regenerate.isEnabled = !digipeat.isChecked
        digipeat.isEnabled = !regenerate.isChecked
    }
}
