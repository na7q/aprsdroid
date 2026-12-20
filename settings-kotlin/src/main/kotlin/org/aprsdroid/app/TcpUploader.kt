package org.aprsdroid.app

import android.content.Context
import android.util.Log
import android.widget.Toast
import java.io.File
import java.io.FileNotFoundException
import java.net.Socket
import java.net.SocketTimeoutException
import java.security.KeyStore
import java.security.cert.X509Certificate
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509TrustManager
import net.ab0oo.aprs.parser.APRSPacket
import org.aprsdroid.app.settings.R

class TcpUploader(private val host: PacketServiceHost, private val prefs: PrefsWrapper) : PacketBackend {
    private val defaultAddress = if (prefs.getProto() == "aprsis") DEFAULT_APRS_IS_SERVER else "euro.aprs2.net"
    private val address = requireNotNull(prefs.getString("tcp.server", defaultAddress))
    private val timeoutSeconds = prefs.getStringInt("tcp.sotimeout", 120)
    private val reconnectSeconds = prefs.getStringInt("tcp.reconnect", 30)

    @Volatile private var connection: Connection? = null

    @Synchronized
    override fun start(): Boolean {
        if (connection == null) {
            val next = Connection()
            connection = next
            next.start()
        }
        return false
    }

    override fun update(packet: APRSPacket): String =
        connection?.transmit(packet) ?: "TCP disconnected"

    @Synchronized
    override fun stop() {
        val old = connection ?: return
        connection = null
        old.running = false
        old.interrupt()
        Thread({ old.disconnect() }, "APRSdroid TCP close").start()
        old.join(50)
    }

    private fun log(message: String) = host.postAddPost(StorageDatabase.Post.TYPE_INFO, R.string.post_info, message)

    private fun openTls(): Socket? {
        val service = host.service
        val directory = service.applicationContext.getDir("keystore", Context.MODE_PRIVATE)
        val file = File(directory, prefs.getCallsign() + ".p12")
        val password = "APRS".toCharArray()
        return try {
            val keys = KeyStore.getInstance("PKCS12")
            file.inputStream().use { keys.load(it, password) }
            for (alias in keys.aliases()) {
                if (keys.isKeyEntry(alias)) {
                    val certificate = keys.getCertificate(alias) as X509Certificate
                    certificate.checkValidity()
                    log("Loaded key: " + certificate.subjectX500Principal.toString()
                        .replace("OID.1.3.6.1.4.1.12348.1.1=", "CALLSIGN="))
                }
            }
            val keyManagers = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm())
            keyManagers.init(keys, password)
            val tls = SSLContext.getInstance("TLS")
            tls.init(keyManagers.keyManagers, arrayOf(LegacyAprsTrustManager), null)
            val endpoint = AprsPacket.parseHostPort(address, 24580)
            log(service.getString(R.string.post_connecting, endpoint.host, endpoint.port))
            (tls.socketFactory.createSocket(endpoint.host, endpoint.port) as SSLSocket).apply {
                enabledCipherSuites = tls.socketFactory.defaultCipherSuites
            }
        } catch (missing: FileNotFoundException) {
            log(service.getString(R.string.ssl_no_keyfile, prefs.getCallsign()))
            null
        } catch (error: Exception) {
            Log.w(TAG, "APRS-IS TLS connection failed", error)
            log(error.toString())
            null
        }
    }

    private inner class Connection : Thread("APRSdroid TCP connection") {
        @Volatile var running = true
        private var passcodeWarned = false
        @Volatile private var session: Session? = null

        private fun connect(): Session? {
            if (!running) return null
            val aprsIs = prefs.getProto() == "aprsis"
            val socket = (if (aprsIs) openTls() else null) ?: run {
                if (!running) return null
                val endpoint = AprsPacket.parseHostPort(address, 14580)
                log(host.service.getString(R.string.post_connecting, endpoint.host, endpoint.port))
                if (!passcodeWarned && aprsIs && prefs.getPasscode() == "-1") {
                    passcodeWarned = true
                    host.handler.post {
                        Toast.makeText(host.service, R.string.anon_warning, Toast.LENGTH_LONG).show()
                    }
                }
                Socket(endpoint.host, endpoint.port)
            }

            try {
                socket.keepAlive = true
                socket.soTimeout = timeoutSeconds * 1000
                // Publish the socket before protocol initialization so stop can interrupt stream I/O.
                synchronized(this) {
                    if (!running) {
                        socket.close()
                        return null
                    }
                    session = Session(socket)
                }
                val protocol = host.createProtocol(socket.getInputStream(), socket.getOutputStream())
                synchronized(this) {
                    val current = session
                    if (running && current?.socket === socket) {
                        current.protocol = protocol
                        return current
                    }
                }
                protocol.stop()
                return null
            } catch (error: Exception) {
                runCatching { socket.close() }
                throw error
            }
        }

        override fun run() {
            try {
                val first = try {
                    connect()
                } catch (error: Exception) {
                    if (running) host.postAbort(if (error is IllegalArgumentException) error.message
                        ?: error.toString() else error.toString())
                    return
                } ?: return
                var current = first
                if (!running) return
                host.postLinkOn(R.string.p_aprsis_tcp)
                host.postPosterStarted()

                while (running) {
                    try {
                        val protocol = requireNotNull(current.protocol)
                        while (running) {
                            val line = protocol.readPacket() ?: break
                            if (line.startsWith("#")) log(line)
                            else if (line.isNotEmpty()) host.postSubmit(line)
                        }
                    } catch (error: SocketTimeoutException) {
                        Log.i(TAG, "Reconnecting after socket timeout")
                    } catch (error: Exception) {
                        Log.d(TAG, "Disconnected", error)
                    }
                    if (!running) break
                    host.postLinkOff(R.string.p_aprsis_tcp)
                    val next = reconnect() ?: break
                    current = next
                    host.postLinkOn(R.string.p_aprsis_tcp)
                }
            } finally {
                disconnect()
            }
        }

        private fun reconnect(): Session? {
            while (running) {
                disconnect()
                log(host.service.getString(R.string.post_reconnect, reconnectSeconds))
                try {
                    sleep(reconnectSeconds * 1000L)
                    return connect()
                } catch (stop: InterruptedException) {
                    return null
                } catch (error: Exception) {
                    Log.d(TAG, "TCP reconnect failed", error)
                }
            }
            return null
        }

        fun transmit(packet: APRSPacket): String {
            val protocol = session?.protocol ?: return "TCP disconnected"
            protocol.writePacket(packet)
            return "TCP OK"
        }

        fun disconnect() {
            val old = synchronized(this) {
                val current = session
                session = null
                current
            } ?: return
            runCatching { old.socket.close() }
            runCatching { old.protocol?.stop() }
        }
    }

    private class Session(val socket: Socket) {
        @Volatile var protocol: TncProto? = null
    }

    private object LegacyAprsTrustManager : X509TrustManager {
        override fun checkClientTrusted(chain: Array<X509Certificate>?, authType: String?) {}
        override fun checkServerTrusted(chain: Array<X509Certificate>?, authType: String?) {}
        override fun getAcceptedIssuers(): Array<X509Certificate>? = null
    }

    private companion object {
        const val TAG = "APRSdroid.TcpUploader"
    }
}
