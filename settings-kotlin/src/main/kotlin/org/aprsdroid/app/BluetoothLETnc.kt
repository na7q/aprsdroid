package org.aprsdroid.app

import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.os.Build
import android.util.Log
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.util.ArrayDeque
import java.util.UUID
import java.util.concurrent.LinkedBlockingQueue
import net.ab0oo.aprs.parser.APRSPacket
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class BluetoothLETnc(private val host: PacketServiceHost, private val prefs: PrefsWrapper) : PacketBackend {
    private val service = host.service
    private val address = prefs.getString(BleDevicePicker.ADDRESS_KEY, null)
    private val reconnectDelay = prefs.getStringInt("bt.reconnect", 30) * 1000L
    @Volatile private var session: Session? = null
    @Volatile private var running = false
    private var retry: Runnable? = null
    private var initialRetries = 1
    private var started = false

    @Synchronized
    override fun start(): Boolean {
        if (running) return false
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return abort(R.string.bt_error_unsupported)
        val adapter = BluetoothAdapter.getDefaultAdapter() ?: return abort(R.string.bt_error_unsupported)
        if (!adapter.isEnabled) return abort(R.string.bt_error_disabled)
        val mac = address ?: return abort(R.string.bt_error_no_tnc)
        try {
            running = true
            initialRetries = 1
            started = false
            connect(adapter.getRemoteDevice(mac))
        } catch (error: Exception) {
            running = false
            host.postAbort(error.message ?: error.toString())
        }
        return false
    }

    private fun abort(id: Int): Boolean {
        host.postAbort(service.getString(id))
        return false
    }

    private fun connect(device: BluetoothDevice) {
        val next = Session(device)
        session = next
        info(R.string.ble_connecting, address)
        next.gatt = device.connectGatt(service.applicationContext, false, next.callback, BluetoothDevice.TRANSPORT_LE)
        if (next.gatt == null) failed(next, false)
    }

    private fun info(id: Int, vararg args: Any?) =
        host.postAddPost(StorageDatabase.Post.TYPE_INFO, R.string.post_info, service.getString(id, *args))

    @Synchronized
    private fun failed(previous: Session, allowRetry: Boolean) {
        if (!running || session !== previous) return
        session = null
        previous.close()
        if (!allowRetry || (!started && initialRetries == 0)) {
            host.postAbort(service.getString(R.string.bt_error_connect, previous.device.name ?: address))
            return
        }
        if (started) {
            host.postLinkOff(R.string.p_link_bt)
            info(R.string.bt_reconnecting, reconnectDelay / 1000L)
        } else {
            initialRetries--
        }
        val attempt = Runnable {
            synchronized(this) {
                if (running && session == null) {
                    try {
                        connect(previous.device)
                    } catch (error: Exception) {
                        host.postAbort(error.message ?: error.toString())
                    }
                }
            }
        }
        retry = attempt
        host.handler.postDelayed(attempt, if (started) reconnectDelay else INITIAL_RETRY_DELAY_MS)
    }

    override fun update(packet: APRSPacket): String {
        val current = session ?: return "BLE disconnected"
        val protocol = current.protocol ?: return "BLE disconnected"
        return try {
            protocol.writePacket(packet)
            "BLE OK"
        } catch (error: Exception) {
            Log.w(TAG, "BLE write failed", error)
            failed(current, true)
            "BLE disconnected"
        }
    }

    @Synchronized
    override fun stop() {
        running = false
        retry?.let { host.handler.removeCallbacks(it) }
        retry = null
        val current = session
        session = null
        if (prefs.getBoolean("freq_control", false) && prefs.getBackendName().contains("Bluetooth")) {
            runCatching { current?.protocol?.writeReturn() }
        }
        current?.close()
    }

    private inner class Session(val device: BluetoothDevice) {
        @Volatile var gatt: BluetoothGatt? = null
        @Volatile var protocol: TncProto? = null
        private var transmitter: BluetoothGattCharacteristic? = null
        private var receiver: BluetoothGattCharacteristic? = null
        private var mtu = DEFAULT_WRITE_SIZE
        private var writeType = BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
        @Volatile private var phase = R.string.ble_phase_connect
        private val input = BleInput()
        private val output = BleOutput { bytes -> writeChunk(bytes) }
        private var worker: Thread? = null
        private fun active() = running && session === this

        val callback = object : BluetoothGattCallback() {
            override fun onConnectionStateChange(link: BluetoothGatt, status: Int, newState: Int) {
                if (!active()) return
                if (newState == BluetoothProfile.STATE_CONNECTED) {
                    gatt = link
                    phase = R.string.ble_phase_discovery
                    if (!link.discoverServices()) {
                        info(R.string.ble_setup_failed, service.getString(phase))
                        failed(this@Session, true)
                    }
                } else if (newState == BluetoothProfile.STATE_DISCONNECTED) {
                    if (status == BluetoothGatt.GATT_INSUFFICIENT_AUTHORIZATION &&
                        device.bondState == BluetoothDevice.BOND_NONE) {
                        host.postAbort(service.getString(R.string.bt_error_no_tnc))
                    } else {
                        if (status != BluetoothGatt.GATT_SUCCESS) {
                            info(R.string.ble_disconnect_phase, service.getString(phase), status)
                        }
                        failed(this@Session, true)
                    }
                }
            }

            override fun onServicesDiscovered(link: BluetoothGatt, status: Int) {
                if (!active()) return
                val profile = if (status == BluetoothGatt.GATT_SUCCESS) link.getService(BleKissProfile.SERVICE) else null
                val tx = profile?.getCharacteristic(BleKissProfile.TX)
                val rx = profile?.getCharacteristic(BleKissProfile.RX)
                val descriptor = rx?.getDescriptor(CCCD)
                if (tx == null || rx == null || descriptor == null) {
                    info(R.string.ble_kiss_profile_missing)
                    failed(this@Session, false)
                    return
                }
                writeType = when {
                    tx.properties and BluetoothGattCharacteristic.PROPERTY_WRITE != 0 ->
                        BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
                    tx.properties and BluetoothGattCharacteristic.PROPERTY_WRITE_NO_RESPONSE != 0 ->
                        BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE
                    else -> {
                        info(R.string.ble_kiss_profile_missing)
                        failed(this@Session, false)
                        return
                    }
                }
                phase = R.string.ble_phase_subscription
                val enabled = when {
                    rx.properties and BluetoothGattCharacteristic.PROPERTY_NOTIFY != 0 ->
                        BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
                    rx.properties and BluetoothGattCharacteristic.PROPERTY_INDICATE != 0 ->
                        BluetoothGattDescriptor.ENABLE_INDICATION_VALUE
                    else -> null
                }
                if (enabled == null || !link.setCharacteristicNotification(rx, true)) {
                    info(R.string.ble_setup_failed, service.getString(phase))
                    failed(this@Session, false)
                    return
                }
                transmitter = tx
                receiver = rx
                val queued = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    link.writeDescriptor(descriptor, enabled) == BluetoothStatusCodes.SUCCESS
                } else {
                    descriptor.value = enabled
                    link.writeDescriptor(descriptor)
                }
                if (!queued) {
                    info(R.string.ble_setup_failed, service.getString(phase))
                    failed(this@Session, false)
                }
            }

            override fun onDescriptorWrite(link: BluetoothGatt, descriptor: BluetoothGattDescriptor, status: Int) {
                if (!active() || descriptor.uuid != CCCD || descriptor.characteristic.uuid != BleKissProfile.RX) return
                if (status != BluetoothGatt.GATT_SUCCESS) {
                    info(R.string.ble_subscription_failed, status)
                    failed(this@Session, false)
                    return
                }
                phase = R.string.ble_phase_mtu
                if (!link.requestMtu(REQUESTED_MTU)) ready()
            }

            override fun onMtuChanged(link: BluetoothGatt, size: Int, status: Int) {
                if (!active()) return
                if (status == BluetoothGatt.GATT_SUCCESS) mtu = (size - 3).coerceIn(DEFAULT_WRITE_SIZE, 512)
                if (phase == R.string.ble_phase_mtu && receiver != null) ready()
            }

            override fun onCharacteristicChanged(link: BluetoothGatt, characteristic: BluetoothGattCharacteristic) {
                if (active() && characteristic.uuid == BleKissProfile.RX) characteristic.value?.let { input.append(it) }
            }

            override fun onCharacteristicChanged(link: BluetoothGatt, characteristic: BluetoothGattCharacteristic,
                                                 value: ByteArray) {
                if (active() && characteristic.uuid == BleKissProfile.RX) input.append(value)
            }

            override fun onCharacteristicWrite(link: BluetoothGatt, characteristic: BluetoothGattCharacteristic,
                                               status: Int) {
                if (!active() || characteristic.uuid != BleKissProfile.TX) return
                try {
                    if (status != BluetoothGatt.GATT_SUCCESS) throw IOException("BLE write status $status")
                    output.acknowledge()
                } catch (error: IOException) {
                    Log.w(TAG, "BLE write failed", error)
                    failed(this@Session, true)
                }
            }
        }

        @Synchronized
        private fun ready() {
            if (!active() || worker != null) return
            output.chunkSize = mtu
            phase = R.string.ble_phase_data
            val next = Thread({ receive() }, "APRSdroid BLE connection")
            worker = next
            next.start()
        }

        private fun receive() {
            try {
                val adapter = host.createProtocol(input, output)
                if (!active()) {
                    adapter.stop()
                    return
                }
                protocol = adapter
                synchronized(this@BluetoothLETnc) {
                    if (!active()) return
                    info(R.string.bt_connected)
                    if (!started) {
                        started = true
                        host.postPosterStarted()
                    } else host.postLinkOn(R.string.p_link_bt)
                }
                while (active()) {
                    val line = adapter.readPacket() ?: throw IOException("BLE stream ended")
                    host.postSubmit(line)
                }
            } catch (error: Exception) {
                if (active()) {
                    Log.w(TAG, "BLE receive failed", error)
                    failed(this, true)
                }
            }
        }

        private fun writeChunk(bytes: ByteArray) {
            val link = gatt ?: throw IOException("BLE disconnected")
            val tx = transmitter ?: throw IOException("BLE TX characteristic unavailable")
            val queued = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                link.writeCharacteristic(tx, bytes, writeType) ==
                    BluetoothStatusCodes.SUCCESS
            } else {
                tx.writeType = writeType
                tx.value = bytes
                link.writeCharacteristic(tx)
            }
            if (!queued) throw IOException("BLE characteristic write was rejected")
        }

        fun close() {
            input.close()
            worker?.interrupt()
            runCatching { protocol?.stop() }
            val link = gatt
            gatt = null
            runCatching { link?.disconnect() }
            runCatching { link?.close() }
        }
    }

    private class BleInput : InputStream() {
        private val bytes = LinkedBlockingQueue<Int>()
        @Volatile private var closed = false

        fun append(data: ByteArray) {
            if (!closed) for (byte in data) bytes.offer(byte.toInt() and 0xff)
        }

        override fun read(): Int {
            if (closed) return -1
            return try {
                bytes.take()
            } catch (error: InterruptedException) {
                Thread.currentThread().interrupt()
                -1
            }
        }

        override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
            if (offset < 0 || length < 0 || length > buffer.size - offset) throw IndexOutOfBoundsException()
            if (length == 0) return 0
            val first = read()
            if (first < 0) return -1
            buffer[offset] = first.toByte()
            var size = 1
            while (size < length) {
                val next = bytes.poll() ?: break
                if (next < 0) break
                buffer[offset + size++] = next.toByte()
            }
            return size
        }

        override fun close() {
            closed = true
            bytes.clear()
            bytes.offer(-1)
        }
    }

    private class BleOutput(private val send: (ByteArray) -> Unit) : OutputStream() {
        private val buffer = ByteArrayOutputStream()
        private val queued = ArrayDeque<ByteArray>()
        private var pending = false
        var chunkSize = 20

        @Synchronized
        override fun write(value: Int) {
            buffer.write(value)
        }

        @Synchronized
        override fun write(bytes: ByteArray, offset: Int, length: Int) {
            buffer.write(bytes, offset, length)
        }

        @Synchronized
        override fun flush() {
            val snapshot = buffer.toByteArray()
            buffer.reset()
            for (offset in snapshot.indices step chunkSize) {
                queued.add(snapshot.copyOfRange(offset, minOf(offset + chunkSize, snapshot.size)))
            }
            if (!pending) sendNext()
        }

        @Synchronized
        fun acknowledge() {
            pending = false
            sendNext()
        }

        private fun sendNext() {
            val next = queued.poll() ?: return
            pending = true
            try {
                send(next)
            } catch (error: Exception) {
                pending = false
                throw error
            }
        }
    }

    private companion object {
        const val TAG = "APRSdroid.BluetoothLE"
        const val DEFAULT_WRITE_SIZE = 20
        const val REQUESTED_MTU = 185
        const val INITIAL_RETRY_DELAY_MS = 1500L
        val CCCD: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
    }
}

internal object BleKissProfile {
    val SERVICE: UUID = UUID.fromString("00000001-ba2a-46c9-ae49-01b0961f68bb")
    val TX: UUID = UUID.fromString("00000002-ba2a-46c9-ae49-01b0961f68bb")
    val RX: UUID = UUID.fromString("00000003-ba2a-46c9-ae49-01b0961f68bb")
}
