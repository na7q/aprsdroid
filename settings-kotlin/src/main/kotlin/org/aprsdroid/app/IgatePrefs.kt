package org.aprsdroid.app

import android.content.Intent
import android.content.SharedPreferences
import android.os.Bundle
import android.preference.CheckBoxPreference
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class IgatePrefs : XmlPreferenceActivity(R.xml.igate), SharedPreferences.OnSharedPreferenceChangeListener {
    private val prefs by lazy { PrefsWrapper(this) }
    private val enableIgate by lazy { findPreference("p.igating") as CheckBoxPreference }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        preferenceScreen.sharedPreferences.registerOnSharedPreferenceChangeListener(this)
        TrackingToolbar.observeStatus(listView) { refreshIgateAvailability() }
        refreshIgateAvailability()
        updateIgate()
    }

    override fun onDestroy() {
        preferenceScreen.sharedPreferences.unregisterOnSharedPreferenceChangeListener(this)
        super.onDestroy()
    }

    override fun onSharedPreferenceChanged(preferences: SharedPreferences, key: String?) {
        when (key) {
            "proto" -> refreshIgateAvailability()
            "p.igating" -> updateIgate()
        }
    }

    private fun refreshIgateAvailability() {
        val status = AprsService.hubStatus
        val directAprsIs = status.rf == AprsService.LinkState.OFF &&
            status.aprsIs != AprsService.LinkState.OFF
        val unavailable = prefs.getProto() == "aprsis" || directAprsIs
        enableIgate.isEnabled = !unavailable
        enableIgate.setSummaryOn(if (unavailable) R.string.p_igating_requires_rf else R.string.p_igating_enabled_summary)
        enableIgate.setSummaryOff(if (unavailable) R.string.p_igating_requires_rf else R.string.p_igating_disabled_summary)
    }

    private fun updateIgate() {
        val enabled = enableIgate.isChecked
        val action = if (enabled) "org.aprsdroid.app.IGATE_START" else "org.aprsdroid.app.IGATE_STOP"
        val intent = Intent(action).setClassName(this, "org.aprsdroid.app.AprsService")
        startService(intent)
    }
}
