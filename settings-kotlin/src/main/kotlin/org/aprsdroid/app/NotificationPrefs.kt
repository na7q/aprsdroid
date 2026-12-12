package org.aprsdroid.app

import android.content.pm.PackageManager
import android.os.Bundle
import android.preference.PreferenceActivity

@Suppress("DEPRECATION")
class NotificationPrefs : PreferenceActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val component = packageManager.getActivityInfo(componentName, PackageManager.GET_META_DATA)
        val preferences = component.metaData.getInt("org.aprsdroid.app.NOTIFICATION_PREFERENCES_XML")
        addPreferencesFromResource(preferences)
    }
}
