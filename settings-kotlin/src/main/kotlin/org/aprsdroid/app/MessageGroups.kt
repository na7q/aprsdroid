package org.aprsdroid.app

import java.util.Locale
import net.ab0oo.aprs.parser.MessagePacket

internal object MessageGroups {
    const val EXTRA_GROUP = "org.aprsdroid.app.MESSAGE_GROUP"
    private const val PREFERENCE = "messaging.groups"
    private val namePattern = Regex("[A-Z0-9-]{1,9}")

    fun normalize(text: String): String = text.trim().toUpperCase(Locale.ROOT)

    fun isValid(name: String): Boolean =
        namePattern.matches(name) && name.any { it.isLetterOrDigit() } && !name.startsWith("BLN")

    fun incomingText(message: MessagePacket): MessagePacket {
        // The parser flags any text starting with "ack" or "rej" as a receipt. Groups use plain text.
        if (!message.isAck && !message.isRej) return message
        val body = message.toString().substringAfter(':').substringAfter(':')
        return MessagePacket(message.targetCallsign, body, "")
    }

    fun followed(prefs: PrefsWrapper): Set<String> =
        prefs.prefs.getStringSet(PREFERENCE, emptySet()).orEmpty().toSet()

    fun save(prefs: PrefsWrapper, groups: Set<String>) {
        prefs.prefs.edit().putStringSet(PREFERENCE, groups).apply()
    }

    fun filter(prefs: PrefsWrapper): String =
        followed(prefs).sorted().joinToString("/").let { if (it.isEmpty()) "" else " g/$it" }
}
