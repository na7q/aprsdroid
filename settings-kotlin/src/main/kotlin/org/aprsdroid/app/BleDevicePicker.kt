package org.aprsdroid.app

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.le.BluetoothLeScanner
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.Context
import android.content.SharedPreferences
import android.location.LocationManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.preference.Preference
import android.widget.ArrayAdapter
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.TextView
import android.widget.Toast
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
internal class BleDevicePicker(
    private val activity: Activity,
    private val preference: Preference,
    private val prefs: SharedPreferences
) {
    private data class Candidate(val address: String, val name: String?, val kiss: Boolean)

    private val handler = Handler(Looper.getMainLooper())
    private var dialog: AlertDialog? = null
    private var scan: ScanCallback? = null
    private var scanner: BluetoothLeScanner? = null
    private var timeout: Runnable? = null

    init {
        updateSummary()
    }

    fun show() {
        close()
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
            toast(R.string.bt_error_unsupported)
            return
        }
        val adapter = BluetoothAdapter.getDefaultAdapter()
        if (adapter == null) {
            toast(R.string.bt_error_unsupported)
            return
        }
        if (!adapter.isEnabled) {
            toast(R.string.bt_error_disabled)
            return
        }

        val devices = linkedMapOf<String, Candidate>()
        adapter.bondedDevices.filter { it.type != BluetoothDevice.DEVICE_TYPE_CLASSIC }.forEach {
            devices[it.address] = Candidate(it.address, it.name, false)
        }
        fun dp(value: Int) = (value * activity.resources.displayMetrics.density).toInt()
        val status = TextView(activity).apply { setPadding(dp(24), dp(8), dp(24), dp(8)) }
        val labels = ArrayAdapter<String>(activity, android.R.layout.simple_list_item_1)
        val rows = ListView(activity).apply { this.adapter = labels }
        var entries = emptyList<Candidate>()
        fun render() {
            entries = devices.values.sortedWith(compareByDescending<Candidate> { it.kiss }
                .thenBy(String.CASE_INSENSITIVE_ORDER) { it.name.orEmpty() }.thenBy { it.address })
            labels.clear()
            labels.addAll(entries.map {
                val name = it.name ?: activity.getString(R.string.ble_picker_unnamed)
                val title = if (it.kiss) activity.getString(R.string.ble_picker_kiss, name) else name
                "$title\n${it.address}"
            })
        }

        val body = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            addView(status)
            addView(rows, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(240)))
        }
        val picker = AlertDialog.Builder(activity).setTitle(R.string.ble_picker_title).setView(body)
            .setNegativeButton(android.R.string.cancel, null)
            .setNeutralButton(R.string.ble_picker_rescan, null).create()
        dialog = picker
        rows.setOnItemClickListener { _, _, position, _ ->
            val selected = entries[position]
            prefs.edit().putString(ADDRESS_KEY, selected.address).putString(NAME_KEY, selected.name).apply()
            updateSummary()
            close()
        }
        picker.setOnDismissListener { if (dialog === picker) close() }
        picker.show()
        fun start() {
            stopScan()
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
                val location = activity.getSystemService(Context.LOCATION_SERVICE) as LocationManager
                if (!location.isProviderEnabled(LocationManager.GPS_PROVIDER) &&
                    !location.isProviderEnabled(LocationManager.NETWORK_PROVIDER)) {
                    status.setText(R.string.ble_picker_location)
                    return
                }
            }
            val leScanner = adapter.bluetoothLeScanner
            if (leScanner == null) {
                status.setText(R.string.ble_picker_failed)
                return
            }
            status.setText(R.string.ble_picker_searching)
            val callback = object : ScanCallback() {
                override fun onScanResult(callbackType: Int, result: ScanResult) = update(listOf(result))
                override fun onBatchScanResults(results: MutableList<ScanResult>) = update(results)
                private fun update(results: List<ScanResult>) {
                    handler.post {
                        if (scan !== this || dialog !== picker) return@post
                        var changed = false
                        for (result in results) {
                            val device = result.device
                            val old = devices[device.address]
                            val record = result.scanRecord
                            val candidate = Candidate(device.address, record?.deviceName ?: device.name ?: old?.name,
                                old?.kiss == true || record?.serviceUuids?.any { it.uuid == BleKissProfile.SERVICE } == true)
                            if (old != candidate) {
                                devices[candidate.address] = candidate
                                changed = true
                            }
                        }
                        if (changed) render()
                    }
                }

                override fun onScanFailed(errorCode: Int) {
                    handler.post {
                        if (scan === this && dialog === picker) {
                            stopScan()
                            status.setText(R.string.ble_picker_failed)
                        }
                    }
                }
            }
            scanner = leScanner
            scan = callback
            try {
                leScanner.startScan(null, ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY).build(),
                    callback)
            } catch (_: SecurityException) {
                stopScan()
                status.setText(R.string.ble_picker_failed)
                return
            }
            val finish = Runnable {
                stopScan()
                status.setText(if (devices.isEmpty()) R.string.ble_picker_empty else R.string.ble_picker_finished)
            }
            timeout = finish
            handler.postDelayed(finish, 12_000)
        }
        picker.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener { start() }
        render()
        start()
    }

    private fun stopScan() {
        timeout?.let { handler.removeCallbacks(it) }
        timeout = null
        val callback = scan
        scan = null
        if (callback != null) {
            try {
                scanner?.stopScan(callback)
            } catch (_: SecurityException) {
                // Permission can be revoked while a scan is active.
            }
        }
        scanner = null
    }

    fun close() {
        stopScan()
        val active = dialog
        dialog = null
        active?.dismiss()
    }

    private fun updateSummary() {
        val address = prefs.getString(ADDRESS_KEY, null)
        val name = prefs.getString(NAME_KEY, null)
        preference.summary = when {
            address == null -> activity.getString(R.string.ble_picker_summary)
            name == null -> address
            else -> activity.getString(R.string.ble_picker_selected_format, name, address)
        }
    }

    private fun toast(id: Int) = Toast.makeText(activity, id, Toast.LENGTH_LONG).show()

    companion object {
        const val ADDRESS_KEY = "ble.mac"
        private const val NAME_KEY = "ble.name"

        fun permissions(): Array<String> = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S)
            arrayOf(Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT)
        else arrayOf(Manifest.permission.ACCESS_COARSE_LOCATION, Manifest.permission.ACCESS_FINE_LOCATION)
    }
}
