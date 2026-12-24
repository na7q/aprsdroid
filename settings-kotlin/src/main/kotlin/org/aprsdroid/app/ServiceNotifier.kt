package org.aprsdroid.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Person
import android.app.RemoteInput
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.ServiceInfo
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Vibrator
import kotlin.math.ceil
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
object ServiceNotifier {
    private const val SERVICE_NOTIFICATION = 1
    private const val STATUS_CHANNEL = "status"
    private const val MESSAGE_CHANNEL = "msg"
    private const val MESSAGE_NOTIFICATION = 2
    private const val OTA_NOTIFICATION = 3
    internal const val CHAT_BUBBLES = "p.direct_chat_bubbles"
    internal const val INLINE_REPLY = "org.aprsdroid.app.INLINE_REPLY"
    internal const val REPLY_TEXT = "reply_text"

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

    private fun builder(context: Context, channel: String): Notification.Builder =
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

    private fun messageTag(call: String, kind: MessageKind) = "${kind.id}/$call"

    private fun messageNotification(context: Context, prefs: SharedPreferences, call: String,
                                    message: String, kind: MessageKind, popOut: Boolean = false): Notification {
        val launch = Intent(context, MessageActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            .setData(Uri.parse(call))
            .putExtra(MessageKind.EXTRA, kind.id)
        val now = System.currentTimeMillis()
        val title = if (kind == MessageKind.BULLETIN) context.getString(R.string.msg_bulletin_title, call) else call
        val notification = builder(context, MESSAGE_CHANNEL)
            .setContentTitle(title)
            .setContentText(message)
            .setContentIntent(PendingIntent.getActivity(context, kind.id, launch,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE))
            .setSmallIcon(R.drawable.icon)
            .setTicker("$title: $message")
            .setWhen(now)
            .setAutoCancel(true)
        if (kind == MessageKind.DIRECT && Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            val replyLabel = context.getString(R.string.msg_notification_reply)
            val replyIntent = Intent(context, MessageReplyReceiver::class.java)
                .setAction(INLINE_REPLY).setData(Uri.parse(call))
            // Android adds the RemoteInput text to this explicit broadcast intent.
            val mutability = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
            val reply = PendingIntent.getBroadcast(context, 0, replyIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or mutability)
            notification.addAction(Notification.Action.Builder(R.drawable.icon, replyLabel, reply)
                .addRemoteInput(RemoteInput.Builder(REPLY_TEXT).setLabel(replyLabel).build()).build())
        }
        if (kind == MessageKind.DIRECT && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
            prefs.getBoolean(CHAT_BUBBLES, false)) {
            addChatBubble(context, notification, call, message, now, popOut)
        }
        return notification.build()
    }

    @android.annotation.TargetApi(Build.VERSION_CODES.R)
    private fun addChatBubble(context: Context, notification: Notification.Builder,
                              call: String, message: String, timestamp: Long, popOut: Boolean) {
        val manager = context.getSystemService(ShortcutManager::class.java) ?: return
        val icon = MessageAvatars.bubbleIcon(context, call)
        val sender = Person.Builder().setName(call).setKey(call).setIcon(icon).build()
        val shortcutId = "aprs-direct:$call"
        val bubbleThread = Intent(Intent.ACTION_VIEW, Uri.parse(call), context, BubbleMessageActivity::class.java)
        val shortcut = ShortcutInfo.Builder(context, shortcutId)
            .setShortLabel(call)
            .setIcon(icon)
            .setPerson(sender)
            .setCategories(setOf(ShortcutInfo.SHORTCUT_CATEGORY_CONVERSATION))
            .setLongLived(true)
            .setIntent(bubbleThread)
            .build()
        try {
            manager.pushDynamicShortcut(shortcut)
        } catch (_: IllegalStateException) {
            // Shortcut storage may be unavailable before the device is unlocked.
            return
        } catch (_: IllegalArgumentException) {
            return
        }
        // Request the display's longer dimension so Android can fit the bubble after rotation.
        val display = context.resources.displayMetrics
        val desiredHeight = ceil(maxOf(display.widthPixels, display.heightPixels) / display.density).toInt()
        notification.setShortcutId(shortcutId)
            .setStyle(Notification.MessagingStyle(Person.Builder()
                .setName(context.getString(R.string.app_name)).build())
                .setGroupConversation(false).addMessage(message, timestamp, sender))
            .setBubbleMetadata(Notification.BubbleMetadata.Builder(shortcutId)
                .setDesiredHeight(desiredHeight).setAutoExpandBubble(popOut).build())
    }

    internal fun canPopOut(prefs: SharedPreferences): Boolean =
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && prefs.getBoolean(CHAT_BUBBLES, false)

    internal fun popOut(context: Context, prefs: SharedPreferences, call: String, preview: String): Boolean {
        if (!canPopOut(prefs) || Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return false
        setupChannels(context)
        val manager = notifications(context)
        if (!manager.areNotificationsEnabled() ||
            manager.getNotificationChannel(MESSAGE_CHANNEL)?.importance == NotificationManager.IMPORTANCE_NONE) return false
        val kind = MessageKind.DIRECT
        val notification = messageNotification(context, prefs, call, preview, kind, popOut = true)
        if (notification.bubbleMetadata == null) return false
        notification.flags = notification.flags or Notification.FLAG_ONLY_ALERT_ONCE
        manager.notify(messageTag(call, kind), MESSAGE_NOTIFICATION, notification)
        return true
    }

    internal fun isBubbled(context: Context, call: String): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return false
        val tag = messageTag(call, MessageKind.DIRECT)
        return notifications(context).activeNotifications.any {
            it.id == MESSAGE_NOTIFICATION && it.tag == tag &&
                it.notification.flags and Notification.FLAG_BUBBLE != 0
        }
    }

    internal fun acknowledgeInlineReply(context: Context, call: String, text: String) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) return
        val manager = notifications(context)
        val tag = messageTag(call, MessageKind.DIRECT)
        val current = manager.activeNotifications.firstOrNull {
            it.id == MESSAGE_NOTIFICATION && it.tag == tag
        } ?: return
        manager.notify(tag, MESSAGE_NOTIFICATION, Notification.Builder.recoverBuilder(context, current.notification)
            .setOnlyAlertOnce(true).setRemoteInputHistory(arrayOf<CharSequence>(text)).build())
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
        val notification = messageNotification(context, prefs, call, message, kind)
        applyPreferences(notification, context, prefs, true, "")
        notifications(context).notify(messageTag(call, kind), MESSAGE_NOTIFICATION, notification)
    }

    fun notifyOta(context: Service, prefs: SharedPreferences, text: String) {
        val launch = Intent(context, OtaActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val notification = builder(context, MESSAGE_CHANNEL)
            .setContentTitle(context.getString(R.string.ota_title))
            .setContentText(text)
            .setStyle(Notification.BigTextStyle().bigText(text))
            .setContentIntent(PendingIntent.getActivity(context, OTA_NOTIFICATION, launch,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE))
            .setSmallIcon(R.drawable.icon)
            .setAutoCancel(true)
            .build()
        applyPreferences(notification, context, prefs, true, "")
        notifications(context).notify(OTA_NOTIFICATION, notification)
    }

    @JvmStatic
    fun cancelMessage(context: Context, call: String, kind: MessageKind) {
        notifications(context).cancel(messageTag(call, kind), MESSAGE_NOTIFICATION)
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
