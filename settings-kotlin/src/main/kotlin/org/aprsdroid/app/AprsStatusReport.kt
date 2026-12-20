package org.aprsdroid.app

internal object AprsStatusReport {
    const val MAX_LENGTH = 62

    fun encode(text: String): String? {
        val status = text.trim()
        if (status.isEmpty() || text.length > MAX_LENGTH || text.any { it !in ' '..'~' }) return null
        return ">$status"
    }
}
