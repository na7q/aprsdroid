package org.aprsdroid.app

import android.util.Log
import org.apache.http.client.methods.HttpPost
import org.apache.http.entity.StringEntity
import org.apache.http.impl.client.DefaultHttpClient
import net.ab0oo.aprs.parser.APRSPacket

@Suppress("DEPRECATION")
class HttpPostUploader(prefs: PrefsWrapper) : PacketBackend {
    private val host = requireNotNull(prefs.getString("http.server", "srvr.aprs-is.net"))
    private val login = prefs.getLoginString()

    override fun start() = true

    override fun update(packet: APRSPacket): String {
        val url = if (':' in host) host else "http://$host:8080/"
        val post = HttpPost(url).apply {
            entity = StringEntity("$login\r\n$packet\r\n")
            addHeader("Content-Type", "application/octet-stream")
            addHeader("Accept-Type", "text/plain")
        }
        val client = DefaultHttpClient()
        try {
            val status = client.execute(post).statusLine
            Log.d("APRSdroid.HttpPost", "doPost(): $status")
            return "HTTP ${status.reasonPhrase}"
        } finally {
            client.connectionManager.shutdown()
        }
    }

    override fun stop() {}
}
