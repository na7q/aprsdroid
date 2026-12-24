package org.aprsdroid.app

import java.util.Locale

// APRS On The Air (aprsota.org) bot protocol. No Android types, so it can be
// unit tested. Ported from graywolf's pkg/aprsota.
object OtaProtocol {
    const val BOT = "OTA"
    const val MAX_TEXT = 67
    const val OP_MINUTES = 60
    const val MAX_OP_MINUTES = 120
    private const val BEACON_PROMPT = "send a position report within"

    private val synonyms = mapOf("QRV" to "HOST", "QRT" to "DONE", "QRT?" to "TIME",
        "QRX" to "PLAN", "QST" to "BLAST", "CANCEL" to "UNPLAN")
    private val spaces = Regex("\\s+")
    private val grid = Regex("^[A-R]{2}\\d{2}([A-X]{2})?$")
    private val award = Regex("^you earned (.+?)!", RegexOption.IGNORE_CASE)

    fun words(text: String): List<String> = text.trim().split(spaces).filter { it.isNotEmpty() }

    fun isBot(call: String) = call.trim().equals(BOT, ignoreCase = true)

    fun baseCall(call: String) = call.trim().uppercase(Locale.US).substringBefore('-')

    /** Canonical command name of an outgoing text, "" when empty. */
    fun commandOf(text: String): String {
        val words = words(text.uppercase(Locale.US))
        var word = words.firstOrNull() ?: return ""
        if (word.startsWith("@")) return if (words.getOrNull(1) == "QSL") "QSL" else "CHASE"
        if (word != "QRT?") word = word.trimEnd('!')
        return synonyms[word] ?: word
    }

    /** aprsota.org rule 3: these must go out over the air. */
    fun isRfOnly(command: String) = command == "HOST" || command == "QSL"

    /** APRS message text: printable ASCII without the reserved characters. */
    fun isValidText(text: String) = text.isNotEmpty() && text.length <= MAX_TEXT &&
        text.all { it in ' '..'~' && it != '{' && it != '|' && it != '~' }

    fun isGrid(value: String) = grid.matches(value.uppercase(Locale.US))

    /** Six-character Maidenhead locator, "" for impossible coordinates. */
    fun gridOf(latitude: Double, longitude: Double): String {
        if (latitude !in -90.0..90.0 || longitude !in -180.0..180.0) return ""
        val lon = (longitude + 180.0).coerceAtMost(359.999999)
        val lat = (latitude + 90.0).coerceAtMost(179.999999)
        return charArrayOf('A' + (lon / 20).toInt(), 'A' + (lat / 10).toInt(),
            '0' + (lon % 20 / 2).toInt(), '0' + (lat % 10).toInt(),
            'a' + (lon % 2 * 12).toInt(), 'a' + (lat % 1 * 24).toInt()).concatToString()
    }

    /** The call whose QSL the bot refused, if [text] says so. */
    fun refusedQsl(text: String): String? =
        Regex("^(?:no chase from (\\S+) to confirm|your qsl for (\\S+) must be sent via rf)",
            RegexOption.IGNORE_CASE).find(text.trim())?.let { match ->
            match.groupValues.drop(1).first { it.isNotEmpty() }.uppercase(Locale.US)
        }

    fun award(text: String): String? = award.find(text.trim())?.groupValues?.get(1)?.trim()

    /** The chaser and message of an outgoing "QSL call text" or "@call QSL text". */
    fun qslTarget(command: String): Pair<String, String>? {
        val words = words(command)
        val at = command.startsWith("@") && words.getOrNull(1).equals("QSL", ignoreCase = true)
        val call = (if (at) words.firstOrNull() else words.getOrNull(1))?.removePrefix("@")
        if (call.isNullOrEmpty()) return null
        return call.uppercase(Locale.US) to words.drop(2).joinToString(" ")
    }

    data class Page<T>(val number: Int, val pages: Int, val total: Int, val items: List<T>)

    data class Op(
        val station: String,
        val grid: String = "",
        val expiresAt: Long? = null,
        val description: String = "",
        val qsos: Int? = null,
        val points: Int? = null
    )

    private fun <T> page(words: List<String>, items: (List<String>) -> List<T>): Page<T>? {
        val position = words.getOrNull(1)?.split('/') ?: return null
        val number = position.getOrNull(0)?.toIntOrNull() ?: return null
        val pages = position.getOrNull(1)?.toIntOrNull() ?: return null
        val total = words.getOrNull(2)?.toIntOrNull() ?: return null
        return Page(number, pages, total, items(words.drop(3)))
    }

    private fun optional(value: String?) = if (value == null || value == "_") "" else value
    private fun expiry(minutes: Int?, now: Long) = minutes?.let { now + it * 60_000L }

    /** "CQ! 1/2 5 OK1ABC-7 JO70fc 12 ..." */
    fun parseCq(text: String, now: Long): Page<Op>? {
        val words = words(text)
        if (!words.firstOrNull().equals("CQ!", ignoreCase = true)) return null
        return page(words) { rest ->
            rest.chunked(3).filter { it.size == 3 }.map {
                Op(it[0].uppercase(Locale.US), optional(it[1]), expiry(it[2].toIntOrNull(), now))
            }
        }
    }

    /** "CHASERS! 1/1 2 OK2XYZ-9 N0CALL-7" */
    fun parseChasers(text: String): Page<String>? {
        val words = words(text)
        if (!words.firstOrNull().equals("CHASERS!", ignoreCase = true)) return null
        return page(words) { rest ->
            rest.filter { '.' !in it && !it.equals("more", true) && !it.equals("at", true) }
                .map { it.uppercase(Locale.US) }
        }
    }

    /** An "INFO!" reply: [op] is null when the station is not on the air. */
    data class Info(val station: String, val op: Op?, val description: String?)

    fun parseInfo(text: String, now: Long): Info? {
        val words = words(text)
        if (words.size < 3 || !words[0].equals("INFO!", ignoreCase = true)) return null
        val station = words[1].uppercase(Locale.US)
        if (words[2].equals("NIL", ignoreCase = true)) return Info(station, null, null)
        if (words[2] == "DESC") return Info(station, null, text.substringAfter(" DESC ", "").trim())
        val field = { index: Int -> words.getOrNull(index + 2) }
        return Info(station, Op(station, optional(field(0)), expiry(field(1)?.toIntOrNull(), now),
            qsos = field(2)?.toIntOrNull(), points = field(4)?.toIntOrNull()), null)
    }

    /** "DE call QSL text" or "DE call [grid] text". */
    data class Relay(val call: String, val grid: String, val text: String, val isQsl: Boolean)

    fun parseRelay(text: String): Relay? {
        val words = words(text)
        if (words.size < 2 || !words[0].equals("DE", ignoreCase = true)) return null
        val call = words[1].uppercase(Locale.US)
        val rest = words.drop(2)
        if (rest.firstOrNull().equals("QSL", ignoreCase = true)) {
            return Relay(call, "", rest.drop(1).joinToString(" "), true)
        }
        val heard = rest.firstOrNull()?.takeIf(::isGrid).orEmpty()
        return Relay(call, heard, rest.drop(if (heard.isEmpty()) 0 else 1).joinToString(" "), false)
    }

    enum class Event { NONE, BEACON, ON_AIR, OFF_AIR, CHASING, CHASER, QSL, CHASERS, TIME }

    /** The operator's hosting and chasing session. Times are epoch milliseconds. */
    class Session {
        var hosting = false
        var hostStartedAt = 0L
        var hostUntil = 0L
        var chasing = ""
        var chasingSince = 0L
        /** "HOST" or "CHASE" while the bot waits for a position report. */
        var awaitingBeacon = ""
        val chasers = mutableListOf<String>()
        /** Base call to the time its host last QSLed us. */
        val worked = mutableMapOf<String, Long>()

        private fun offAir() {
            hosting = false
            hostStartedAt = 0
            hostUntil = 0
            chasers.clear()
        }

        private fun stopChasing() {
            chasing = ""
            chasingSince = 0
        }

        private fun addChaser(call: String) {
            if (call !in chasers) chasers.add(call)
        }

        fun removeChaser(call: String) {
            chasers.removeAll { baseCall(it) == baseCall(call) }
        }

        fun expire(now: Long) {
            if (hosting && hostUntil in 1..now) {
                offAir()
                if (awaitingBeacon == "HOST") awaitingBeacon = ""
            }
            if (chasing.isNotEmpty() && now - chasingSince > MAX_OP_MINUTES * 60_000L) stopChasing()
        }

        fun hasWorked(station: String, now: Long): Boolean {
            val at = worked[baseCall(station)] ?: return false
            return now - at < MAX_OP_MINUTES * 60_000L
        }

        /** Applies a message from the bot. */
        fun follow(text: String, now: Long, me: String): Event {
            val trimmed = text.trim()
            val low = trimmed.lowercase(Locale.US)
            val words = words(trimmed)
            fun until(minutes: Int) { hostUntil = now + minutes * 60_000L }
            fun number(pattern: String) = Regex(pattern).find(low)?.groupValues?.get(1)?.toIntOrNull()

            if (low.startsWith(BEACON_PROMPT)) {
                awaitingBeacon = if (low.endsWith("go on the air")) "HOST" else "CHASE"
                return Event.BEACON
            }
            val mine = me.trim().lowercase(Locale.US)
            if (mine.isNotEmpty() && low.startsWith("$mine is on the air")) {
                hosting = true
                hostStartedAt = now
                until(OP_MINUTES)
                chasers.clear()
                awaitingBeacon = ""
                return Event.ON_AIR
            }
            if (low.startsWith("op complete")) {
                offAir()
                awaitingBeacon = ""
                return Event.OFF_AIR
            }
            if (low.startsWith("now chasing ") && words.size >= 3) {
                chasing = words[2].uppercase(Locale.US).trimEnd('.', ',', ';', ':', '!')
                chasingSince = now
                awaitingBeacon = ""
                return Event.CHASING
            }
            if (low.startsWith("no beacon") || low.startsWith("beacons arrived") || low.startsWith("beacons had") ||
                low.startsWith("no position report")) {
                awaitingBeacon = ""
                return Event.NONE
            }
            if (low.startsWith("staying on the air") || low.startsWith("at the 2 hour max")) {
                number("off the air in (\\d+)")?.let(::until)
                return Event.TIME
            }
            if (low.startsWith("time! ")) {
                words.getOrNull(1)?.toIntOrNull()?.let(::until)
                return Event.TIME
            }
            parseChasers(trimmed)?.let { page ->
                if (page.number == 1) chasers.clear()
                page.items.forEach(::addChaser)
                return Event.CHASERS
            }
            if (low.startsWith("no one is waiting")) {
                chasers.clear()
                return Event.CHASERS
            }
            if (listOf("done", "stay", "chasers", "qsl").any { low.startsWith("$it needs an op") }) {
                offAir()
                return Event.OFF_AIR
            }
            if (low.endsWith("went off the air. send cq to find another op.") && chasing.isNotEmpty()) {
                if (baseCall(words.first()) == baseCall(chasing)) stopChasing()
                return Event.CHASING
            }
            parseRelay(trimmed)?.let { relay ->
                if (relay.isQsl) {
                    worked[baseCall(relay.call)] = now
                    if (baseCall(relay.call) == baseCall(chasing)) stopChasing()
                    return Event.QSL
                }
                if (hosting) addChaser(relay.call)
                return Event.CHASER
            }
            if (hosting && "chasing" in low) {
                number("(\\d+) min left")?.let {
                    until(it)
                    return Event.TIME
                }
            }
            return Event.NONE
        }
    }

    /** The bot's sliding-window limits, checked before transmitting. */
    class RateLimiter {
        private val sent = mutableMapOf<String, MutableList<Long>>()

        /** Milliseconds until [command] may be sent again. */
        fun waitFor(command: String, now: Long): Long {
            val times = sent[command] ?: return 0
            return limits(command).maxOfOrNull { (count, window) ->
                val recent = times.filter { now - it < window * 1000L }.sorted()
                if (recent.size < count) 0L else recent[recent.size - count] + window * 1000L - now
            } ?: 0
        }

        fun note(command: String, now: Long) {
            val longest = limits(command).maxOfOrNull { it.second } ?: return
            val times = sent.getOrPut(command) { mutableListOf() }
            times.removeAll { now - it >= longest * 1000L }
            times.add(now)
        }

        // Pairs of message count and window in seconds.
        private fun limits(command: String): List<Pair<Int, Int>> = when (command) {
            "CQ", "INFO", "CHASERS", "STAY", "TIME", "HELP" -> listOf(1 to 180, 3 to 900)
            "CHASE" -> listOf(4 to 60, 8 to 600)
            "HOST", "PLAN" -> listOf(2 to 60, 3 to 600)
            "PING" -> listOf(2 to 60, 5 to 600)
            "BLAST" -> listOf(4 to 600, 8 to 3600)
            else -> emptyList()
        }
    }
}

/** The operator's saved messages for one command, one per line. */
object OtaTemplates {
    fun list(stored: String): List<String> = stored.split('\n').filter { it.isNotEmpty() }

    fun add(stored: String, message: String): String {
        val text = message.replace('\n', ' ').trim()
        if (text.isEmpty()) return stored
        return (list(stored).filter { it != text } + text).joinToString("\n")
    }

    fun remove(stored: String, message: String): String =
        list(stored).filter { it != message }.joinToString("\n")
}
