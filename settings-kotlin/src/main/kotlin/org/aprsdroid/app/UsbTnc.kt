package org.aprsdroid.app

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbManager
import com.felhr.usbserial.SerialInputStream
import com.felhr.usbserial.SerialOutputStream
import com.felhr.usbserial.UsbSerialDevice
import com.felhr.usbserial.UsbSerialInterface
import java.util.UUID
import net.ab0oo.aprs.parser.APRSPacket
import org.aprsdroid.app.settings.R

class UsbTnc(private val host: PacketServiceHost, private val prefs: PrefsWrapper) : PacketBackend {
    private val service = host.service
    private val manager = service.getSystemService(Context.USB_SERVICE) as UsbManager
    private val permissionAction = service.packageName + ".UsbTnc.PERM." + UUID.randomUUID()
    private val permission = PendingIntent.getBroadcast(service, 0,
        Intent(permissionAction).setPackage(service.packageName), PendingIntent.FLAG_MUTABLE)
    @Volatile private var running = false
    @Volatile private var session: Session? = null
    private var device: UsbDevice? = null
    private var worker: Thread? = null

    private val receiver = object : BroadcastReceiver() {
        @Suppress("DEPRECATION")
        override fun onReceive(context: Context, intent: Intent) {
            val selected = intent.getParcelableExtra<UsbDevice>(UsbManager.EXTRA_DEVICE) ?: return
            if (!running || device != selected) return
            if (intent.action == UsbManager.ACTION_USB_DEVICE_DETACHED) {
                host.postAddPost(StorageDatabase.Post.TYPE_INFO, R.string.post_info, "USB device detached.")
                context.stopService(Intent("org.aprsdroid.app.SERVICE")
                    .setClassName(context, "org.aprsdroid.app.AprsService"))
            } else if (worker == null && intent.action == permissionAction) {
                if (!intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)) {
                    host.postAbort(service.getString(R.string.p_serial_noperm))
                    return
                }
                val next = Thread({ receive(selected) }, "APRSdroid USB connection")
                worker = next
                next.start()
            }
        }
    }

    override fun start(): Boolean {
        if (running) return false
        service.registerAppReceiver(receiver, IntentFilter(permissionAction).apply {
            addAction(UsbManager.ACTION_USB_DEVICE_DETACHED)
        })
        running = true
        val supported = manager.deviceList.values.firstOrNull { UsbSerialDevice.isSupported(it) }
        device = supported
        if (supported == null) host.postAbort(service.getString(R.string.p_serial_notfound))
        else manager.requestPermission(supported, permission)
        return false
    }

    override fun update(packet: APRSPacket): String {
        val protocol = session?.protocol ?: return "USB disconnected"
        protocol.writePacket(packet)
        return "USB OK"
    }

    override fun stop() {
        if (running) service.unregisterReceiver(receiver)
        running = false
        worker?.interrupt()
        disconnect()
        worker = null
    }

    private fun receive(device: UsbDevice) {
        try {
            val connection = manager.openDevice(device)
            if (connection == null) {
                if (running) host.postAbort(service.getString(R.string.p_serial_noperm))
                return
            }
            val port = UsbSerialDevice.createUsbSerialDevice(device, connection)
            if (port == null || !port.syncOpen()) {
                connection.close()
                if (running) host.postAbort(service.getString(R.string.p_serial_unsupported))
                return
            }
            val active = Session(connection, port)
            synchronized(this) {
                if (!running) {
                    active.close()
                    return
                }
                session = active
            }
            val baud = prefs.getStringInt("baudrate", 115200)
            port.setBaudRate(baud)
            port.setDataBits(UsbSerialInterface.DATA_BITS_8)
            port.setStopBits(UsbSerialInterface.STOP_BITS_1)
            port.setParity(UsbSerialInterface.PARITY_NONE)
            port.setFlowControl(UsbSerialInterface.FLOW_CONTROL_OFF)
            val protocol = host.createProtocol(SerialInputStream(port), SerialOutputStream(port))
            synchronized(this) {
                if (!running || session !== active) {
                    protocol.stop()
                    return
                }
                active.protocol = protocol
            }
            prefs.set(UsbDevicePreferences.key(device), prefs.getString("proto", "kiss"))
            host.postAddPost(StorageDatabase.Post.TYPE_INFO, R.string.post_info,
                "Opened ${port.javaClass.simpleName} at ${baud}bd")
            host.postPosterStarted()
            while (running) {
                val line = protocol.readPacket() ?: break
                host.postSubmit(line)
            }
        } catch (error: Exception) {
            if (running) host.postAbort(error.message ?: error.toString())
        } finally {
            disconnect()
        }
    }

    private fun disconnect() {
        val old = synchronized(this) { session.also { session = null } }
        old?.close()
    }

    private class Session(private val connection: UsbDeviceConnection,
                          private val port: UsbSerialInterface) {
        @Volatile var protocol: TncProto? = null

        fun close() {
            runCatching { port.close() }
            runCatching { connection.close() }
            runCatching { protocol?.stop() }
        }
    }
}
