package org.aprsdroid.app

import android.Manifest
import android.app.AlertDialog
import android.content.SharedPreferences
import android.os.Bundle
import android.preference.CheckBoxPreference
import android.preference.Preference
import android.preference.PreferenceCategory
import android.text.InputType
import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.widget.ArrayAdapter
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.RadioButton
import android.widget.TextView
import org.aprsdroid.app.settings.R

internal const val DEFAULT_APRS_IS_SERVER = "noam.aprs2.net"

@Suppress("DEPRECATION")
class BackendPrefs : XmlPreferenceActivity(R.xml.backend), SharedPreferences.OnSharedPreferenceChangeListener {
    private val prefs by lazy { PrefsWrapper(this) }
    private var blePicker: BleDevicePicker? = null
    private var rxAudioDialog: AlertDialog? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        loadBackendPreferences()
        preferenceScreen.sharedPreferences.registerOnSharedPreferenceChangeListener(this)
    }

    override fun onStop() {
        blePicker?.close()
        rxAudioDialog?.dismiss()
        rxAudioDialog = null
        super.onStop()
    }

    override fun onDestroy() {
        preferenceScreen.sharedPreferences.unregisterOnSharedPreferenceChangeListener(this)
        super.onDestroy()
    }

    private fun loadBackendPreferences() {
        addPreferencesFromResource(AprsBackend.protocolPreferenceResource(prefs))
        val backend = AprsBackend.defaultBackendInfo(prefs)
        if (backend.name == "ic7100") {
            (findPreference("afsk.settings") as? PreferenceCategory)?.apply {
                removePreference(findPreference("afsk.btsco"))
                removePreference(findPreference("afsk.output"))
            }
        }
        if (backend.preferenceResource != 0) {
            addPreferencesFromResource(backend.preferenceResource)
            if (backend.preferenceResource == R.xml.backend_tcp) {
                findPreference(TCP_SERVER_KEY)?.let { preference ->
                    bindAprsIsServerPicker(preference)
                }
            }
            if (backend.preferenceResource == R.xml.backend_ble) {
                findPreference(BleDevicePicker.ADDRESS_KEY)?.let { preference ->
                    val picker = BleDevicePicker(this, preference, preferenceScreen.sharedPreferences)
                    blePicker = picker
                    preference.setOnPreferenceClickListener {
                        if (PermissionRequests.request(this, BleDevicePicker.permissions(), REQUEST_BLE_SCAN)) {
                            picker.show()
                        }
                        true
                    }
                }
            }
            findPreference("passcode")?.setOnPreferenceClickListener {
                PasscodeDialog(this, false).show()
                true
            }
            findPreference("kenwood.gps")?.setOnPreferenceClickListener { preference ->
                val gps = preference as CheckBoxPreference
                if (gps.isChecked) {
                    gps.isChecked = false
                    if (PermissionRequests.request(this, GPS_PERMISSIONS, REQUEST_GPS)) gps.isChecked = true
                }
                true
            }
        }
        findPreference("rx_audio")?.setOnPreferenceClickListener {
            val profile = RxAudioInput.profile(prefs) ?: return@setOnPreferenceClickListener false
            rxAudioDialog = showRxAudioDialog(this, prefs, profile)
            true
        }
        val permissions = AprsBackend.defaultBackendPermissions(prefs)
        if (permissions.isNotEmpty()) PermissionRequests.request(this, permissions.toTypedArray(), BACKEND_PERMISSION)
    }

    private fun bindAprsIsServerPicker(preference: Preference) {
        fun currentHost() = prefs.getString(TCP_SERVER_KEY, DEFAULT_APRS_IS_SERVER) ?: DEFAULT_APRS_IS_SERVER
        fun updateSummary() {
            preference.summary = getString(R.string.p_tcp_server_summary) + ": " + currentHost()
        }
        fun saveHost(host: String, customHost: String?) {
            prefs.prefs.edit().apply {
                putString(TCP_SERVER_KEY, host)
                if (customHost != null) putString(TCP_CUSTOM_SERVER_KEY, customHost)
            }.apply()
            updateSummary()
        }

        val entries = APRS_IS_POOLS.map { (_, label) -> getString(label) } +
            getString(R.string.p_aprsis_server_custom)
        updateSummary()
        preference.setOnPreferenceClickListener {
            val host = currentHost()
            val selectedPool = APRS_IS_POOLS.indexOfFirst { it.first.equals(host, ignoreCase = true) }
            var selected = if (selectedPool >= 0) selectedPool else APRS_IS_POOLS.size
            val customHost = host.takeIf { selectedPool < 0 && it.isNotBlank() }
                ?: prefs.getString(TCP_CUSTOM_SERVER_KEY, null)
            val builder = AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
            val adapter = object : ArrayAdapter<String>(builder.context, R.layout.aprs_is_server_option, entries) {
                override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
                    val row = convertView ?: LayoutInflater.from(context)
                        .inflate(R.layout.aprs_is_server_option, parent, false)
                    val isCurrent = position == selected
                    val content = row.findViewById<View>(R.id.aprs_server_option_content)
                    content.isSelected = isCurrent
                    content.setBackgroundResource(if (isCurrent) R.drawable.message_filter_background else 0)
                    row.isSelected = isCurrent
                    row.findViewById<TextView>(android.R.id.text1).text = getItem(position)
                    row.findViewById<TextView>(android.R.id.text2).text =
                        APRS_IS_POOLS.getOrNull(position)?.first
                            ?: customHost
                            ?: getString(R.string.p_host_entry)
                    row.findViewById<RadioButton>(R.id.aprs_server_option_selected).isChecked = isCurrent
                    return row
                }
            }
            builder.setTitle(R.string.p_aprsis_server)
                .setSingleChoiceItems(adapter, selected) { _, index ->
                    selected = index
                    adapter.notifyDataSetChanged()
                }
                .setPositiveButton(android.R.string.ok) { _, _ ->
                    val pool = APRS_IS_POOLS.getOrNull(selected)
                    if (pool != null) {
                        saveHost(pool.first, customHost)
                    } else {
                        showCustomAprsIsServer(customHost.orEmpty()) { address ->
                            saveHost(address, address)
                        }
                    }
                }
                .setNegativeButton(android.R.string.cancel, null)
                .show()
            true
        }
    }

    private fun showCustomAprsIsServer(host: String, saveHost: (String) -> Unit) {
        val input = EditText(this).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            setSingleLine()
            setHint(R.string.p_host_hint)
            setText(host)
            setSelection(length())
        }
        val form = FrameLayout(this).apply {
            val inset = (24 * resources.displayMetrics.density).toInt()
            setPadding(inset, inset / 2, inset, 0)
            addView(input)
        }
        val dialog = AlertDialog.Builder(this, R.style.RoundedAlertDialogTheme)
            .setTitle(R.string.p_host_entry)
            .setView(form)
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(android.R.string.ok, null)
            .show()
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
            val address = input.text.toString().trim()
            if (address.isEmpty()) {
                input.error = getString(R.string.p_host_entry)
                return@setOnClickListener
            }
            saveHost(address)
            dialog.dismiss()
        }
    }

    override fun onSharedPreferenceChanged(preferences: SharedPreferences, key: String?) {
        if (key in RELOAD_KEYS) {
            blePicker?.close()
            blePicker = null
            preferenceScreen = null
            loadPreferences()
            loadBackendPreferences()
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, results: IntArray) {
        val denied = PermissionRequests.denied(permissions, results)
        if (requestCode == REQUEST_BLE_SCAN) {
            if (results.isEmpty()) return
            if (denied.isEmpty()) blePicker?.show()
            else PermissionRequests.showFailure(this, R.string.p_link_ble, denied, Runnable {})
            return
        }
        if (denied.isNotEmpty()) {
            PermissionRequests.showFailure(this, R.string.p_conn_kwd_gps, denied, Runnable {})
        } else if (requestCode == REQUEST_GPS) {
            (findPreference("kenwood.gps") as? CheckBoxPreference)?.isChecked = true
        }
    }

    private companion object {
        const val TCP_SERVER_KEY = "tcp.server"
        const val TCP_CUSTOM_SERVER_KEY = "tcp.server.custom"
        val APRS_IS_POOLS = listOf(
            DEFAULT_APRS_IS_SERVER to R.string.p_aprsis_server_north_america,
            "soam.aprs2.net" to R.string.p_aprsis_server_south_america,
            "euro.aprs2.net" to R.string.p_aprsis_server_europe_africa,
            "asia.aprs2.net" to R.string.p_aprsis_server_asia,
            "aunz.aprs2.net" to R.string.p_aprsis_server_oceania,
            "rotate.aprs2.net" to R.string.p_aprsis_server_worldwide
        )
        const val BACKEND_PERMISSION = 1000
        const val REQUEST_GPS = 1010
        const val REQUEST_BLE_SCAN = 1020
        val RELOAD_KEYS = setOf("proto", "link", "aprsis", "afsk", "afsk300.ptt", "varahf.ptt")
        val GPS_PERMISSIONS = arrayOf(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION)
    }
}
