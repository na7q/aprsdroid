package org.aprsdroid.app

import android.content.SharedPreferences
import android.hardware.usb.UsbDevice
import com.felhr.usbserial.UsbSerialDevice
import java.util.Locale

object UsbDevicePreferences {
    @JvmStatic
    fun key(device: UsbDevice): String = "usb_%04x_%04x_%s".format(
        Locale.ROOT, device.vendorId, device.productId, device.deviceName)

    internal fun isIcomSerialCandidate(device: UsbDevice): Boolean =
        device.vendorId == 0x10c4 && UsbSerialDevice.isSupported(device)

    fun restore(prefs: SharedPreferences, device: UsbDevice?): Boolean {
        if (device == null) return false
        // A CP210x bridge may still have a protocol saved from a prior DigiRig session.
        val protocol = prefs.getString("proto", null)
        val linkPreference = when (protocol) {
            "afsk" -> "afsk"
            "afsk300", "varahf" -> "$protocol.ptt"
            else -> null
        }
        if (linkPreference != null && prefs.getString(linkPreference, null) == "ic7100" &&
            isIcomSerialCandidate(device)) return true
        val savedProtocol = prefs.getString(key(device), null) ?: return false
        prefs.edit().putString("proto", savedProtocol).putString("link", "usb").commit()
        return true
    }
}
