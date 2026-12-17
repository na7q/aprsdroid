package org.aprsdroid.app

enum class MessageKind(val id: Int) {
    DIRECT(0), GROUP(1), BULLETIN(2);

    companion object {
        const val EXTRA = "org.aprsdroid.app.MESSAGE_KIND"

        fun fromId(id: Int): MessageKind = when (id) {
            GROUP.id -> GROUP
            BULLETIN.id -> BULLETIN
            else -> DIRECT
        }
    }
}

internal object MessageBulletins {
    const val APRS_IS_PREFERENCE = "messaging.aprsis_bulletins"
    const val DEFAULT_ADDRESS = "BLN0"
    private val numbered = Regex("BLN[0-9][A-Z0-9]{0,5}")
    private val announcement = Regex("BLN[A-Z]")

    private val digiAddress = Regex("[A-Z0-9]{1,6}(?:-(?:[0-9]|1[0-5]))?")

    fun normalizeDigiPath(path: String): String? {
        if (path.isBlank()) return ""
        val hops = path.split(',').map { it.trim().toUpperCase(java.util.Locale.ROOT) }
        return hops.takeIf { it.size <= 8 && it.all(digiAddress::matches) }?.joinToString(",")
    }

    fun isNumbered(address: String) = numbered.matches(address)
    fun isBulletin(address: String) = isNumbered(address) || announcement.matches(address)
}
