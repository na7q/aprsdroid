package org.aprsdroid.app

import android.content.SharedPreferences
import android.hardware.usb.UsbDevice
import java.util.Locale

object UsbDevicePreferences {
    @JvmStatic
    fun key(device: UsbDevice): String = "usb_%04x_%04x_%s".format(
        Locale.ROOT, device.vendorId, device.productId, device.deviceName)

    fun restore(prefs: SharedPreferences, device: UsbDevice?): Boolean {
        if (device == null) return false
        val protocol = prefs.getString(key(device), null) ?: return false
        prefs.edit().putString("proto", protocol).putString("link", "usb").commit()
        return true
    }
}
