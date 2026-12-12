package org.aprsdroid.app

import android.app.Activity
import android.content.Intent
import android.hardware.usb.UsbDevice
import android.os.Bundle

class APRSdroid : Activity() {
    @Suppress("DEPRECATION")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val prefs = PrefsWrapper(this)
        val device = intent.getParcelableExtra<UsbDevice>("device")
        if (UsbDevicePreferences.restore(prefs.prefs, device) &&
                prefs.getBoolean("service_running", false)) {
            startService(Intent("org.aprsdroid.app.SERVICE")
                .setClassName(this, "org.aprsdroid.app.AprsService"))
        }
        val destination = when (prefs.getString("activity", "log")) {
            "map" -> MapModes.defaultMapMode(this, prefs).intent(this)
            "hub" -> Intent().setClassName(this, "org.aprsdroid.app.HubActivity")
            else -> Intent().setClassName(this, "org.aprsdroid.app.LogActivity")
        }
        startActivity(destination.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP))
        finish()
    }
}
