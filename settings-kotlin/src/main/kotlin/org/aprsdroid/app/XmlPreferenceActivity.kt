package org.aprsdroid.app

import android.os.Bundle
import android.preference.PreferenceActivity

@Suppress("DEPRECATION")
abstract class XmlPreferenceActivity(private val preferencesXml: Int) : PreferenceActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        loadPreferences()
    }

    protected fun loadPreferences() {
        addPreferencesFromResource(preferencesXml)
    }
}
