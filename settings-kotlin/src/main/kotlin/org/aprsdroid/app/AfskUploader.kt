package org.aprsdroid.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.util.Log
import com.nogy.afu.soundmodem.APRSFrame
import com.nogy.afu.soundmodem.AfskEncoder
import com.nogy.afu.soundmodem.Message
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean
import net.ab0oo.aprs.parser.APRSPacket
import net.ab0oo.aprs.parser.Digipeater
import net.ab0oo.aprs.parser.Parser
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
open class AfskUploader @JvmOverloads constructor(
    private val host: PacketServiceHost, prefs: PrefsWrapper, private val tag: String = "APRSdroid.Afsk",
    private val requireUsbAudio: Boolean = false
) : PacketBackend, AfskInWrapper.Receiver {
    private val frameLength = prefs.getStringInt("afsk.prefix", 200) * 1200 / 8 / 1000
    protected val useBluetooth = !requireUsbAudio && prefs.getAfskBluetooth()
    private val sampleRate = if (useBluetooth) 16000 else 22050
    private val output = prefs.getAfskOutput()
    private val audio = host.service.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val rxAudio = RxAudioInput.create(prefs)
    private val capture = AfskInWrapper(prefs.getAfskHQ(), audio, useBluetooth, sampleRate / 2, this, rxAudio, requireUsbAudio)
    private val transmitting = AtomicBoolean()
    @Volatile protected var audioRunning = false
        private set
    @Volatile protected var bluetoothReady = false
        private set

    private val scoReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val state = intent.getIntExtra(AudioManager.EXTRA_SCO_AUDIO_STATE, -1)
            if (audioRunning && state == AudioManager.SCO_AUDIO_STATE_CONNECTED) {
                log(host.service.getString(R.string.afsk_info_sco_est))
                bluetoothReady = true
                capture.start()
                host.service.unregisterReceiver(this)
                onBluetoothReady()
            }
        }
    }

    protected open fun onBluetoothReady() = host.postPosterStarted()
    protected open fun withPtt(play: Runnable) = play.run()

    protected fun isCallsignAX25Valid(): Boolean {
        if (host.prefs.getCallsign().length <= 6) return true
        host.postAbort(host.service.getString(R.string.e_toolong_callsign))
        return false
    }

    override fun start(): Boolean {
        if (!isCallsignAX25Valid()) return false
        audioRunning = true
        if (useBluetooth) {
            log(host.service.getString(R.string.afsk_info_sco_req))
            host.service.registerReceiver(scoReceiver, IntentFilter(AudioManager.ACTION_SCO_AUDIO_STATE_CHANGED))
            audio.startBluetoothSco()
            return false
        }
        capture.start()
        return true
    }

    private fun sendMessage(message: Message): Boolean {
        if (!audioRunning || (useBluetooth && !bluetoothReady)) {
            throw IOException("AFSK audio is stopped or waiting for Bluetooth")
        }
        if (!transmitting.compareAndSet(false, true)) return false
        try {
            val usb = !useBluetooth && AfskAudioRoutes.hasUsbOutput(audio)
            val stream = if (requireUsbAudio || (usb && output == AudioManager.STREAM_VOICE_CALL))
                AudioManager.STREAM_MUSIC else output
            val nativeRate = AudioTrack.getNativeOutputSampleRate(stream)
            val rate = if (useBluetooth) sampleRate else if (nativeRate > 0) nativeRate else 48000
            val pcm = AfskEncoder.encodeMessagePCM(message, rate)
            val track = AudioTrack(stream, rate, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT,
                pcm.size * 2, AudioTrack.MODE_STATIC)
            try {
                if (track.state == AudioTrack.STATE_UNINITIALIZED) throw IOException("Unable to initialize AFSK playback")
                if ((usb || requireUsbAudio) && !AfskAudioRoutes.preferUsb(audio, track) && requireUsbAudio)
                    throw IOException("Connect one IC-7100 USB audio output")
                val written = track.write(pcm, 0, pcm.size)
                if (written != pcm.size || track.state != AudioTrack.STATE_INITIALIZED) {
                    throw IOException("AFSK playback buffered $written of ${pcm.size} samples")
                }
                withPtt(Runnable { play(track, pcm.size, rate) })
                return true
            } finally {
                track.release()
            }
        } finally {
            transmitting.set(false)
        }
    }

    private fun play(track: AudioTrack, samples: Int, rate: Int) {
        if (!audioRunning) throw IOException("AFSK playback stopped")
        track.play()
        try {
            val timeout = System.nanoTime() + samples.toLong() * 1_000_000_000L / rate + 2_000_000_000L
            var route = "unavailable"
            while (audioRunning && track.playbackHeadPosition < samples && System.nanoTime() < timeout) {
                if (requireUsbAudio && android.os.Build.VERSION.SDK_INT >= 24 &&
                    track.routedDevice?.id?.let { it != track.preferredDevice?.id } == true)
                    throw IOException("IC-7100 playback left the USB audio route")
                if (route == "unavailable") route = AfskAudioRoutes.output(track)
                Thread.sleep(10)
            }
            Log.i(tag, "AFSK output at $rate Hz via $route")
            if (!audioRunning) throw IOException("AFSK playback stopped")
            if (track.playbackHeadPosition < samples) throw IOException("AFSK playback timed out")
        } finally {
            track.stop()
        }
    }

    override fun update(packet: APRSPacket): String {
        val digipeaters = packet.digiString.removePrefix(",")
        packet.setDigipeaters(Digipeater.parseList(digipeaters, true))
        val frame = APRSFrame(packet.sourceCall, packet.destinationCall, digipeaters,
            packet.aprsInformation.toString(), frameLength)
        return if (sendMessage(frame.message)) "AFSK OK" else "AFSK busy"
    }

    override fun stop() {
        audioRunning = false
        capture.close()
        if (useBluetooth) {
            audio.stopBluetoothSco()
            try {
                host.service.unregisterReceiver(scoReceiver)
            } catch (alreadyUnregistered: RuntimeException) {
                Log.d(tag, "Bluetooth audio receiver already unregistered")
            }
        }
    }

    override fun received(packet: ByteArray) = handlePacket(packet)

    override fun handlePacket(packet: ByteArray) {
        try {
            host.postSubmit(Parser.parseAX25(packet).toString().trim { it <= ' ' })
            rxAudio.decoded()
        } catch (error: Exception) {
            Log.e(tag, "Invalid AFSK packet", error)
        }
    }

    override fun peak(peak_value: Short) = notifyMicLevel(peak_value / 330)

    override fun notifyMicLevel(level: Int) {
        host.service.sendAppBroadcast(Intent(AprsService.MICLEVEL).putExtra("level", level))
    }

    private fun log(message: String) {
        Log.i(tag, message)
        host.postAddPost(StorageDatabase.Post.TYPE_INFO, R.string.post_info, message)
    }

    override fun postAbort(message: String) = host.postAbort(message)
}
