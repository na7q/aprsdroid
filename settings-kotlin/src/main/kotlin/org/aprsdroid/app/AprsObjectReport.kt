package org.aprsdroid.app

import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import kotlin.math.abs
import kotlin.math.roundToInt

internal object AprsObjectReport {
    const val NAME_LIMIT = 9
    const val COMMENT_LIMIT = 43
    const val DEFAULT_SYMBOL = "/o"

    fun validName(name: String) = name.length in 1..NAME_LIMIT && name.all { it in ' '..'~' }
    fun validComment(comment: String) = comment.length <= COMMENT_LIMIT && comment.all { it in ' '..'~' }

    fun encode(name: String, latitude: Double, longitude: Double, symbol: String,
               comment: String, time: Long): String {
        require(validName(name) && validComment(comment))
        require(latitude in -90.0..90.0 && longitude in -180.0..180.0)
        require(symbol.length == 2 && (symbol[0] == '/' || symbol[0] == '\\' ||
            symbol[0] in 'A'..'Z' || symbol[0] in '0'..'9') && symbol[1] in '!'..'~')
        val lat = coordinate(latitude, 2, 'N', 'S')
        val lon = coordinate(longitude, 3, 'E', 'W')
        return ";${name.padEnd(NAME_LIMIT)}*${timestamp(time)}$lat${symbol[0]}$lon${symbol[1]}$comment"
    }

    fun timestamp(time: Long): String = SimpleDateFormat("ddHHmm'z'", Locale.US).apply {
        timeZone = TimeZone.getTimeZone("UTC")
    }.format(Date(time))

    private fun coordinate(value: Double, degreeDigits: Int, positive: Char, negative: Char): String {
        val hundredths = (abs(value) * 6000).roundToInt()
        return String.format(Locale.US, "%0${degreeDigits}d%02d.%02d%c",
            hundredths / 6000, hundredths / 100 % 60, hundredths % 100,
            if (value < 0) negative else positive)
    }
}
