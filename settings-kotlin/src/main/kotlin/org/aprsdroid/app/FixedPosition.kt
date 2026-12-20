package org.aprsdroid.app

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.location.Location
import android.util.Log
import org.aprsdroid.app.settings.R

class FixedPosition(private val host: LocationTrackingHost) : LocationTracker {
    private val alarmManager = host.context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
    private val pendingIntent = PendingIntent.getBroadcast(host.context, 0, Intent(ALARM_ACTION).setPackage(host.context.packageName),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    private var hasStarted = false
    private var registered = false

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            Log.d(TAG, "onReceive: $intent")
            postPosition()
            scheduleRefresh()
        }
    }

    override fun start(singleShot: Boolean): String {
        stop()
        host.context.registerAppReceiver(receiver, IntentFilter(ALARM_ACTION))
        registered = true
        val periodic = host.getBoolean("periodicposition", true)
        Log.d(TAG, "start: periodic=$periodic single=$singleShot")
        if (singleShot || hasStarted || periodic) postPosition()
        hasStarted = true
        if (periodic && !singleShot) scheduleRefresh()
        return host.context.getString(R.string.p_source_manual)
    }

    override fun stop() {
        alarmManager.cancel(pendingIntent)
        if (registered) {
            host.context.unregisterReceiver(receiver)
            registered = false
        }
    }

    private fun scheduleRefresh() {
        val minutes = host.getInt("interval", 10)
        Log.d(TAG, "postRefresh(): $minutes min")
        alarmManager.set(AlarmManager.RTC_WAKEUP,
            System.currentTimeMillis() + minutes * 60 * 1000, pendingIntent)
    }

    private fun postPosition() {
        val location = Location("manual").apply {
            latitude = host.getFloat("manual_lat", 0f).toDouble()
            longitude = host.getFloat("manual_lon", 0f).toDouble()
        }
        host.postLocation(location)
    }

    private companion object {
        const val TAG = "APRSdroid.FixedPosition"
        const val ALARM_ACTION = "org.aprsdroid.app.FixedPosition.ALARM"
    }
}
