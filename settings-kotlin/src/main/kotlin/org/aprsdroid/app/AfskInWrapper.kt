package org.aprsdroid.app

import android.media.AudioManager
import android.media.AudioRecord
import android.util.Log
import com.jazzido.PacketDroid.MonitoredAudioBufferProcessor
import com.jazzido.PacketDroid.PacketCallback
import sivantoledo.ax25.PacketHandler

class AfskInWrapper(
    highQuality: Boolean,
    audio: AudioManager,
    bluetooth: Boolean,
    sampleRate: Int,
    events: Receiver,
    private val rxAudio: RxAudioInput,
    requireUsbAudio: Boolean = false
) {
    interface Receiver : PacketCallback, PacketHandler, AfskDemodulator.Events

    private val native = if (highQuality || requireUsbAudio) null else try {
        MonitoredAudioBufferProcessor(events, object : MonitoredAudioBufferProcessor.Monitor {
            override fun samples(pcm: ShortArray, count: Int, recorder: AudioRecord) {
                rxAudio.process(pcm, count) { AfskAudioRoutes.input(recorder) }
            }

            override fun stopped() = rxAudio.close()

            override fun failed(message: String) = events.postAbort(message)
        })
    } catch (error: LinkageError) {
        Log.w("APRSdroid.Afsk", "Native AFSK decoder unavailable, using the Java decoder", error)
        null
    }

    private val javaDecoder = if (native != null) null else AfskDemodulator(
        audio, bluetooth, AfskAudioRoutes.inputSource(bluetooth), sampleRate, events, events, rxAudio, requireUsbAudio
    )

    fun start() {
        rxAudio.start()
        if (native != null) native.start()
        else javaDecoder?.start()
    }

    fun close() {
        rxAudio.close()
        if (native != null) native.stopRecording()
        else javaDecoder?.close()
    }
}
