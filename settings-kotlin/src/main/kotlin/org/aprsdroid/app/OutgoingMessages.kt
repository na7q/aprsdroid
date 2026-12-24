package org.aprsdroid.app

import android.app.RemoteInput
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.widget.Toast
import org.aprsdroid.app.settings.R

internal object OutgoingMessages {
    fun announce(context: Context, prefs: PrefsWrapper, destination: String, text: String) {
        context.sendBroadcast(Intent(AprsService.MESSAGETX)
            .putExtra(AprsService.SOURCE, prefs.getCallSsid())
            .putExtra(AprsService.DEST, destination).putExtra(AprsService.BODY, text))
        context.sendBroadcast(AprsService.MSG_TX_PRIV_INTENT)
        context.sendBroadcast(AprsService.MSG_PRIV_INTENT)
    }
}

class MessageReplyReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N || intent.action != ServiceNotifier.INLINE_REPLY) return
        val call = intent.dataString?.takeIf { it.isNotBlank() } ?: return
        val text = RemoteInput.getResultsFromIntent(intent)
            ?.getCharSequence(ServiceNotifier.REPLY_TEXT)?.toString()?.takeIf { it.isNotBlank() } ?: return
        val prefs = PrefsWrapper(context)
        val parts = MessagePacketParts.splitFor(call, text, context.resources.getInteger(R.integer.aprs_message_limit),
            prefs.getBoolean("p.sms_repeat_route", true)) ?: run {
            Toast.makeText(context, R.string.msg_sms_split_invalid, Toast.LENGTH_LONG).show()
            return
        }
        if (!StorageDatabase.open(context).queueOutgoingMessage(call, parts,
                !prefs.getBoolean("p.msgidoff", false), MessageKind.DIRECT,
                BroadcastRepeat.defaultFor(MessageKind.DIRECT, prefs))) {
            Toast.makeText(context, R.string.msg_read_id_unavailable, Toast.LENGTH_LONG).show()
            return
        }
        OutgoingMessages.announce(context, prefs, call, text)
        ServiceNotifier.acknowledgeInlineReply(context, call, text)
    }
}
