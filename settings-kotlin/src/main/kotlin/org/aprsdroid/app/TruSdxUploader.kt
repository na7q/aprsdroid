package org.aprsdroid.app

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.SystemClock
import android.util.Log
import com.felhr.usbserial.CH34xSerialDevice
import com.felhr.usbserial.UsbSerialDevice
import com.felhr.usbserial.UsbSerialInterface
import java.io.IOException
import java.util.UUID
import java.util.concurrent.atomic.AtomicReference
import net.ab0oo.aprs.parser.APRSPacket
import net.ab0oo.aprs.parser.Parser
import org.aprsdroid.app.settings.R

internal class TruSdxUploader(
    private val host: PacketServiceHost,
    private val openModem: () -> VoxPacketModem
) : PacketBackend {
    private val service = host.service
    private val manager = service.getSystemService(Context.USB_SERVICE) as UsbManager
    private val permissionAction = service.packageName + ".TruSdx.PERM." + UUID.randomUUID()
    private val permission = PendingIntent.getBroadcast(service, 0,
        Intent(permissionAction).setPackage(service.packageName), PendingIntent.FLAG_MUTABLE)
    private val rxAudio = RxAudioInput.create(host.prefs)
    private val pending = AtomicReference<PendingPacketSend?>()
    @Volatile private var running = false
    @Volatile private var ready = false
    private var device: UsbDevice? = null
    private var worker: Thread? = null

    private val receiver = object : BroadcastReceiver() {
        @Suppress("DEPRECATION")
        override fun onReceive(context: Context, intent: Intent) {
            val actual = intent.getParcelableExtra<UsbDevice>(UsbManager.EXTRA_DEVICE) ?: return
            if (!running || actual != device) return
            when (intent.action) {
                UsbManager.ACTION_USB_DEVICE_DETACHED -> {
                    stop()
                    host.postAbort("truSDX USB disconnected")
                }
                permissionAction -> {
                    if (intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)) begin(actual)
                    else host.postAbort(service.getString(R.string.p_serial_noperm))
                }
            }
        }
    }

    @Synchronized
    override fun start(): Boolean {
        if (running || worker != null) return false
        val supported = manager.deviceList.values.filter { UsbSerialDevice.isSupported(it) }
        val selected = supported.filter { it.vendorId == 0x1a86 }.singleOrNull() ?: supported.singleOrNull()
        if (selected == null) {
            host.postAbort(if (supported.isEmpty()) service.getString(R.string.p_serial_notfound)
                else "Connect only one USB serial radio for truSDX")
            return false
        }
        device = selected
        val filter = IntentFilter(permissionAction).apply { addAction(UsbManager.ACTION_USB_DEVICE_DETACHED) }
        if (Build.VERSION.SDK_INT >= 33) service.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        else service.registerReceiver(receiver, filter)
        running = true
        rxAudio.start()
        if (manager.hasPermission(selected)) begin(selected)
        else manager.requestPermission(selected, permission)
        return false
    }

    @Synchronized
    private fun begin(selected: UsbDevice) {
        if (!running || worker != null) return
        worker = Thread({ runRadio(selected) }, "APRSdroid truSDX USB").also { it.start() }
    }

    @Synchronized
    override fun stop() {
        if (!running) return
        running = false
        rxAudio.close()
        ready = false
        pending.getAndSet(null)?.complete("truSDX canceled")
        service.unregisterReceiver(receiver)
        // Let the serial worker send RX and close the port in order.
    }

    override fun update(packet: APRSPacket): String = send(packet).status

    @Synchronized
    override fun send(packet: APRSPacket): PacketSendResult {
        if (!running) return PacketSendResult("truSDX stopped")
        if (!ready) return PacketSendResult("truSDX waiting for USB audio")
        val transmission = PendingPacketSend(packet.toAX25Frame())
        return if (pending.compareAndSet(null, transmission)) PacketSendResult("truSDX queued", transmission)
        else PacketSendResult("truSDX busy")
    }

    private fun runRadio(selected: UsbDevice) {
        try {
            val connection = manager.openDevice(selected) ?: throw IOException(service.getString(R.string.p_serial_noperm))
            try {
                val port = UsbSerialDevice.createUsbSerialDevice(selected, connection)
                    ?: throw IOException(service.getString(R.string.p_serial_unsupported))
                if (!port.syncOpen()) throw IOException(service.getString(R.string.p_serial_unsupported))
                try {
                    port.setBaudRate(TruSdxAudio.BAUD)
                    port.setDataBits(UsbSerialInterface.DATA_BITS_8)
                    port.setStopBits(UsbSerialInterface.STOP_BITS_1)
                    port.setParity(UsbSerialInterface.PARITY_NONE)
                    port.setFlowControl(UsbSerialInterface.FLOW_CONTROL_OFF)
                    port.setDTR(true)
                    port.setRTS(false)
                    if (port is CH34xSerialDevice &&
                        connection.controlTransfer(0x40, 0x9a, 0x2518, 0x00c3, null, 0, 1000) < 0
                    ) throw IOException("Could not configure CH340 for 8N1")
                    Log.i(TAG, "Using truSDX USB at 115200 baud, 8N1")
                    val receivePacketSize = (0 until selected.interfaceCount)
                        .asSequence()
                        .map { selected.getInterface(it) }
                        .flatMap { usbInterface ->
                            (0 until usbInterface.endpointCount).asSequence().map { usbInterface.getEndpoint(it) }
                        }
                        .firstOrNull { it.type == UsbConstants.USB_ENDPOINT_XFER_BULK &&
                            it.direction == UsbConstants.USB_DIR_IN }
                        ?.maxPacketSize ?: throw IOException("No USB serial receive endpoint")
                    val modem = openModem()
                    try {
                        Session(port, receivePacketSize, modem).run()
                    } finally {
                        modem.close()
                    }
                } finally {
                    port.syncClose()
                }
            } finally {
                connection.close()
            }
        } catch (error: LinkageError) {
            report(error)
        } catch (error: Exception) {
            report(error)
        } finally {
            synchronized(this) {
                ready = false
                rxAudio.close()
                pending.getAndSet(null)?.complete("truSDX canceled")
                worker = null
            }
        }
    }

    private fun report(error: Throwable) {
        if (!running) return
        Log.w(TAG, "truSDX USB session failed", error)
        host.postAbort("truSDX: ${error.message}")
    }

    private inner class Session(
        private val port: UsbSerialDevice,
        receivePacketSize: Int,
        private val modem: VoxPacketModem
    ) : TruSdxAudio.Receiver {
        private val audio = TruSdxAudio()
        // A full USB packet may not end a larger bulk read. Request one packet so a
        // continuous audio stream can complete reads before the timeout.
        private val buffer = ByteArray(receivePacketSize)
        private var identified = false
        private var enabled = false
        private var transmitting = false
        private var transmitError = false
        private var lastAudio = 0L
        private var receivedSamples = 0
        private var keyed = false
        private var streamCommand = "UA2"
        private var serialBytes = 0
        private var lastReply = ""

        fun run() {
            try {
                // Opening the CH340 can reset the radio. Wait for it before asking for identity.
                SystemClock.sleep(3000)
                if (!running) return
                command(";ID;")
                if (!await(1800) { identified }) {
                    if (!running) return
                    command(";ID;")
                    if (!await(1800) { identified } && running) throw IOException("No truSDX CAT response at 115200 baud")
                }
                if (!running) return
                // FT8CN selects VFO A and USB sideband before enabling audio over CAT.
                command("FR0;")
                command("MD2;")
                val setupResult = collectReplies()
                if (!running) return
                enabled = true
                resumeAudio(setupResult)
                synchronized(this@TruSdxUploader) {
                    if (!running) return
                    ready = true
                    host.postPosterStarted()
                }
                while (running) {
                    val packet = pending.getAndSet(null)
                    if (packet == null) {
                        read()
                        if (SystemClock.elapsedRealtime() - lastAudio > 3000) resumeAudio()
                    } else {
                        var status = "truSDX canceled"
                        try {
                            if (running && SystemClock.elapsedRealtime() - lastAudio > 1000) resumeAudio()
                            if (running) {
                                transmit(packet.frame)
                                if (running) status = "truSDX audio sent"
                                if (running) resumeAudio()
                            }
                        } catch (error: Exception) {
                            if (running && status == "truSDX canceled") status = "truSDX failed"
                            throw error
                        } finally {
                            packet.complete(status)
                        }
                    }
                }
            } finally {
                ready = false
                if (enabled) {
                    try {
                        if (keyed) unkey()
                    } finally {
                        command(";RX;UA0;")
                    }
                }
            }
        }

        private fun resumeAudio(setupResult: String? = null) {
            if (startStream(streamCommand) || !running) return
            val firstResult = "$streamCommand: ${serialResult()}"
            val alternate = if (streamCommand == "UA2") "UA1" else "UA2"
            command("UA0;")
            val resetResult = collectReplies()
            if (startStream(alternate)) {
                streamCommand = alternate
                return
            }
            if (running) {
                val setup = setupResult?.let { "setup $it; " }.orEmpty()
                throw IOException("No truSDX USB audio at 115200 8N1 (" +
                    "$setup$firstResult; reset $resetResult; $alternate: ${serialResult()})")
            }
        }

        private fun collectReplies(): String {
            serialBytes = 0
            lastReply = ""
            await(250) { false }
            return serialResult()
        }

        private fun serialResult(): String =
            "$serialBytes bytes, CAT ${lastReply.ifEmpty { "none" }}"

        private fun startStream(mode: String): Boolean {
            if (!running) return false
            audio.reset()
            modem.reset()
            lastAudio = 0
            receivedSamples = 0
            serialBytes = 0
            lastReply = ""
            command("$mode;")
            return await(2500) { receivedSamples >= 1000 }
        }

        private fun transmit(frame: ByteArray) {
            val pcm = modem.encode(frame)
            val samples = TruSdxAudio.transmit(pcm, TruSdxAudio.BITS_8N1)
            transmitting = true
            transmitError = false
            audio.reset()
            try {
                keyed = true
                command("TX0;")
                SystemClock.sleep(50)
                if (!running) return
                command("US")
                write(ByteArray(TruSdxAudio.BAUD / TruSdxAudio.BITS_8N1 / 25) { 128.toByte() })
                // The UART clocks unsigned samples out continuously. Short writes let Stop
                // take effect between blocks even if a long APRS frame is being transmitted.
                for (offset in samples.indices step 512) {
                    if (!running) break
                    if (transmitError) throw IOException("truSDX rejected transmit audio")
                    write(samples, offset, minOf(512, samples.size - offset))
                    read(1)
                }
                if (transmitError) throw IOException("truSDX rejected transmit audio")
            } finally {
                try {
                    unkey()
                } finally {
                    transmitting = false
                }
            }
        }

        private fun unkey() {
            // Leave an idle gap so the radio can consume outstanding samples before CAT resumes.
            SystemClock.sleep(200)
            command(";RX;")
            SystemClock.sleep(100)
            keyed = false
        }

        private fun command(value: String) = write(value.toByteArray(Charsets.US_ASCII))

        private fun write(bytes: ByteArray, offset: Int = 0, length: Int = bytes.size) {
            var written = 0
            while (written < length) {
                val count = port.syncWrite(bytes, offset + written, length - written, 500)
                if (count <= 0) throw IOException("USB serial write timed out")
                written += count
            }
        }

        private fun await(timeout: Long, condition: () -> Boolean): Boolean {
            val until = SystemClock.elapsedRealtime() + timeout
            while (running && !condition() && SystemClock.elapsedRealtime() < until) read()
            return condition()
        }

        private fun read(timeout: Int = 50) {
            val count = port.syncRead(buffer, timeout)
            if (count > 0) {
                serialBytes = (serialBytes + count).coerceAtMost(1_000_000)
                audio.receive(buffer, count, this)
            }
        }

        override fun cat(reply: String) {
            if (reply.all { it in ' '..'~' }) lastReply = reply
            if (reply == "ID020") identified = true
            if (transmitting && reply == "E") transmitError = true
        }

        override fun audio(samples: ShortArray) {
            if (!enabled || transmitting || !running) return
            lastAudio = SystemClock.elapsedRealtime()
            receivedSamples = minOf(1000, receivedSamples + samples.size)
            rxAudio.process(samples) { "truSDX USB serial" }
            modem.receive(samples)
            var frame = modem.nextPacket()
            while (running && frame != null) {
                try {
                    host.postSubmit(Parser.parseAX25(frame).toString().trim { it <= ' ' })
                    rxAudio.decoded()
                } catch (error: Exception) {
                    Log.w(TAG, "Invalid AX.25 frame", error)
                }
                frame = modem.nextPacket()
            }
        }
    }

    private companion object {
        const val TAG = "APRSdroid.TruSdx"
    }
}
