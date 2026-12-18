package org.aprsdroid.app

import org.aprsdroid.app.settings.R

import android.content.SharedPreferences
import android.os.Build
import android.os.Bundle
import android.preference.ListPreference

@Suppress("DEPRECATION")
class MessagingPrefs : XmlPreferenceActivity(R.xml.messaging), SharedPreferences.OnSharedPreferenceChangeListener {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val groupDuplicateFilter = findPreference("p.group_duplicate_filter") as ListPreference
        groupDuplicateFilter.value = preferenceScreen.sharedPreferences.groupDuplicateFilter()
        configureBubblePreferences()
        preferenceScreen.sharedPreferences.registerOnSharedPreferenceChangeListener(this)
    }

    private fun configureBubblePreferences() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            preferenceScreen.removePreference(findPreference(ServiceNotifier.CHAT_BUBBLES))
        }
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
                configureBubblePreferences()
            }
        }
    }
}
