package org.aprsdroid.app

import android.os.Bundle
import android.preference.CheckBoxPreference
import android.preference.PreferenceActivity
import android.preference.PreferenceCategory
import android.preference.PreferenceGroup
import android.preference.PreferenceScreen
import android.view.MenuItem
import android.view.View
import android.widget.TextView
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
        reserveUnlabeledHeaderSpace()
        SectionNavigation.attachSettingsNavigation(this, settingsUi, isMainSettings)
    }

    private fun reserveUnlabeledHeaderSpace() {
        val screen = preferenceScreen
        if (isMainSettings || screen.preferenceCount == 0) return
        val first = screen.getPreference(0)
        if (first is PreferenceCategory && !first.title.isNullOrBlank()) return

        val list = listView
        // Measure the existing category style so the gap follows the device font scale.
        val header = layoutInflater.inflate(R.layout.settings_category, list, false) as TextView
        header.text = " "
        val unspecified = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED)
        header.measure(unspecified, unspecified)
        list.setPaddingRelative(list.paddingStart, list.paddingTop + header.measuredHeight,
            list.paddingEnd, list.paddingBottom)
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
