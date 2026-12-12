package org.aprsdroid.app

import android.util.Log
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.nio.charset.Charset
import net.ab0oo.aprs.parser.APRSPacket

class UdpUploader(prefs: PrefsWrapper) : PacketBackend {
    private val host = requireNotNull(prefs.getString("udp.server", "srvr.aprs-is.net"))
    private val login = prefs.getLoginString()
    private val socket = lazy { DatagramSocket() }

    override fun start() = true

    override fun update(packet: APRSPacket): String {
        val endpoint = AprsPacket.parseHostPort(host, 8080)
        val address = InetAddress.getByName(endpoint.host)
        val bytes = "$login\r\n$packet\r\n".toByteArray(Charset.defaultCharset())
        socket.value.send(DatagramPacket(bytes, bytes.size, address, endpoint.port))
        Log.d("APRSdroid.Udp", "update(): sent '$packet' to $host")
        return "UDP OK"
    }

    override fun stop() {
        if (socket.isInitialized()) socket.value.close()
    }
}
