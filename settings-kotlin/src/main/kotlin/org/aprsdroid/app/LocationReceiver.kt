package org.aprsdroid.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Handler

class LocationReceiver(private val handler: Handler, private val callback: Runnable) :
    BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        handler.removeCallbacks(callback)
        handler.postDelayed(callback, 100)
    }
}
