package org.aprsdroid.app

import android.location.Location
import java.util.Locale
import java.util.regex.Pattern
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.ln
import kotlin.math.pow
import kotlin.math.roundToInt
import net.ab0oo.aprs.parser.CourseAndSpeedExtension
import net.ab0oo.aprs.parser.InformationField
import net.ab0oo.aprs.parser.Position

object AprsPacket {
    data class MicEStatus(val a: Int, val b: Int, val c: Int)
    data class MicEInfo(val payload: String, val west: Int, val longOffset: Int)
    data class CourseSpeed(val speed: Int, val course: Int)
    data class Coordinates(val latitude: String, val longitude: String)
    data class Endpoint(val host: String, val port: Int)
    private data class DegreesMinutes(val degrees: Int, val minutes: Int, val hundredths: Int)

    private const val MIC_E_CHARACTERS = "0123456789ABCDEFGHIJKLPQRSTUVWXYZ"
    private val statusCodes = listOf("EMERGENCY!", "Priority", "Special", "Committed",
        "Returning", "In Service", "En Route", "Off Duty")

    @JvmStatic
    fun statusToBits(status: String): MicEStatus {
        val code = statusCodes.indexOf(status).takeIf { it >= 0 } ?: 7
        return MicEStatus(code shr 2, (code shr 1) and 1, code and 1)
    }

    private fun degreesMinutes(coordinate: Double): DegreesMinutes {
        val absolute = abs(coordinate)
        val degrees = floor(absolute).toInt()
        val minutes = (absolute - degrees) * 60
        val wholeMinutes = floor(minutes).toInt()
        return DegreesMinutes(degrees, wholeMinutes, floor(100 * (minutes - wholeMinutes)).toInt())
    }

    @JvmStatic
    fun encodeDest(latitude: Double, longOffset: Int, west: Int,
                   messageA: Int, messageB: Int, messageC: Int, ambiguity: Int): String {
        val (degrees, minutes, hundredths) = degreesMinutes(latitude)
        val digits = intArrayOf(degrees / 10, degrees % 10, minutes / 10, minutes % 10,
            hundredths / 10, hundredths % 10)
        val flags = intArrayOf(messageA, messageB, messageC, if (latitude < 0) 0 else 1,
            longOffset, west)
        val text = CharArray(digits.size) { i ->
            MIC_E_CHARACTERS[digits[i] + if (flags[i] == 1) 22 else 0]
        }
        for (i in text.size - ambiguity.coerceIn(0, 4) until text.size) {
            text[i] = if (flags[i] == 1) 'Z' else 'L'
        }
        return String(text)
    }

    @JvmStatic
    fun encodeInfo(longitude: Double, speed: Double, heading: Double, symbol: String): MicEInfo {
        val (degrees, minutes, hundredths) = degreesMinutes(longitude)
        val west = if (longitude < 0) 1 else 0
        val offset = if (degrees in 10..99) 0 else 1
        val longitudeByte = when (degrees) {
            in 0..9 -> degrees + 118
            in 10..99 -> degrees + 28
            in 100..109 -> degrees + 8
            else -> degrees - 72
        }
        val speedTens = floor(speed / 10.0).toInt()
        val speedUnits = speed - speedTens * 10
        val headingHundreds = floor(heading / 100.0).toInt()
        val headingRemainder = heading - headingHundreds * 100
        val payload = buildString {
            append('`')
            append(longitudeByte.toChar())
            append((minutes + if (minutes <= 9) 88 else 28).toChar())
            append((hundredths + 28).toChar())
            append((speedTens + if (speed <= 199) 108 else 28).toChar())
            append((floor(speedUnits * 10).toInt() + headingHundreds + 32).toChar())
            append((headingRemainder + 28).toInt().toChar())
            append(symbol[1])
            append(symbol[0])
            append('`')
        }
        return MicEInfo(payload, west, offset)
    }

    @JvmStatic
    fun altitude(feet: Double): String {
        val relative = Math.round(feet * 0.3048).toInt() + 10000
        val remainder = relative % 8281
        return buildString {
            append((floor(relative / 8281.0).toInt() + 33).toChar())
            append((floor(remainder / 91.0).toInt() + 33).toChar())
            append((remainder % 91 + 33).toChar())
            append('}')
        }
    }

    @JvmStatic
    fun formatCourseSpeedMice(location: Location): CourseSpeed {
        val speed = if (location.hasSpeed() && location.speed > 2) mps2kt(location.speed.toDouble()) else 0
        val bearing = if (location.hasBearing()) location.bearing.toInt() else 0
        return CourseSpeed(speed, bearing)
    }

    @JvmStatic
    fun formatAltitudeMice(location: Location): Int? =
        if (location.hasAltitude()) m2ft(location.altitude) else null

    @JvmStatic
    fun passcode(callssid: String): Int {
        val call = callssid.substringBefore('-').toUpperCase(Locale.getDefault()) + '\u0000'
        var hash = 0x73e2
        for (i in 0 until call.length - 1 step 2) {
            hash = hash xor (call[i].toInt() shl 8)
            hash = hash xor call[i + 1].toInt()
        }
        return hash and 0x7fff
    }

    @JvmStatic
    fun passcodeAllowed(callssid: String, pass: String?, optional: Boolean): Boolean =
        when (pass) {
            "", "-1" -> optional
            else -> passcode(callssid).toString() == pass
        }

    @JvmStatic
    fun formatCallSsid(callsign: String, ssid: String?): String =
        if (ssid.isNullOrEmpty()) callsign else "$callsign-$ssid"

    private fun m2ft(meters: Double) = (meters * 3.2808399).toInt()
    private fun mps2kt(mps: Double) = (mps * 1.94384449).toInt()

    @JvmStatic
    fun formatAltitude(location: Location): String =
        if (location.hasAltitude()) "/A=%06d".format(Locale.ROOT, m2ft(location.altitude)) else ""

    @JvmStatic
    fun formatAltitudeCompressed(location: Location): String {
        if (!location.hasAltitude()) return ""
        val compressed = (ln(m2ft(location.altitude).toDouble()) / ln(1.002) + 0.5).toInt()
        return compressedPair(compressed / 91, compressed % 91)
    }

    @JvmStatic
    fun formatCourseSpeed(location: Location): String {
        if (!location.hasSpeed() || !location.hasBearing()) return ""
        return "%03d/%03d".format(Locale.ROOT, location.bearing.toInt(), mps2kt(location.speed.toDouble()))
    }

    @JvmStatic
    fun formatCourseSpeedCompressed(location: Location): String {
        if (!location.hasSpeed() || !location.hasBearing()) return ""
        val bearing = location.bearing.toInt() / 4
        val speed = (ln(mps2kt(location.speed.toDouble()).toDouble()) / ln(1.08) - 1).toInt()
        return compressedPair(bearing, speed)
    }

    private fun compressedPair(first: Int, second: Int): String = String(charArrayOf(
        (first.toByte() + 33).coerceAtLeast(33).toChar(),
        (second.toByte() + 33).coerceAtLeast(33).toChar()
    ))

    @JvmStatic
    fun formatFreq(courseSpeed: String, freq: Float): String =
        if (freq == 0f) "" else (if (courseSpeed.isEmpty()) "" else "/") + formatFreqMice(freq)

    @JvmStatic
    fun formatFreqMice(freq: Float): String =
        if (freq == 0f) "" else "%07.3fMHz".format(Locale.ROOT, freq)

    @JvmStatic
    fun formatLogin(callsign: String, ssid: String?, passcode: String, version: String) =
        "user ${formatCallSsid(callsign, ssid)} pass $passcode vers $version"

    @JvmStatic
    fun formatRangeFilter(location: Location?, range: Int): String =
        if (location == null) "" else "r/%1.3f/%1.3f/%d".format(
            Locale.ROOT, location.latitude, location.longitude, range)

    private fun formatDms(coordinate: Float, directions: String): String {
        val (degrees, minutes, seconds) = Location.convert(
            abs(coordinate).toDouble(), Location.FORMAT_SECONDS).split(':')
        return "%2s° %2s' %s\" %s".format(degrees, minutes, seconds,
            directions[if (coordinate < 0) 1 else 0])
    }

    @JvmStatic
    fun formatCoordinates(latitude: Float, longitude: Float) =
        Coordinates(formatDms(latitude, "NS"), formatDms(longitude, "EW"))

    @JvmStatic
    fun parseHostPort(hostPort: String, defaultPort: Int): Endpoint {
        val parts = colon.split(hostPort.trim { it <= ' ' })
        return Endpoint(parts[0], parts.getOrNull(1)?.toIntOrNull() ?: defaultPort)
    }

    @JvmStatic
    fun position2location(time: Long, position: Position, extension: CourseAndSpeedExtension?): Location =
        Location("APRS").apply {
            latitude = position.latitude
            longitude = position.longitude
            this.time = time
            accuracy = ambiguityMeters[position.positionAmbiguity].toFloat()
            if (extension != null) {
                bearing = extension.course.toFloat()
                speed = extension.speed / 1.94384449f
            }
        }

    private val colon = Pattern.compile(":")
    private val ambiguityMeters = intArrayOf(6, 37185, 6200, 620, 62)

    private val kenwoodModels = mapOf(
        ">" to "TH-D7A",
        "=" to "TM-D710",
        "^" to "TH-D74",
        "&" to "TH-D75",
        "]" to "TM-D700"
    )

    private val micEModels = mapOf(
        "_ " to "VX-8",
        "_\"" to "FTM-350",
        "_#" to "VX-8G",
        "_$" to "FT1D",
        "_(" to "FT2D",
        "_0" to "FT3D",
        "_3" to "FT5D",
        "_1" to "FTM-300D",
        "_2" to "FTM-200D",
        "_4" to "FTM-500D",
        "_)" to "FTM-100D",
        "_%" to "FTM-400DR",
        "(5" to "D578UV",
        "(8" to "D878UV",
        "|3" to "TinyTrak3",
        "|4" to "TinyTrak4",
        "^v" to "anyfrog",
        "*v" to "Tracker",
        ":2" to "VP-Tracker",
        " X" to "AP510",
        "[1" to "APRSdroid"
    )

    private val commentPrefixes = listOf(
        "PHG\\d{4,5}/?",
        "RNG\\d{4}/?",
        "DFS\\d{4}/?"
    ).map(::Regex)

    private val weatherFields = listOf(
        "\\.\\.\\./\\.\\.\\.",
        "\\.\\.\\./\\d{3}",
        "\\d{3}/\\.\\.\\.",
        "c\\d{3}",
        "c[ .]{3}",
        "s\\d{3}",
        "s[ .]{3}",
        "g\\d{3}",
        "g[ .]{3}",
        "t\\d{3}",
        "t[ .]{3}",
        "r\\d{3}",
        "r[ .]{3}",
        "p\\d{3}",
        "p[ .]{3}",
        "P\\d{3}",
        "P[ .]{3}",
        "h\\d{2,3}",
        "h[ .]{2,3}",
        "b\\d{5}",
        "b[ .]{3,5}",
        "L\\d{3}",
        "L[ .]{3}"
    ).map(::Regex)

    private val frequency = Regex(".*?(\\d{2,3}[.,]\\d{3,4}).*?")
    private val advertisedTone = Regex(
        """^\s*(?:MHz)?[\s,;/]*(T(?:[0-9]{3}|off)|D[0-7]{3})(?![A-Za-z0-9])""",
        RegexOption.IGNORE_CASE)
    private val altitudeMarker = Regex("/?A=(-\\d{5}|\\d{6})")
    private val courseSpeedMarker = Regex("^\\d{3}/\\d{3}(/A=(-?\\d{5}|\\d{6}))?/?")
    private val base91Telemetry = Regex("""\|[^|]{2,12}\|""")
    private val exclamationData = Regex("""![!-~]+!""")

    @JvmStatic
    fun parseQrg(comment: String?): String? =
        comment?.let { frequency.matchEntire(it)?.groupValues?.get(1) }

    fun parseAdvertisedTone(comment: String?, qrg: String): String? {
        if (comment == null || qrg.isBlank()) return null
        val offset = comment.indexOf(qrg)
        if (offset < 0) return null
        return advertisedTone.find(comment.substring(offset + qrg.length))?.groupValues?.get(1)
    }

    @JvmStatic
    fun reportedAltitudeFeet(field: InformationField, position: Position): Int? {
        field.comment?.let { altitudeMarker.find(it)?.groupValues?.get(1)?.toIntOrNull() }
            ?.let { return it }
        position.altitude.takeUnless { it == -1 }?.let { return it }
        return encodedAltitudeFeet(field.rawBytes?.toString(Charsets.US_ASCII).orEmpty())
    }

    @JvmStatic
    fun encodedAltitudeFeet(payload: String): Int? {
        val positionStart = when (payload.firstOrNull()) {
            '!', '=' -> 1
            '/', '@' -> 8
            ';' -> 18
            '\'', '`' -> {
                val model = payload.getOrNull(9)
                val start = if (model != null && model in ">]`") 10 else 9
                if (payload.getOrNull(start + 3) != '}') return null
                val encoded = base91Value(payload.substring(start, start + 3)) ?: return null
                return ((encoded - 10000) / 0.3048).roundToInt()
            }
            else -> return null
        }
        val compressionType = payload.getOrNull(positionStart + 12) ?: return null
        if (compressionType !in '!'..'{' || ((compressionType - '!') and 0x18) != 0x10) return null
        if (payload[positionStart].isDigit() && payload[positionStart + 4] == '.' &&
            payload[positionStart + 7] in "NS") return null
        val encoded = base91Value(payload.substring(positionStart + 10, positionStart + 12)) ?: return null
        return 1.002.pow(encoded).roundToInt()
    }

    private fun base91Value(value: String): Int? =
        if (value.all { it in '!'..'{' }) value.fold(0) { result, digit -> result * 91 + (digit - '!') }
        else null

    @JvmStatic
    fun parseComment(comment: String): String {
        var text = comment
        if (micEModels.containsKey(text.takeLast(2))) text = text.dropLast(2)
        if (kenwoodModels.containsKey(text.takeLast(1))) text = text.dropLast(1)
        val delimiter = text.indexOf('}')
        if (delimiter in 0..3) text = text.substring(delimiter + 1).trim { it <= ' ' }
        for (prefix in commentPrefixes) text = prefix.replaceFirst(text, "").trim { it <= ' ' }
        if (altitudeMarker.containsMatchIn(text)) text = altitudeMarker.replace(text, "").trim { it <= ' ' }
        if (courseSpeedMarker.containsMatchIn(text)) text = courseSpeedMarker.replace(text, "").trim { it <= ' ' }
        for (weather in weatherFields) text = weather.replace(text, "").trim { it <= ' ' }
        if (base91Telemetry.containsMatchIn(text)) text = base91Telemetry.replace(text, "").trim { it <= ' ' }
        if (exclamationData.containsMatchIn(text)) text = exclamationData.replace(text, "").trim { it <= ' ' }
        return text
    }
}
