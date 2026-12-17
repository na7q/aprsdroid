package org.aprsdroid.app

import net.ab0oo.aprs.parser.APRSTypes
import net.ab0oo.aprs.parser.ObjectPacket
import net.ab0oo.aprs.parser.Parser
import net.ab0oo.aprs.parser.PositionPacket

internal data class MapStationPacket(val altitudeFeet: Int?, val weather: HubWeather.Report?) {
    companion object {
        fun decode(raw: String, call: String, origin: String?, time: Long): MapStationPacket? {
            return try {
                val outer = Parser.parse(raw)
                val packet = if (outer.type == APRSTypes.T_THIRDPARTY)
                    Parser.parse(outer.aprsInformation.toString().substring(1)) else outer
                if (packet.hasFault()) return null
                val field = packet.aprsInformation
                val position = when (field) {
                    is PositionPacket -> if (origin == null && packet.sourceCall == call) field.position else null
                    is ObjectPacket -> if (packet.sourceCall == origin &&
                        field.objectName.trim() == call.trim()) field.position else null
                    else -> null
                } ?: return null
                val altitude = AprsPacket.reportedAltitudeFeet(field, position)
                MapStationPacket(altitude, HubWeather.decode(raw, time)?.second)
            } catch (_: Exception) {
                null
            }
        }
    }
}
