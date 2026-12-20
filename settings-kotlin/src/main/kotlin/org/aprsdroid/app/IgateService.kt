package org.aprsdroid.app

import android.util.Log
import java.io.IOException
import java.io.PrintWriter
import java.net.Socket
import java.util.ArrayDeque
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import net.ab0oo.aprs.parser.APRSPacket
import net.ab0oo.aprs.parser.MessagePacket
import net.ab0oo.aprs.parser.Parser
import net.ab0oo.aprs.parser.PositionPacket
import org.aprsdroid.app.StorageDatabase.Post

class IgateService(private val host: Host, private val prefs: PrefsWrapper) {
    interface Host {
        val version: String
        fun connectionChanged()
        fun addPost(type: Int, status: String, message: String)
        fun sendThirdPartyPacket(packet: String)
    }

    @Volatile private var active: Connection? = null
    private val localSender = ThreadPoolExecutor(1, 1, 0L, TimeUnit.MILLISECONDS,
        ArrayBlockingQueue<Runnable>(64), { task -> Thread(task, "APRSdroid IGate local send") })
    private val hostPort = prefs.getString("p.igserver", "rotate.aprs2.net") ?: "rotate.aprs2.net"
    private val readTimeout = prefs.getStringInt("p.igsotimeout", 120)
    private val retrySeconds = prefs.getStringInt("p.igconnectretry", 30)

    @Synchronized
    fun start() {
        if (active != null) return
        val next = Connection()
        active = next
        next.start()
    }

    @Synchronized
    fun stop() {
        val previous = active ?: return
        active = null
        previous.disconnect()
        info("IGate Stopped")
    }

    fun isActive(): Boolean = active != null

    fun isConnectionRunning(): Boolean = active?.connected == true

    fun handlePostSubmitData(packet: String) {
        active?.forwardFromRadio(packet)
    }

    fun sendLocalPacket(packet: String) {
        active?.queueLocalPacket(packet)
    }

    fun shutdownLocalSender() {
        localSender.shutdownNow()
    }

    private fun info(message: String) = host.addPost(Post.TYPE_INFO, "APRS-IS", message)

    private inner class Connection : Thread("APRSdroid iGate") {
        @Volatile private var socket: Socket? = null
        @Volatile private var writer: PrintWriter? = null
        @Volatile var connected = false
            private set
        private val lastHeard = ConcurrentHashMap<String, Long>()
        private val messageSenders = mutableSetOf<String>()
        private val oneMinute = ArrayDeque<Long>()
        private val fiveMinutes = ArrayDeque<Long>()

        fun disconnect() {
            interrupt()
            closeSocket()
        }

        private fun closeSocket() {
            val (previousSocket, wasConnected) = synchronized(this) {
                val previous = socket to connected
                connected = false
                writer = null
                socket = null
                previous
            }
            runCatching { previousSocket?.close() }
            if (wasConnected) host.connectionChanged()
        }

        override fun run() {
            try {
                val parts = hostPort.split(':').dropLastWhile { it.isEmpty() }
                val name = if (parts.size == 2) parts[0] else hostPort
                val port = if (parts.size == 2) parts[1].toInt() else 14580
                while (active === this) {
                    try {
                        lastHeard.clear()
                        messageSenders.clear()
                        oneMinute.clear()
                        fiveMinutes.clear()
                        info("Starting IGate...")
                        info("Connecting to $name:$port")
                        val opened = Socket()
                        synchronized(this) {
                            if (active !== this) {
                                opened.close()
                                return
                            }
                            socket = opened
                        }
                        opened.connect(java.net.InetSocketAddress(name, port))
                        opened.soTimeout = readTimeout * 1000
                        val output = PrintWriter(opened.getOutputStream(), true)
                        val version = host.version.filter { it.isDigit() }.takeLast(2).toList().joinToString(".")
                        output.println("user ${prefs.getCallSsid()} pass ${prefs.getPasscode()} vers APRSdroid $version\r\n")
                        output.println("#filter ${prefs.getString("p.igfilter", "")}\r\n")
                        if (output.checkError()) throw IOException("Unable to send IGate login")
                        synchronized(this) {
                            if (active !== this || socket !== opened) return
                            writer = output
                            connected = true
                        }
                        host.connectionChanged()
                        info("Connected to APRS-IS")
                        val input = opened.getInputStream().bufferedReader(java.nio.charset.Charset.defaultCharset())
                        while (active === this) {
                            val line = input.readLine() ?: break
                            handleInbound(line)
                        }
                    } catch (error: IOException) {
                        if (active === this) Log.w(TAG, "iGate connection lost", error)
                    } finally {
                        closeSocket()
                    }
                    if (active !== this || !prefs.getBoolean("service_running", false) || !prefs.isIgateEnabled()) return
                    info("Connection lost... Reconnecting in $retrySeconds seconds")
                    sleep(retrySeconds * 1000L)
                }
            } catch (interrupted: InterruptedException) {
                interrupt()
            } catch (error: Exception) {
                if (active === this) Log.w(TAG, "iGate startup failed", error)
            } finally {
                closeSocket()
                synchronized(this@IgateService) { if (active === this) active = null }
                host.connectionChanged()
            }
        }

        fun queueLocalPacket(data: String) {
            val output = writer ?: return
            try {
                localSender.execute {
                    if (active !== this || writer !== output || !prefs.getBoolean("p.positiontois", false)) {
                        return@execute
                    }
                    try {
                        forwardFromRadio(data, output)
                    } catch (error: Exception) {
                        Log.w(TAG, "Unable to send local packet to APRS-IS", error)
                    }
                }
            } catch (error: RejectedExecutionException) {
                if (!localSender.isShutdown) Log.w(TAG, "APRS-IS send queue full; local packet dropped")
            }
        }

        fun forwardFromRadio(data: String, output: PrintWriter? = writer) {
            val outgoing = gatedUplink(data, prefs.getCallSsid(), prefs.getBoolean("p.aprsistorf", false)) ?: return
            lastHeard[outgoing.substringBefore('>').trim { it <= ' ' }] = System.currentTimeMillis()
            if (output == null) return
            // Socket shutdown must be able to interrupt a stalled write.
            val sent = synchronized(output) {
                if (writer !== output) return
                output.println(outgoing)
                !output.checkError()
            }
            if (sent) host.addPost(Post.TYPE_IG, "APRS-IS Sent", outgoing)
        }

        private fun handleInbound(line: String) {
            val hideTraffic = prefs.getBoolean("p.aprsistraffic", false)
            val bidirectional = prefs.getBoolean("p.aprsistorf", false)
            if (line.startsWith("#")) {
                if (!hideTraffic) info(line)
                return
            }
            val packet = if (hideTraffic || bidirectional) try {
                Parser.parse(line)
            } catch (error: Exception) {
                Log.w(TAG, "Invalid APRS-IS packet", error)
                null
            } else null
            if (bidirectional && packet != null) {
                try {
                    downlink(packet)?.let { host.sendThirdPartyPacket(it) }
                } catch (error: Exception) {
                    Log.w(TAG, "Unable to gate APRS-IS packet", error)
                }
            }
            if (!hideTraffic || packet?.aprsInformation is MessagePacket) {
                host.addPost(Post.TYPE_IG, "APRS-IS Received", line)
            }
        }

        private fun downlink(packet: APRSPacket): String? {
            val source = packet.sourceCall
            val payload = packet.aprsInformation
            val now = System.currentTimeMillis()
            when (payload) {
                is MessagePacket -> {
                    val target = messageTarget(payload.toString()) ?: return null
                    val heard = lastHeard[target] ?: return null
                    if (now - heard > prefs.getStringInt("p.timelastheard", 30) * 60_000L) return null
                    messageSenders.add(source)
                }
                is PositionPacket -> if (!messageSenders.remove(source)) return null
                else -> return null
            }
            while (oneMinute.peekFirst()?.let { now - it > 60_000L } == true) oneMinute.removeFirst()
            while (fiveMinutes.peekFirst()?.let { now - it > 300_000L } == true) fiveMinutes.removeFirst()
            val limit = when {
                oneMinute.size >= prefs.getStringInt("p.ratelimit1", 6) -> "1 minute"
                fiveMinutes.size >= prefs.getStringInt("p.ratelimit5", 10) -> "5 minutes"
                else -> null
            }
            if (limit != null) {
                host.addPost(Post.TYPE_ERROR, "APRS-IS > RF", "Packet limit exceeded for $limit. Packet dropped.")
                return null
            }
            oneMinute.addLast(now)
            fiveMinutes.addLast(now)
            val myCall = prefs.getCallSsid()
            val path = prefs.getString("igpath", "WIDE1-1")
            val trailer = if (path.isNullOrEmpty()) "" else ",$path"
            return "$myCall>${host.version}$trailer:}$source>${packet.destinationCall},TCPIP,$myCall*:$payload"
        }
    }

    companion object {
        private const val TAG = "IgateService"
        private val DISALLOWED_DESTINATIONS = setOf("BLN", "NWS", "SKY", "CWA", "BOM")
        private val TELEMETRY = listOf(":PARM.", ":UNIT.", ":EQNS.", ":BITS.")
        private val WHITESPACE = Regex("\\s")

        @JvmStatic
        fun gatedUplink(data: String, call: String, bidirectional: Boolean): String? {
            if (listOf("RFONLY", "TCPIP", "NOGATE").any { it in data }) return null
            val payload = data.indexOf(':')
            if (payload < 0) return data
            val construct = if (bidirectional) "qAR" else "qAO"
            return data.substring(0, payload) + ",$construct,$call" + data.substring(payload)
        }

        private fun messageTarget(payload: String): String? {
            if (!payload.startsWith(":") || payload.length < 11) return null
            if (payload.length >= 16 && TELEMETRY.any { payload.startsWith(it, 10) }) return null
            if (payload.substring(1, 4) in DISALLOWED_DESTINATIONS) return null
            return payload.substring(1).substringBefore(':').replace(WHITESPACE, "")
        }
    }
}
