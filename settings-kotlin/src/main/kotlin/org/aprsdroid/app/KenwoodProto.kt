package org.aprsdroid.app

import android.content.Context
import android.location.GpsStatus
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.location.OnNmeaMessageListener
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import java.io.BufferedReader
import java.io.InputStream
import java.io.OutputStream
import java.util.concurrent.Executors
import net.ab0oo.aprs.parser.APRSPacket
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class KenwoodProto(private val host: PacketServiceHost, input: InputStream, output: OutputStream) :
    TncProto(null) {
    private val reader = input.bufferedReader(java.nio.charset.Charset.defaultCharset())
    private val writer = output.writer(java.nio.charset.Charset.defaultCharset())
    private val main = Handler(Looper.getMainLooper())
    private val manager = host.service.getSystemService(Context.LOCATION_SERVICE) as LocationManager
    private val outgoingGps = Executors.newSingleThreadExecutor()
    private var oldNmea: GpsStatus.NmeaListener? = null
    private var nmea: OnNmeaMessageListener? = null
    private val gps = object : LocationListener {
        override fun onLocationChanged(location: Location) {}
        override fun onProviderDisabled(provider: String) {}
        override fun onProviderEnabled(provider: String) {}
        override fun onStatusChanged(provider: String, status: Int, extras: Bundle?) {}
    }

    init {
        if (host.prefs.getBoolean("kenwood.gps", false)) main.post { startGps() }
    }

    private fun startGps() {
        try {
            manager.requestLocationUpdates(LocationManager.GPS_PROVIDER, 0, 0f, gps)
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) {
                val listener = GpsStatus.NmeaListener { _, message -> forwardGps(message) }
                oldNmea = listener
                manager.addNmeaListener(listener)
            } else {
                val listener = OnNmeaMessageListener { message, _ -> forwardGps(message) }
                nmea = listener
                manager.addNmeaListener(listener)
            }
        } catch (error: SecurityException) {
            Log.w(TAG, "Kenwood GPS permission unavailable", error)
        }
    }

    override fun readPacket(): String? {
        var line: String
        do {
            line = reader.readLine() ?: return null
        } while (line.isEmpty())
        if (line.contains("] <UI") && line.endsWith(">:")) {
            return YAESU_HEADER.replace(line, ":") + (reader.readLine() ?: return null)
        }
        return waypoint(line)
    }

    private fun waypoint(line: String): String {
        val parts = line.split(',', '*')
        return when (parts[0]) {
            "\$PKWDWPL" -> {
                val symbol = parts[12]
                "${parts[11].trim()}>APRS:!${parts[3]}${parts[4]}${symbol[0]}${parts[5]}${parts[6]}${symbol[1]}"
            }
            "\$GPWPL" -> "${parts[5].trim()}>APRS:!${parts[1]}${parts[2]}/${parts[3]}${parts[4]}/"
            else -> PROMPT.replaceFirst(line, "")
        }
    }

    override fun writePacket(packet: APRSPacket) {}

    private fun forwardGps(message: String) {
        if (!message.startsWith("\$GPGGA") && !message.startsWith("\$GPRMC")) return
        if (outgoingGps.isShutdown) return
        outgoingGps.execute {
            try {
                writer.write(message)
                writer.flush()
            } catch (error: Exception) {
                Log.w(TAG, "Error sending NMEA to Kenwood", error)
            }
        }
        if (host.prefs.getBoolean("kenwood.gps_debug", false)) {
            host.postAddPost(StorageDatabase.Post.TYPE_TX, R.string.p_conn_kwd, message.trim())
        }
    }

    override fun stop() {
        main.post {
            manager.removeUpdates(gps)
            oldNmea?.let { manager.removeNmeaListener(it) }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                nmea?.let { manager.removeNmeaListener(it) }
            }
            outgoingGps.shutdownNow()
        }
    }

    private companion object {
        const val TAG = "APRSdroid.KenwoodProto"
        val PROMPT = Regex("^(cmd:)+")
        val YAESU_HEADER = Regex(" \\[[0-9/: ]+\\] <UI ?[A-Z]?>:\$")
    }
}
