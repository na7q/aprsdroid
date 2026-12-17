package org.aprsdroid.app

import android.os.Bundle
import android.preference.CheckBoxPreference
import android.preference.PreferenceActivity
import android.preference.PreferenceCategory
import android.preference.PreferenceGroup
import android.preference.PreferenceScreen
import android.view.MenuItem
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
abstract class XmlPreferenceActivity(private val preferencesXml: Int) : PreferenceActivity() {
    protected open val isMainSettings = false
    protected val settingsUi by lazy { ActivityUi(this, object : LoadingIndicator {
        override fun onStartLoading() = Unit
        override fun onStopLoading() = Unit
    }) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        actionBar?.apply {
            setDisplayShowHomeEnabled(false)
            setDisplayHomeAsUpEnabled(!isMainSettings)
        }
        loadPreferences()
        listView.divider = null
        listView.clipToPadding = false
        SectionNavigation.attachSettingsNavigation(this, settingsUi, isMainSettings)
    }

    protected fun loadPreferences() {
        addPreferencesFromResource(preferencesXml)
    }

    override fun addPreferencesFromResource(preferencesResId: Int) {
        super.addPreferencesFromResource(preferencesResId)
        styleRows(preferenceScreen)
    }

    private fun styleRows(group: PreferenceGroup) {
        for (index in 0 until group.preferenceCount) {
            val preference = group.getPreference(index)
            preference.layoutResource = if (preference is PreferenceCategory) {
                R.layout.settings_category
            } else {
                val joinsPrevious = index > 0 && group.getPreference(index - 1) !is PreferenceCategory
                val joinsNext = index + 1 < group.preferenceCount && group.getPreference(index + 1) !is PreferenceCategory
                when {
                    joinsPrevious && joinsNext -> R.layout.settings_row_middle
                    joinsPrevious -> R.layout.settings_row_last
                    joinsNext -> R.layout.settings_row_first
                    else -> R.layout.settings_row
                }
            }
            when (preference) {
                is CheckBoxPreference -> preference.widgetLayoutResource = R.layout.settings_toggle
                is PreferenceScreen -> preference.widgetLayoutResource = R.layout.settings_disclosure
            }
            if (preference is PreferenceGroup) styleRows(preference)
        }
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean {
        if (item.itemId == android.R.id.home && !isMainSettings) {
            finish()
            return true
        }
        return super.onOptionsItemSelected(item)
    }
}
