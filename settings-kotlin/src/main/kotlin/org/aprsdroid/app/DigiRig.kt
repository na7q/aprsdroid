package org.aprsdroid.app

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbManager
import android.util.Log
import com.felhr.usbserial.UsbSerialDevice
import com.felhr.usbserial.UsbSerialInterface
import java.io.IOException
import java.util.Locale
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import org.aprsdroid.app.settings.R

class DigiRig(private val host: PacketServiceHost, prefs: PrefsWrapper) :
    AfskUploader(host, prefs, "APRSdroid.Digirig") {

    private val ptt = DigiRigPtt(host, prefs) { signalReady() }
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

    override fun withPtt(play: Runnable) = ptt.transmit({ audioRunning }, play = play::run)

    override fun stop() {
        try {
            super.stop()
        } finally {
            ptt.stop()
        }
    }
}

internal class DigiRigPtt(private val host: PacketServiceHost, private val prefs: PrefsWrapper,
                          private val onReady: () -> Unit) {
    private val service = host.service
    private val permissionAction = service.packageName + ".DigiRig.PERM." + UUID.randomUUID()
    private val manager = service.getSystemService(Context.USB_SERVICE) as UsbManager
    private val tailMillis = prefs.getStringInt("ptt.tail", 200)
    private val pendingIntent = PendingIntent.getBroadcast(service, 0,
        Intent(permissionAction).setPackage(service.packageName), PendingIntent.FLAG_MUTABLE)
    private val lock = Any()

    private var worker: Thread? = null
    private var device: UsbDevice? = null
    private var connection: UsbDeviceConnection? = null
    @Volatile private var serial: UsbSerialInterface? = null
    @Volatile private var started = false
    val isReady: Boolean get() = serial != null

    private val receiver = object : BroadcastReceiver() {
        @Suppress("DEPRECATION")
        override fun onReceive(context: Context, intent: Intent) {
            val actual = intent.getParcelableExtra<UsbDevice>(UsbManager.EXTRA_DEVICE)
            if (intent.action == UsbManager.ACTION_USB_DEVICE_DETACHED) {
                if (device == actual) {
                    log("USB device detached.")
                    context.stopService(Intent("org.aprsdroid.app.SERVICE")
                        .setClassName(context, "org.aprsdroid.app.AprsService"))
                }
                return
            }
            if (!started || worker != null || device != actual) return
            if (!intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)) {
                host.postAbort(service.getString(R.string.p_serial_noperm))
                return
            }
            val selected = actual ?: return
            log("Obtained USB permissions.")
            val opener = Thread({ open(selected) }, "APRSdroid USB connection")
            worker = opener
            opener.start()
        }
    }

    fun start() {
        val filter = IntentFilter(permissionAction).apply { addAction(UsbManager.ACTION_USB_DEVICE_DETACHED) }
        service.registerAppReceiver(receiver, filter)
        started = true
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

    fun transmit(running: () -> Boolean, leadMillis: Int = 0, play: () -> Unit) {
        val port: UsbSerialInterface = synchronized(lock) {
            if (!running()) throw IOException("DigiRig is not ready")
            val current = serial ?: throw IOException("DigiRig is not ready")
            try {
                current.setRTS(true)
            } catch (error: Exception) {
                current.setRTS(false)
                throw error
            }
            current
        }
        try {
            if (leadMillis > 0) Thread.sleep(leadMillis.toLong())
            if (!running()) throw IOException("DigiRig transmission stopped")
            play()
            if (running()) Thread.sleep(maxOf(0, tailMillis).toLong())
        } finally {
            synchronized(lock) {
                if (serial === port) port.setRTS(false)
            }
        }
    }

    fun stop() {
        if (started) {
            started = false
            try {
                service.unregisterReceiver(receiver)
            } catch (unregistered: IllegalArgumentException) {
                Log.d(TAG, "USB receiver already unregistered")
            }
        }
        synchronized(lock) {
            try {
                val port = serial
                serial = null
                if (port != null) {
                    try {
                        port.setRTS(false)
                    } finally {
                        port.close()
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
                host.postAbort(service.getString(R.string.p_serial_noperm))
                return
            }
            val port = UsbSerialDevice.createUsbSerialDevice(selected, handle)
            if (port == null || !port.syncOpen()) {
                handle.close()
                host.postAbort(service.getString(R.string.p_serial_unsupported))
                return
            }
            connection = handle
            val baud = prefs.getStringInt("baudrate", 115200)
            port.setBaudRate(baud)
            port.setDataBits(UsbSerialInterface.DATA_BITS_8)
            port.setStopBits(UsbSerialInterface.STOP_BITS_1)
            port.setParity(UsbSerialInterface.PARITY_NONE)
            port.setFlowControl(UsbSerialInterface.FLOW_CONTROL_OFF)
            port.setRTS(false)
            serial = port
            prefs.set(UsbDevicePreferences.key(selected), prefs.getString("proto", "afsk"))
            log("Opened ${port.javaClass.simpleName} at ${baud}bd")
            onReady()
        }
    }

    private fun log(message: String) {
        Log.i(TAG, message)
        host.postAddPost(StorageDatabase.Post.TYPE_INFO, R.string.post_info, message)
    }

    private companion object {
        const val TAG = "APRSdroid.Digirig"
    }
}
