package org.aprsdroid.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.util.Log

class SystemEventReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        Log.d("APRSdroid.SystemEventReceiver", "onReceive: $intent")
        if (!PrefsWrapper(context).getBoolean("service_running", false)) return

        val start = Intent("org.aprsdroid.app.SERVICE")
            .setClassName(context, "org.aprsdroid.app.AprsService")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) context.startForegroundService(start)
        else context.startService(start)
    }
}
