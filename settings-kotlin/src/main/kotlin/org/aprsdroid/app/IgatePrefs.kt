package org.aprsdroid.app

import android.content.Intent
import android.content.SharedPreferences
import android.os.Bundle
import android.preference.CheckBoxPreference
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class IgatePrefs : XmlPreferenceActivity(R.xml.igate), SharedPreferences.OnSharedPreferenceChangeListener {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        preferenceScreen.sharedPreferences.registerOnSharedPreferenceChangeListener(this)
        updateIgate()
    }

    override fun onDestroy() {
        preferenceScreen.sharedPreferences.unregisterOnSharedPreferenceChangeListener(this)
        super.onDestroy()
    }

    override fun onSharedPreferenceChanged(preferences: SharedPreferences, key: String?) {
        if (key == "p.igating") updateIgate()
    }

    private fun updateIgate() {
        val enabled = (findPreference("p.igating") as CheckBoxPreference).isChecked
        val action = if (enabled) "org.aprsdroid.app.IGATE_START" else "org.aprsdroid.app.IGATE_STOP"
        val intent = Intent(action).setClassName(this, "org.aprsdroid.app.AprsService")
        startService(intent)
    }
}
