package org.aprsdroid.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.ServiceInfo
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Vibrator
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
object ServiceNotifier {
    private const val SERVICE_NOTIFICATION = 1
    private const val STATUS_CHANNEL = "status"
    private const val MESSAGE_CHANNEL = "msg"
    private val callIds = HashMap<String, Int>()
    private var nextCallId = SERVICE_NOTIFICATION + 1

    @JvmStatic
    fun setupChannels(context: Context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val manager = notifications(context)
            manager.createNotificationChannel(NotificationChannel(STATUS_CHANNEL,
                context.getString(R.string.aprsservice), NotificationManager.IMPORTANCE_LOW))
            manager.createNotificationChannel(NotificationChannel(MESSAGE_CHANNEL,
                context.getString(R.string.p_msg), NotificationManager.IMPORTANCE_DEFAULT))
        }
    }

    private fun builder(context: Service, channel: String): Notification.Builder =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) Notification.Builder(context, channel)
        else Notification.Builder(context)

    private fun statusNotification(context: Service, status: String): Notification {
        val launch = Intent().setClassName(context, "org.aprsdroid.app.APRSdroid")
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val notification = builder(context, STATUS_CHANNEL)
            .setContentTitle(context.getString(R.string.app_name))
            .setContentText(status)
            .setContentIntent(PendingIntent.getActivity(context, 0, launch, PendingIntent.FLAG_IMMUTABLE))
            .setSmallIcon(R.drawable.ic_status)
            .setWhen(System.currentTimeMillis())
            .setOngoing(true)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.JELLY_BEAN_MR1) notification.setShowWhen(true)
        return notification.build()
    }

    @Synchronized
    private fun callId(call: String): Int = callIds.getOrPut(call) { nextCallId++ }

    private fun messageNotification(context: Service, call: String, message: String, kind: MessageKind): Notification {
        val launch = Intent().setClassName(context, "org.aprsdroid.app.MessageActivity")
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            .setData(Uri.parse(call))
            .putExtra(MessageKind.EXTRA, kind.id)
        return builder(context, MESSAGE_CHANNEL)
            .setContentTitle(call)
            .setContentText(message)
            .setContentIntent(PendingIntent.getActivity(context, kind.id, launch,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE))
            .setSmallIcon(R.drawable.icon)
            .setTicker("$call: $message")
            .setWhen(System.currentTimeMillis())
            .setAutoCancel(true)
            .build()
    }

    private fun notifications(context: Context): NotificationManager =
        context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

    private fun applyPreferences(notification: Notification, context: Context, prefs: SharedPreferences,
                                 defaultEnabled: Boolean, prefix: String) {
        if (prefs.getBoolean(prefix + "notify_led", defaultEnabled)) {
            notification.ledARGB = Color.YELLOW
            notification.ledOnMS = 300
            notification.ledOffMS = 1000
            notification.flags = notification.flags or Notification.FLAG_SHOW_LIGHTS
        }
        if (prefs.getBoolean(prefix + "notify_vibr", defaultEnabled)) {
            (context.getSystemService(Context.VIBRATOR_SERVICE) as Vibrator)
                .vibrate(longArrayOf(0, 200, 200), -1)
        }
        val sound = prefs.getString(prefix + "notify_ringtone", null)
        if (sound != null) notification.sound = Uri.parse(sound)
    }

    @JvmStatic
    fun notifyMessage(context: Service, prefs: SharedPreferences, call: String, message: String, kind: MessageKind) {
        val notification = messageNotification(context, call, message, kind)
        applyPreferences(notification, context, prefs, true, "")
        notifications(context).notify(callId("${kind.id}/$call"), notification)
    }

    @JvmStatic
    fun cancelMessage(context: Context, call: String, kind: MessageKind) {
        notifications(context).cancel(callId("${kind.id}/$call"))
    }

    @JvmStatic
    fun notifyPosition(context: Service, prefs: SharedPreferences, status: String, prefix: String) {
        val notification = statusNotification(context, status)
        applyPreferences(notification, context, prefs, false, prefix)
        notifications(context).notify(SERVICE_NOTIFICATION, notification)
    }

    @JvmStatic
    fun start(context: Service, status: String, recordAudio: Boolean) {
        val notification = statusNotification(context, status)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            var types = ServiceInfo.FOREGROUND_SERVICE_TYPE_LOCATION
            if (recordAudio && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                types = types or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
            }
            context.startForeground(SERVICE_NOTIFICATION, notification, types)
        } else {
            context.startForeground(SERVICE_NOTIFICATION, notification)
        }
    }

    @JvmStatic
    fun stop(context: Service) {
        context.stopForeground(true)
    }
}
