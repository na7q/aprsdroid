package org.aprsdroid.app

import android.content.pm.PackageManager
import android.os.Bundle
import android.preference.PreferenceActivity

@Suppress("DEPRECATION")
abstract class XmlPreferenceActivity : PreferenceActivity() {
    private val preferencesXml by lazy {
        val info = packageManager.getActivityInfo(componentName, PackageManager.GET_META_DATA)
        info.metaData.getInt("org.aprsdroid.app.PREFERENCES_XML")
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        loadPreferences()
    }

    protected fun loadPreferences() {
        addPreferencesFromResource(preferencesXml)
    }
}
