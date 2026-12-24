package org.aprsdroid.app

import java.util.Locale

internal object ReadReceipts {
    const val ENABLED = "p.read_receipts"
    const val MAX_AGE_MS = 24 * 60 * 60_000L
    private const val SHORT_ID_COUNT = 36 * 36 * 36
    private val originalId = Regex("[A-Za-z0-9]{1,4}")

    fun allocateIds(used: Set<String>, count: Int): List<String>? {
        if (count > SHORT_ID_COUNT - used.size) return null
        return (0 until SHORT_ID_COUNT).asSequence()
            .map { "Q" + it.toString(36).uppercase(Locale.ROOT).padStart(3, '0') }
            .filterNot(used::contains)
            .take(count)
            .toList()
    }

    fun companionId(id: String?): String? =
        id?.takeIf(originalId::matches)?.let { "R$it" }

    fun originalId(id: String?): String? =
        id?.takeIf { it.startsWith('R') }?.drop(1)?.takeIf(originalId::matches)
}
