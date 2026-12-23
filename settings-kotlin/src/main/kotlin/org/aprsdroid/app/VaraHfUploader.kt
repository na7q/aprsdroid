package org.aprsdroid.app

import android.content.Context
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.os.Build
import android.util.Log
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import net.ab0oo.aprs.parser.APRSPacket
import net.ab0oo.aprs.parser.Parser

interface VoxPacketModem {
    fun encode(frame: ByteArray): ShortArray
    fun receive(pcm: ShortArray)
    fun nextPacket(): ByteArray?
    fun reset()
    fun close()
}

class VaraHfUploader(host: PacketServiceHost, prefs: PrefsWrapper, digiRig: Boolean,
                      ic7100: Boolean = false, cm108: Boolean = false) :
    VoxAudioUploader(host, prefs, "VARA HF", digiRig, ic7100, cm108) {
    override fun openModem(): VoxPacketModem = openVaraHfModem()
}

internal fun openVaraHfModem(): VoxPacketModem {
    val receiver = VaraHfModem.create()
    return object : VoxPacketModem {
        // JNI consumes exactly 480 samples at 48 kHz per call. USB audio can
        // arrive in smaller or larger chunks after resampling.
        private val block = ShortArray(480)
        private var filled = 0

        override fun encode(frame: ByteArray): ShortArray = VaraHfModem.encode(frame)

        override fun receive(pcm: ShortArray) {
            var offset = 0
            while (offset < pcm.size) {
                val count = minOf(block.size - filled, pcm.size - offset)
                pcm.copyInto(block, filled, offset, offset + count)
                offset += count
                filled += count
                if (filled == block.size) {
                    VaraHfModem.receive(receiver, block)
                    filled = 0
                }
            }
        }

        override fun nextPacket(): ByteArray? = VaraHfModem.nextPacket(receiver)
        override fun reset() {
            filled = 0
            VaraHfModem.reset(receiver)
        }
        override fun close() = VaraHfModem.destroy(receiver)
    }
}

class Afsk300Uploader(host: PacketServiceHost, private val prefs: PrefsWrapper, digiRig: Boolean,
                      ic7100: Boolean = false) :
    VoxAudioUploader(host, prefs, "AFSK 300", digiRig, ic7100) {
    override fun openModem(): VoxPacketModem = openAfsk300Modem(prefs)
}

internal fun openAfsk300Modem(prefs: PrefsWrapper): VoxPacketModem = object : VoxPacketModem {
    private val modem = Afsk300Modem()

    override fun encode(frame: ByteArray): ShortArray =
        Afsk300Modem.encode(frame, prefs.getStringInt("afsk300.prefix", 500))

    override fun receive(pcm: ShortArray) = modem.receive(pcm)
    override fun nextPacket(): ByteArray? = modem.nextPacket()
    override fun reset() = modem.reset()
    override fun close() {}
}

@Suppress("DEPRECATION")
abstract class VoxAudioUploader(private val host: PacketServiceHost, prefs: PrefsWrapper,
                                private val name: String, private val digiRig: Boolean,
                                private val ic7100: Boolean = false, cm108: Boolean = false) : PacketBackend {
    protected abstract fun openModem(): VoxPacketModem

    private val rxAudio = RxAudioInput.create(prefs)
    private val pending = AtomicReference<PendingPacketSend?>()
    @Volatile private var running = false
    @Volatile private var captureReady = false
    private var worker: Thread? = null
    private val audio by lazy { host.service.getSystemService(Context.AUDIO_SERVICE) as AudioManager }
    private val requireUsbAudio = ic7100 || cm108
    private val usbAudio = digiRig || requireUsbAudio
    private val ptt = if (usbAudio) UsbRadioPtt(host, prefs, ic7100, cm108) { signalReady() } else null
    private val started = AtomicBoolean()

    private fun signalReady() {
        if (running && captureReady && ptt?.isReady != false && started.compareAndSet(false, true)) {
            host.postPosterStarted()
        }
    }

    @Synchronized
    override fun start(): Boolean {
        if (worker != null) return false
        running = true
        rxAudio.start()
        ptt?.start()
        val thread = Thread({ runAudio() }, "$name audio")
        worker = thread
        thread.start()
        return false
    }

    override fun stop() {
        synchronized(this) {
            running = false
            rxAudio.close()
            pending.getAndSet(null)?.complete("$name canceled")
            worker?.interrupt()
        }
        ptt?.stop()
    }

    override fun update(packet: APRSPacket): String = send(packet).status

    @Synchronized
    override fun send(packet: APRSPacket): PacketSendResult {
        if (!running) return PacketSendResult("$name stopped")
        if (ptt?.isReady == false) return PacketSendResult("$name waiting for USB PTT")
        val transmission = PendingPacketSend(packet.toAX25Frame())
        return if (pending.compareAndSet(null, transmission)) PacketSendResult("$name queued", transmission)
        else PacketSendResult("$name busy")
    }

    private fun runAudio() {
        try {
            if (Build.VERSION.SDK_INT < 21) throw IOException("$name requires Android 5.0 or later")
            val modem = openModem()
            try {
                val minBuffer = AudioRecord.getMinBufferSize(RATE, INPUT, ENCODING)
                if (minBuffer <= 0) throw IOException("48 kHz audio input is unavailable")
                val mic = AudioRecord(VaraHfModem.AUDIO_SOURCE, RATE, INPUT, ENCODING,
                    maxOf(minBuffer, BLOCK * 2 * 8))
                try {
                    if (mic.state != AudioRecord.STATE_INITIALIZED)
                        throw IOException("Unable to initialize radio audio input")
                    if (!running) return
                    if (usbAudio && !AfskAudioRoutes.preferUsb(audio, mic) && requireUsbAudio)
                        throw IOException("Connect one USB audio input")
                    mic.startRecording()
                    if (mic.recordingState != AudioRecord.RECORDSTATE_RECORDING)
                        throw IOException("Unable to start radio audio input")
                    captureReady = true
                    signalReady()
                    runDuplex(mic, modem)
                } finally {
                    mic.release()
                }
            } finally {
                modem.close()
            }
        } catch (interrupted: InterruptedException) {
            Thread.currentThread().interrupt()
        } catch (error: LinkageError) {
            if (running) report(error)
        } catch (error: Exception) {
            if (running) report(error)
        } finally {
            try {
                ptt?.stop()
            } finally {
                synchronized(this) {
                    running = false
                    captureReady = false
                    rxAudio.close()
                    started.set(false)
                    pending.getAndSet(null)?.complete("$name canceled")
                    worker = null
                }
            }
        }
    }

    private fun runDuplex(mic: AudioRecord, modem: VoxPacketModem) {
        val pcm = ShortArray(BLOCK)
        var filled = 0
        while (running) {
            val packet = pending.getAndSet(null)
            if (packet != null) {
                var status = "$name canceled"
                try {
                    val transmission = modem.encode(packet.frame)
                    if (running) {
                        mic.stop()
                        try {
                            play(transmission)
                            if (running) status = "$name audio sent"
                        } finally {
                            if (running) mic.startRecording()
                        }
                        modem.reset()
                        filled = 0
                    }
                } catch (error: Exception) {
                    if (running) {
                        if (status != "$name audio sent") status = "$name failed"
                        report(error)
                    }
                } finally {
                    packet.complete(status)
                }
            } else {
                val count = mic.read(pcm, filled, BLOCK - filled)
                if (count < 0) throw IOException("Radio audio read failed ($count)")
                filled += count
                if (filled == BLOCK && running) {
                    rxAudio.process(pcm) { AfskAudioRoutes.input(mic) }
                    modem.receive(pcm)
                    deliver(modem)
                    filled = 0
                }
            }
        }
    }

    private fun deliver(modem: VoxPacketModem) {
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

    private fun play(pcm: ShortArray) {
        val track = AudioTrack(AudioManager.STREAM_MUSIC, RATE, OUTPUT, ENCODING,
            pcm.size * 2, AudioTrack.MODE_STATIC)
        try {
            if (usbAudio && !AfskAudioRoutes.preferUsb(audio, track) && requireUsbAudio)
                throw IOException("Connect one USB audio output")
            if (track.write(pcm, 0, pcm.size) != pcm.size) throw IOException("Unable to buffer $name transmission")
            if (ptt != null) ptt.transmit({ running }, leadMillis = 100) { playBuffered(track, pcm.size) }
            else if (running) playBuffered(track, pcm.size)
        } finally {
            track.release()
        }
    }

    private fun playBuffered(track: AudioTrack, size: Int) {
        track.play()
        try {
            val timeout = System.nanoTime() + size.toLong() * 1_000_000_000L / RATE + 2_000_000_000L
            while (running && track.playbackHeadPosition < size && System.nanoTime() < timeout) {
                if (requireUsbAudio && Build.VERSION.SDK_INT >= 24 &&
                    track.routedDevice?.id?.let { it != track.preferredDevice?.id } == true)
                    throw IOException("Playback left the USB audio route")
                Thread.sleep(10)
            }
            if (running && track.playbackHeadPosition < size) throw IOException("$name audio playback timed out")
        } finally {
            track.stop()
        }
    }

    private fun report(error: Throwable) {
        Log.e(TAG, "$name audio error", error)
        host.postAbort("$name: ${error.message}")
    }

    private companion object {
        const val TAG = "APRSdroid.VoxAudio"
        const val RATE = 48000
        const val BLOCK = 480
        const val ENCODING = AudioFormat.ENCODING_PCM_16BIT
        const val INPUT = AudioFormat.CHANNEL_IN_MONO
        const val OUTPUT = AudioFormat.CHANNEL_OUT_MONO
    }
}
