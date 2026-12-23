package org.aprsdroid.app

import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.os.Process
import android.util.Log
import java.io.IOException
import sivantoledo.ax25.Afsk1200Demodulator
import sivantoledo.ax25.PacketHandler

class AfskDemodulator(
    private val audio: AudioManager,
    private val bluetooth: Boolean,
    private val source: Int,
    private val sampleRate: Int,
    private val packets: PacketHandler,
    private val events: Events,
    private val rxAudio: RxAudioInput,
    private val requireUsbAudio: Boolean = false
) : Thread("AFSK demodulator") {
    interface Events {
        fun notifyMicLevel(level: Int)
        fun postAbort(message: String)
    }

    private var recorder: AudioRecord? = null

    private fun open(rate: Int, input: Int): AudioRecord {
        val minimum = AudioRecord.getMinBufferSize(rate, CHANNEL, ENCODING)
        if (minimum <= 0) throw IOException("Unsupported AFSK capture rate $rate")
        val candidate = AudioRecord(input, rate, CHANNEL, ENCODING, maxOf(minimum, rate / 5))
        try {
            if (candidate.state != AudioRecord.STATE_INITIALIZED) {
                throw IOException("Unable to initialize AFSK capture at $rate Hz")
            }
            if (!bluetooth && !AfskAudioRoutes.preferUsb(audio, candidate) && requireUsbAudio)
                throw IOException("Connect one IC-7100 USB audio input")
            candidate.startRecording()
            if (candidate.recordingState != AudioRecord.RECORDSTATE_RECORDING) {
                throw IOException("Unable to start AFSK capture at $rate Hz")
            }
            return candidate
        } catch (error: Exception) {
            candidate.release()
            throw error
        }
    }

    override fun run() {
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
            val rates = if (bluetooth) intArrayOf(sampleRate, 16000) else intArrayOf(48000, sampleRate)
            val sources = listOf(source, AfskAudioRoutes.fallbackInputSource()).distinct()
            for (rate in rates) for (input in sources) {
                if (isInterrupted) return
                val active = try {
                    open(rate, input)
                } catch (error: Exception) {
                    Log.w(TAG, "AFSK input $input at $rate Hz", error)
                    continue
                }
                synchronized(this) { recorder = active }
                decode(active, rate)
                return
            }
            if (!isInterrupted) throw IOException(
                if (requireUsbAudio) "No usable IC-7100 USB audio input" else "No usable AFSK audio input"
            )
        } catch (cancelled: InterruptedException) {
            interrupt()
        } catch (error: Exception) {
            if (!isInterrupted) {
                Log.e(TAG, "AFSK capture failed", error)
                events.postAbort(error.toString())
            }
        } finally {
            rxAudio.close()
            synchronized(this) {
                recorder?.release()
                recorder = null
            }
        }
    }

    private fun decode(active: AudioRecord, rate: Int) {
        val demodulator = Afsk1200Demodulator(rate, 1, 6, packets)
        val pcm = ShortArray(rate / 20)
        val samples = FloatArray(pcm.size)
        var routeLogged = false
        var zeroReads = 0
        while (!isInterrupted && active.recordingState == AudioRecord.RECORDSTATE_RECORDING) {
            val count = active.read(pcm, 0, pcm.size)
            if (count < 0) throw IOException("AFSK audio read failed ($count)")
            if (count == 0) {
                zeroReads++
                if (zeroReads >= 10) throw IOException("AFSK audio input returned no samples")
                sleep(10)
                continue
            }
            zeroReads = 0
            if (!routeLogged) {
                Log.i(TAG, "AFSK input at $rate Hz via ${AfskAudioRoutes.input(active)}")
                routeLogged = true
            }
            rxAudio.process(pcm, count) { AfskAudioRoutes.input(active) }
            for (index in 0 until count) samples[index] = pcm[index] / 32768f
            demodulator.addSamples(samples, count)
            events.notifyMicLevel(demodulator.peak())
        }
    }

    @Synchronized
    fun close() {
        interrupt()
        val active = recorder ?: return
        if (active.recordingState == AudioRecord.RECORDSTATE_RECORDING) {
            try {
                active.stop()
            } catch (error: IllegalStateException) {
                Log.w(TAG, "AFSK capture already stopped", error)
            }
        }
    }

    private companion object {
        const val TAG = "APRSdroid.AfskDemod"
        const val CHANNEL = AudioFormat.CHANNEL_IN_MONO
        const val ENCODING = AudioFormat.ENCODING_PCM_16BIT
    }
}
