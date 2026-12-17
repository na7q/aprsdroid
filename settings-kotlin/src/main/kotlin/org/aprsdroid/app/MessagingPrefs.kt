package org.aprsdroid.app

import org.aprsdroid.app.settings.R

import android.content.SharedPreferences
import android.os.Bundle
import android.preference.ListPreference

@Suppress("DEPRECATION")
class MessagingPrefs : XmlPreferenceActivity(R.xml.messaging), SharedPreferences.OnSharedPreferenceChangeListener {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val groupDuplicateFilter = findPreference("p.group_duplicate_filter") as ListPreference
        groupDuplicateFilter.value = preferenceScreen.sharedPreferences.groupDuplicateFilter()
        preferenceScreen.sharedPreferences.registerOnSharedPreferenceChangeListener(this)
    }

    override fun onDestroy() {
        preferenceScreen.sharedPreferences.unregisterOnSharedPreferenceChangeListener(this)
        super.onDestroy()
    }

    override fun onSharedPreferenceChanged(preferences: SharedPreferences, key: String?) {
        when (key) {
            "p.messaging", "p.retry", "p.ackdupetoggle", "p.ackdupe", "p.msgdupetoggle",
            "p.msgdupetime", "p.msgidoff" -> {
                preferenceScreen = null
                loadPreferences()
            }
        }
    }
}
