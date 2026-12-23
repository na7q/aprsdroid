package org.aprsdroid.app

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbInterface
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbManager
import android.os.SystemClock
import android.util.Log
import com.felhr.usbserial.UsbSerialDevice
import com.felhr.usbserial.UsbSerialInterface
import java.io.IOException
import java.util.Locale
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import org.aprsdroid.app.settings.R

class DigiRig(private val host: PacketServiceHost, prefs: PrefsWrapper, private val ic7100: Boolean = false) :
    AfskUploader(host, prefs, if (ic7100) "APRSdroid.IC7100" else "APRSdroid.Digirig", requireUsbAudio = ic7100) {

    private val ptt = UsbRadioPtt(host, prefs, ic7100) { signalReady() }
    private val started = AtomicBoolean()

    private fun signalReady() {
        if (audioRunning && ptt.isReady && (!useBluetooth || bluetoothReady) &&
            started.compareAndSet(false, true)) host.postPosterStarted()
    }

    override fun onBluetoothReady() = signalReady()

    override fun start(): Boolean {
        if (!isCallsignAX25Valid()) return false
        super.start()
        ptt.start()
        return false
    }

    override fun withPtt(play: Runnable) =
        ptt.transmit({ audioRunning }, leadMillis = if (ic7100) 100 else 0, play = play::run)

    override fun stop() {
        try {
            super.stop()
        } finally {
            ptt.stop()
        }
    }
}

internal class UsbRadioPtt(private val host: PacketServiceHost, private val prefs: PrefsWrapper,
                           private val ic7100: Boolean = false, private val cm108: Boolean = false,
                           private val onReady: () -> Unit) {
    private val service = host.service
    private val radio = when {
        cm108 -> "CM108/CM119"
        ic7100 -> "IC-7100"
        else -> "DigiRig"
    }
    private val permissionAction = service.packageName + ".UsbRadio.PERM." + UUID.randomUUID()
    private val manager = service.getSystemService(Context.USB_SERVICE) as UsbManager
    private val tailMillis = prefs.getStringInt("ptt.tail", 200)
    private val pendingIntent = PendingIntent.getBroadcast(service, 0,
        Intent(permissionAction).setPackage(service.packageName), PendingIntent.FLAG_MUTABLE)
    private val lock = Any()
    private var needsUnkey = false
    private val remainingIcomPorts = ArrayDeque<UsbDevice>()

    private var worker: Thread? = null
    private var device: UsbDevice? = null
    private var connection: UsbDeviceConnection? = null
    @Volatile private var serial: UsbSerialDevice? = null
    @Volatile private var hid: UsbInterface? = null
    @Volatile private var started = false
    val isReady: Boolean get() = serial != null || hid != null

    private val receiver = object : BroadcastReceiver() {
        @Suppress("DEPRECATION")
        override fun onReceive(context: Context, intent: Intent) {
            val actual = intent.getParcelableExtra<UsbDevice>(UsbManager.EXTRA_DEVICE)
            if (intent.action == UsbManager.ACTION_USB_DEVICE_DETACHED) {
                if (actual != null && device == actual) {
                    log("USB device detached.")
                    context.stopService(Intent("org.aprsdroid.app.SERVICE")
                        .setClassName(context, "org.aprsdroid.app.AprsService"))
                }
                return
            }
            if (!started || worker != null || device != actual) return
            if (!intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)) {
                if (ic7100) {
                    log("USB permission denied for IC-7100 candidate")
                    probeNextIcomPort()
                } else {
                    host.postAbort(service.getString(R.string.p_serial_noperm))
                }
                return
            }
            val selected = actual ?: return
            log("Obtained USB permissions.")
            beginOpen(selected)
        }
    }

    fun start() {
        val filter = IntentFilter(permissionAction).apply { addAction(UsbManager.ACTION_USB_DEVICE_DETACHED) }
        service.registerAppReceiver(receiver, filter)
        started = true
        if (cm108) {
            val candidate = manager.deviceList.values.filter { cm108Interface(it) != null }.singleOrNull()
            if (candidate == null) {
                host.postAbort("Connect exactly one supported CM108/CM119 USB audio adapter")
                return
            }
            device = candidate
            if (manager.hasPermission(candidate)) beginOpen(candidate)
            else manager.requestPermission(candidate, pendingIntent)
            return
        }
        if (ic7100) {
            val devices = manager.deviceList.values.toList()
            val candidates = devices.filter(UsbDevicePreferences::isIcomSerialCandidate)
            if (candidates.isEmpty()) {
                val detected = devices.joinToString { device ->
                    val id = "%04x:%04x".format(Locale.ROOT, device.vendorId, device.productId)
                    val serial = if (UsbSerialDevice.isSupported(device)) "serial driver available"
                        else "no serial driver"
                    "$id ($serial)"
                }
                val message = when {
                    devices.isEmpty() -> "Android detected no USB devices for IC-7100"
                    else -> "No matching IC-7100 USB serial device. Detected: $detected"
                }
                host.postAbort(message)
                return
            }
            remainingIcomPorts.addAll(candidates.sortedBy { it.deviceName })
            log("Found ${candidates.size} IC-7100 serial candidates; probing for CI-V")
            probeNextIcomPort()
            return
        }
        for (candidate in manager.deviceList.values) {
            val id = "%04x:%04x".format(Locale.ROOT, candidate.vendorId, candidate.productId)
            if (UsbSerialDevice.isSupported(candidate)) {
                log("Found USB device $id, requesting permissions.")
                device = candidate
                manager.requestPermission(candidate, pendingIntent)
                return
            }
            log("Unsupported USB device $id.")
        }
        host.postAbort(service.getString(R.string.p_serial_notfound))
    }

    private fun beginOpen(selected: UsbDevice) {
        worker = Thread({ open(selected) }, "APRSdroid USB connection").also { it.start() }
    }

    private fun probeNextIcomPort() {
        if (!started || serial != null) return
        val selected = remainingIcomPorts.removeFirstOrNull()
        device = selected
        if (selected == null) {
            host.postAbort("No IC-7100 port answered the CI-V frequency query at 19200 baud (address 88h)")
            return
        }
        log("Probing IC-7100 serial port ${selected.deviceName}")
        if (manager.hasPermission(selected)) beginOpen(selected)
        else manager.requestPermission(selected, pendingIntent)
    }

    private fun openFailed(selected: UsbDevice, message: String) {
        if (!ic7100) {
            host.postAbort(message)
            return
        }
        log("IC-7100 serial port ${selected.deviceName}: $message")
        host.handler.post {
            if (started && device == selected && serial == null) {
                worker = null
                probeNextIcomPort()
            }
        }
    }

    fun transmit(running: () -> Boolean, leadMillis: Int = 0, play: () -> Unit) {
        val port = synchronized(lock) {
            if (!running()) throw IOException("$radio is not ready")
            val current = connection ?: throw IOException("$radio is not ready")
            try {
                setActivePtt(true)
            } catch (error: Exception) {
                runCatching { setActivePtt(false) }.onFailure(error::addSuppressed)
                throw error
            }
            current
        }
        try {
            if (leadMillis > 0) Thread.sleep(leadMillis.toLong())
            if (!running()) throw IOException("$radio transmission stopped")
            play()
            if (running()) Thread.sleep(maxOf(0, tailMillis).toLong())
        } finally {
            synchronized(lock) {
                if (connection === port) setActivePtt(false)
            }
        }
    }

    fun stop() {
        if (started) {
            started = false
            remainingIcomPorts.clear()
            try {
                service.unregisterReceiver(receiver)
            } catch (unregistered: IllegalArgumentException) {
                Log.d(TAG, "USB receiver already unregistered")
            }
        }
        synchronized(lock) {
            try {
                val iface = hid
                if (iface != null) {
                    try {
                        setActivePtt(false)
                    } catch (error: IOException) {
                        log("$radio PTT release failed: ${error.message}")
                    } finally {
                        hid = null
                        connection?.releaseInterface(iface)
                    }
                }
                val port = serial
                serial = null
                if (port != null) {
                    try {
                        if (!ic7100 || needsUnkey) setPtt(port, false)
                    } catch (error: Exception) {
                        log("$radio PTT release failed: ${error.message}")
                    } finally {
                        if (ic7100) port.syncClose() else port.close()
                        needsUnkey = false
                    }
                }
            } finally {
                connection?.close()
                connection = null
                worker = null
            }
        }
    }

    private fun open(selected: UsbDevice) {
        synchronized(lock) {
            if (!started) return
            val handle = manager.openDevice(selected)
            if (handle == null) {
                openFailed(selected, service.getString(R.string.p_serial_noperm))
                return
            }
            if (cm108) {
                openHid(selected, handle)
                return
            }
            val port = UsbSerialDevice.createUsbSerialDevice(selected, handle)
            if (port == null || !port.syncOpen()) {
                handle.close()
                openFailed(selected, service.getString(R.string.p_serial_unsupported))
                return
            }
            val baud = if (ic7100) 19200 else prefs.getStringInt("baudrate", 115200)
            try {
                port.setBaudRate(baud)
                port.setDataBits(UsbSerialInterface.DATA_BITS_8)
                port.setStopBits(UsbSerialInterface.STOP_BITS_1)
                port.setParity(UsbSerialInterface.PARITY_NONE)
                port.setFlowControl(UsbSerialInterface.FLOW_CONTROL_OFF)
                if (ic7100) {
                    writeCiv(port, 0x03)
                    if (readCiv(port) { it.size == 11 && it[4] == 0x03.toByte() } == null) {
                        throw IOException("No CI-V frequency response")
                    }
                } else port.setRTS(false)
            } catch (error: Exception) {
                try {
                    if (ic7100) port.syncClose() else port.close()
                } finally {
                    handle.close()
                }
                openFailed(selected, error.message ?: "USB serial setup failed")
                return
            }
            connection = handle
            serial = port
            if (ic7100) log("Verified IC-7100 CI-V on ${selected.deviceName} at ${baud}bd")
            if (!ic7100) prefs.set(UsbDevicePreferences.key(selected), prefs.getString("proto", "afsk"))
            log("Opened ${port.javaClass.simpleName} at ${baud}bd")
            onReady()
        }
    }

    private fun openHid(selected: UsbDevice, handle: UsbDeviceConnection) {
        val iface = cm108Interface(selected)
        if (iface == null || !handle.claimInterface(iface, true)) {
            handle.close()
            host.postAbort("Unable to claim $radio HID interface")
            return
        }
        try {
            writeGpio(handle, iface, false)
        } catch (error: IOException) {
            handle.releaseInterface(iface)
            handle.close()
            host.postAbort(error.message ?: "$radio HID setup failed")
            return
        }
        connection = handle
        hid = iface
        log("Opened $radio HID PTT on GPIO 3")
        onReady()
    }

    private fun setActivePtt(on: Boolean) {
        val iface = hid
        if (iface != null) {
            val handle = connection ?: throw IOException("$radio is not ready")
            writeGpio(handle, iface, on)
        } else {
            setPtt(serial ?: throw IOException("$radio is not ready"), on)
        }
    }

    private fun writeGpio(handle: UsbDeviceConnection, iface: UsbInterface, on: Boolean) {
        val report = cm108GpioReport(on)
        // HID SET_REPORT, Output report, no report ID. USB sends the four payload bytes.
        val written = handle.controlTransfer(0x21, 0x09, 0x0200, iface.id, report, report.size, 300)
        if (written != report.size) throw IOException("$radio GPIO PTT write failed")
    }

    private fun setPtt(port: UsbSerialDevice, on: Boolean) {
        if (!ic7100) {
            port.setRTS(on)
            return
        }

        // A failed key command may have reached the radio before its reply was lost.
        if (on) needsUnkey = true
        writeCiv(port, 0x1c, 0, if (on) 1 else 0)
        val response = readCiv(port) {
            it.size == 6 && (it[4] == 0xfb.toByte() || it[4] == 0xfa.toByte())
        } ?: throw IOException("IC-7100 did not acknowledge CI-V PTT")
        if (response[4] == 0xfa.toByte()) throw IOException("IC-7100 rejected CI-V PTT")
        if (!on) needsUnkey = false
    }

    private fun writeCiv(port: UsbSerialDevice, vararg payload: Byte) {
        val command = byteArrayOf(0xfe.toByte(), 0xfe.toByte(), 0x88.toByte(), 0xe0.toByte()) +
            payload + 0xfd.toByte()
        if (port.syncWrite(command, 300) != command.size) throw IOException("IC-7100 CI-V write failed")
    }

    private fun readCiv(port: UsbSerialDevice, matches: (ByteArray) -> Boolean): ByteArray? {
        val header = listOf(0xfe.toByte(), 0xfe.toByte(), 0xe0.toByte(), 0x88.toByte())
        val frame = ArrayDeque<Byte>()
        val buffer = ByteArray(64)
        val deadline = SystemClock.elapsedRealtime() + 700
        while (SystemClock.elapsedRealtime() < deadline) {
            val count = port.syncRead(buffer, 50)
            for (index in 0 until count) {
                if (frame.size == 16) frame.removeFirst()
                frame.addLast(buffer[index])
                if (buffer[index] != 0xfd.toByte()) continue
                // Ignore echoes, broadcasts, and extra FE preamble bytes.
                for (offset in 0..frame.size - 6) {
                    if (header.indices.all { frame[offset + it] == header[it] }) {
                        val response = frame.drop(offset).toByteArray()
                        if (matches(response)) return response
                        break
                    }
                }
                frame.clear()
            }
        }
        return null
    }

    private fun log(message: String) {
        Log.i(TAG, message)
        host.postAddPost(StorageDatabase.Post.TYPE_INFO, R.string.post_info, message)
    }

    private companion object {
        const val TAG = "APRSdroid.Digirig"
    }
}

private fun cm108Interface(device: UsbDevice): UsbInterface? {
    if (device.vendorId != 0x0d8c) return null
    val product = device.productId
    if (product !in 0x0008..0x000f && product !in listOf(0x0012, 0x0013, 0x0139, 0x013a)) return null
    val interfaces = (0 until device.interfaceCount).map(device::getInterface)
    if (interfaces.none { it.interfaceClass == UsbConstants.USB_CLASS_AUDIO }) return null
    return interfaces.singleOrNull { it.interfaceClass == UsbConstants.USB_CLASS_HID }
}

internal fun cm108GpioReport(on: Boolean): ByteArray =
    byteArrayOf(0, if (on) 0x04 else 0, 0x04, 0)
