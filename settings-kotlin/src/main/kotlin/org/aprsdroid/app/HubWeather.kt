package org.aprsdroid.app

import android.content.Context
import net.ab0oo.aprs.parser.APRSTypes
import net.ab0oo.aprs.parser.ObjectPacket
import net.ab0oo.aprs.parser.Parser
import net.ab0oo.aprs.parser.PositionPacket
import org.aprsdroid.app.StorageDatabase.Post
import org.aprsdroid.app.settings.R

internal object HubWeather {
    private val windPrefix = Regex("""^([0-9.]{3})/([0-9.]{3})""")
    private val fieldPrefix = Regex("""^(?:([csgtrpPLl])(-[0-9]{2}|[0-9. ]{3})|(h)([0-9. ]{2})|(b)([0-9. ]{5}))""")
    private val positionless = Regex("""^_[0-9]{8}""")

    data class Report(val time: Long, val fields: Map<Char, Int>) {
        fun withoutZeroReadings(metric: Boolean): Report = copy(fields = fields.filter { (key, value) ->
            when (key) {
                'h' -> true // APRS encodes 100% relative humidity as 00.
                't' -> value != if (metric) 32 else 0
                else -> value != 0
            }
        })

        private fun temperature(context: Context, metric: Boolean) = fields['t']?.let {
            if (metric) context.getString(R.string.hub_weather_c, (it - 32) * 5.0 / 9)
            else context.getString(R.string.hub_weather_f, it)
        }

        private fun humidity(context: Context) = fields['h']?.let {
            context.getString(R.string.hub_weather_humidity, if (it == 0) 100 else it)
        }

        private fun pressure(context: Context) =
            fields['b']?.let { context.getString(R.string.hub_weather_pressure, it / 10.0) }

        private fun wind(context: Context, metric: Boolean): String? {
            val speed = fields['s']
            val direction = fields['c']?.takeIf { it in 0..360 }
                ?.let { context.getString(R.string.hub_weather_direction, it) }
            val windInfo = listOfNotNull(direction, speed?.let { speed(context, it, metric) }).joinToString(" ")
            return windInfo.takeIf { it.isNotEmpty() }
                ?.let { context.getString(R.string.hub_weather_wind, it) }
        }

        private fun gust(context: Context, metric: Boolean) =
            fields['g']?.let { context.getString(R.string.hub_weather_gust, speed(context, it, metric)) }

        private fun solar(context: Context) = (fields['l']?.plus(1000) ?: fields['L'])
            ?.let { context.getString(R.string.hub_weather_solar, it) }

        private fun rainReadings(context: Context, metric: Boolean) = listOfNotNull(
            rain(context, 'r', metric, R.string.hub_weather_rain_hour),
            rain(context, 'p', metric, R.string.hub_weather_rain_day),
            rain(context, 'P', metric, R.string.hub_weather_rain_midnight)
        )

        fun display(context: Context, metric: Boolean) = (
            listOfNotNull(temperature(context, metric), wind(context, metric), gust(context, metric),
                humidity(context), pressure(context)) + rainReadings(context, metric) + listOfNotNull(solar(context))
        ).joinToString("  ·  ")

        fun forHub(metric: Boolean): Report = copy(fields = fields.filter { (key, value) ->
            key in "hl" || (value != 0 && !(key == 't' && metric && value == 32))
        })

        fun summary(context: Context, metric: Boolean): String {
            val primary = listOfNotNull(
                temperature(context, metric),
                humidity(context),
                fields['s']?.let { context.getString(R.string.hub_weather_wind, speed(context, it, metric)) }
            )
            val readings = primary.ifEmpty {
                listOfNotNull(
                    pressure(context),
                    rain(context, 'P', metric, R.string.hub_weather_rain_midnight),
                    rain(context, 'p', metric, R.string.hub_weather_rain_day),
                    rain(context, 'r', metric, R.string.hub_weather_rain_hour),
                    gust(context, metric),
                    solar(context),
                    wind(context, metric)
                ).take(2)
            }
            return readings.joinToString("  ·  ")
        }

        fun details(context: Context, metric: Boolean): String {
            val temperature = temperature(context, metric)
            val atmosphere = listOfNotNull(temperature, humidity(context), pressure(context))
            val windReadings = listOfNotNull(wind(context, metric), gust(context, metric))
            val firstLines = if (temperature != null && atmosphere.size == 1 && windReadings.isNotEmpty()) {
                listOf(atmosphere + windReadings)
            } else {
                listOf(atmosphere, windReadings)
            }
            return (firstLines + listOf(rainReadings(context, metric), listOfNotNull(solar(context))))
                .filter { it.isNotEmpty() }
                .joinToString("\n") { it.joinToString("  ·  ") }
        }

        private fun rain(context: Context, key: Char, metric: Boolean, label: Int): String? =
            fields[key]?.let {
                val amount = if (metric) context.getString(R.string.hub_weather_mm, it * 0.254)
                    else context.getString(R.string.hub_weather_inches, it / 100.0)
                context.getString(label, amount)
            }

        private fun speed(context: Context, mph: Int, metric: Boolean) =
            if (metric) context.getString(R.string.hub_speed_metric, mph * 1.609344)
            else context.getString(R.string.hub_speed_imperial, mph.toDouble())
    }

    fun load(database: StorageDatabase, since: Long): Map<String, Report> {
        val reports = linkedMapOf<String, Report>()
        database.getPosts(
            "ts > ? AND (type = ? OR (type = ? AND status = ?)) " +
                "AND instr(message, ':') > 0 AND substr(message, instr(message, ':') + 1, 1) IN ('!', '=', '/', '@', ';', '_', '}')",
            arrayOf(since.toString(), Post.TYPE_INCMG.toString(), Post.TYPE_IG.toString(), "APRS-IS Received"),
            null
        ).use { packets ->
            while (reports.size < 300 && packets.moveToNext()) {
                val entry = decode(packets.getString(Post.COLUMN_MESSAGE), packets.getLong(Post.COLUMN_TS)) ?: continue
                if (entry.first !in reports) reports[entry.first] = entry.second
            }
        }
        return reports
    }

    internal fun decode(raw: String, time: Long): Pair<String, Report>? {
        return try {
            val outer = Parser.parse(raw)
            val packet = if (outer.type == APRSTypes.T_THIRDPARTY)
                Parser.parse(outer.aprsInformation.toString().substring(1)) else outer
            if (packet.hasFault()) return null
            val field = packet.aprsInformation ?: return null
            val isPositionless = packet.type == APRSTypes.T_WX
            val position = when (field) {
                is PositionPacket -> field.position
                is ObjectPacket -> field.position
                else -> null
            }
            if (!isPositionless && position == null) return null
            if (field is ObjectPacket && !field.isLive) return null
            val body = if (isPositionless)
                positionless.matchAtStart(field.toString()) ?: return null
                else field.comment.orEmpty()
            val values = decodeFields(body, position?.symbolCode == '_')
            val isWeather = isPositionless || position?.symbolCode == '_' ||
                ('t' in values && values.keys.any { it in "hbrpPgs" })
            if (!isWeather || values.isEmpty()) return null
            val call = if (field is ObjectPacket) field.objectName.trim() else packet.sourceCall
            call to Report(time, values)
        } catch (_: Exception) {
            null
        }
    }

    private fun Regex.matchAtStart(body: String): String? =
        find(body)?.let { body.substring(it.value.length) }

    private fun decodeFields(body: String, weatherSymbol: Boolean): Map<Char, Int> {
        var rest = body.trimStart()
        val values = mutableMapOf<Char, Int>()
        if (weatherSymbol) windPrefix.find(rest)?.let { wind ->
            wind.groupValues[1].toIntOrNull()?.let { values['c'] = it }
            wind.groupValues[2].toIntOrNull()?.let { values['s'] = it }
            rest = rest.substring(wind.value.length)
        }
        while (true) {
            val field = fieldPrefix.find(rest) ?: break
            val code = (field.groups[1] ?: field.groups[3] ?: field.groups[5])!!.value.single()
            val value = (field.groups[2] ?: field.groups[4] ?: field.groups[6])!!.value.toIntOrNull()
            if (value != null) values[code] = value
            rest = rest.substring(field.value.length)
        }
        return values
    }
}
