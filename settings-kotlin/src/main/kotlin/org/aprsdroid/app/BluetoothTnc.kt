package org.aprsdroid.app

import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothServerSocket
import android.bluetooth.BluetoothSocket
import android.util.Log
import java.io.IOException
import java.util.UUID
import net.ab0oo.aprs.parser.APRSPacket
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class BluetoothTnc(private val host: PacketServiceHost, private val prefs: PrefsWrapper) : PacketBackend {
    private val service = host.service
    private val client = prefs.getBoolean("bt.client", true)
    private val address = prefs.getString("bt.mac", null)
    private val channel = prefs.getStringInt("bt.channel", -1)
    private val reconnect = prefs.getStringInt("bt.reconnect", 30)
    @Volatile private var connection: Connection? = null

    @Synchronized
    override fun start(): Boolean {
        if (connection != null) return false
        try {
            val manager = BluetoothAdapter.getDefaultAdapter()
            val remote = when {
                manager == null -> return abort(R.string.bt_error_unsupported)
                !manager.isEnabled -> return abort(R.string.bt_error_disabled)
                client && address == null -> return abort(R.string.bt_error_no_tnc)
                client -> manager.getRemoteDevice(address)
                else -> null
            }
            val next = Connection(manager, remote)
            connection = next
            next.start()
        } catch (error: Exception) {
            host.postAbort(error.message ?: error.toString())
        }
        return false
    }

    private fun abort(message: Int): Boolean {
        host.postAbort(service.getString(message))
        return false
    }

    override fun update(packet: APRSPacket): String = connection?.transmit(packet) ?: "Bluetooth disconnected"

    @Synchronized
    override fun stop() {
        val old = connection ?: return
        connection = null
        old.running = false
        old.disconnect(true)
        old.interrupt()
    }

    private fun info(id: Int, vararg args: Any?) =
        host.postAddPost(StorageDatabase.Post.TYPE_INFO, R.string.post_info, service.getString(id, *args))

    private inner class Connection(private val adapter: BluetoothAdapter, private val device: BluetoothDevice?) :
        Thread("APRSdroid Bluetooth connection") {
        @Volatile var running = true
        private var listener: BluetoothServerSocket? = null
        private var socket: BluetoothSocket? = null
        @Volatile private var protocol: TncProto? = null

        private fun connect(): TncProto? {
            val opened = if (device == null) {
                info(R.string.bt_awaiting)
                val server = adapter.listenUsingRfcommWithServiceRecord("SPP", SPP)
                synchronized(this) {
                    if (!running) {
                        server.close()
                        return null
                    }
                    listener = server
                }
                try {
                    server.accept().also { accepted ->
                        val remote = accepted.remoteDevice
                        info(R.string.bt_client_connected, remote.name ?: remote.address)
                    }
                } finally {
                    runCatching { server.close() }
                    synchronized(this) { if (listener === server) listener = null }
                }
            } else if (channel == -1) {
                info(R.string.bt_connecting_to_spp, address)
                device.createRfcommSocketToServiceRecord(SPP)
            } else {
                info(R.string.bt_connecting_to_channel, address, channel)
                device.javaClass.getMethod("createRfcommSocket", Int::class.javaPrimitiveType)
                    .invoke(device, channel) as BluetoothSocket
            }
            synchronized(this) {
                if (!running) {
                    opened.close()
                    return null
                }
                socket = opened
            }
            if (device != null) opened.connect()
            info(R.string.bt_connected)
            val active = host.createProtocol(opened.inputStream, opened.outputStream)
            synchronized(this) {
                if (!running || socket !== opened) {
                    active.stop()
                    return null
                }
                protocol = active
            }
            return active
        }

        override fun run() {
            var connectedOnce = false
            try {
                while (running) {
                    try {
                        val current = connect() ?: return
                        if (connectedOnce) host.postLinkOn(R.string.p_link_bt)
                        else {
                            connectedOnce = true
                            host.postPosterStarted()
                        }
                        while (running) {
                            val line = current.readPacket() ?: throw IOException("Bluetooth stream ended")
                            host.postSubmit(line)
                        }
                    } catch (error: Exception) {
                        if (!running) return
                        if (!connectedOnce) {
                            host.postAbort(if (error is IllegalArgumentException) error.message ?: error.toString()
                                else service.getString(R.string.bt_error_connect, device?.name ?: address))
                            return
                        }
                        host.postLinkOff(R.string.p_link_bt)
                        host.postAddPost(StorageDatabase.Post.TYPE_INFO, R.string.post_error, error.toString())
                        disconnect(true)
                        info(R.string.bt_reconnecting, reconnect)
                        sleep(reconnect * 1000L)
                    }
                }
            } catch (interrupted: InterruptedException) {
                interrupt()
            } finally {
                disconnect(true)
            }
        }

        fun transmit(packet: APRSPacket): String {
            val active = protocol ?: return "Bluetooth disconnected"
            return try {
                active.writePacket(packet)
                "Bluetooth OK"
            } catch (error: Exception) {
                Log.d(TAG, "Bluetooth write failed", error)
                disconnect(false)
                "Bluetooth disconnected"
            }
        }

        fun disconnect(returnFrequency: Boolean) {
            val state = synchronized(this) {
                Triple(listener, socket, protocol).also {
                    listener = null
                    socket = null
                    protocol = null
                }
            }
            runCatching { state.first?.close() }
            if (returnFrequency && prefs.getBoolean("freq_control", false) &&
                prefs.getBackendName().contains("Bluetooth SPP")) runCatching { state.third?.writeReturn() }
            runCatching { state.second?.close() }
            runCatching { state.third?.stop() }
        }
    }

    private companion object {
        const val TAG = "APRSdroid.Bluetooth"
        val SPP: UUID = UUID.fromString("00001101-0000-1000-8000-00805F9B34FB")
    }
}
