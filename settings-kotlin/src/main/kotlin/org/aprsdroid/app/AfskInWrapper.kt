package org.aprsdroid.app

import android.media.AudioManager
import android.util.Log
import com.jazzido.PacketDroid.AudioBufferProcessor
import com.jazzido.PacketDroid.PacketCallback
import sivantoledo.ax25.PacketHandler

class AfskInWrapper(
    highQuality: Boolean,
    audio: AudioManager,
    bluetooth: Boolean,
    sampleRate: Int,
    events: Receiver,
    requireUsbAudio: Boolean = false
) {
    interface Receiver : PacketCallback, PacketHandler, AfskDemodulator.Events

    private val native = if (highQuality || requireUsbAudio) null else try {
        AudioBufferProcessor(events)
    } catch (error: LinkageError) {
        Log.w("APRSdroid.Afsk", "Native AFSK decoder unavailable, using the Java decoder", error)
        null
    }

    private val javaDecoder = if (native != null) null else AfskDemodulator(
        audio, bluetooth, AfskAudioRoutes.inputSource(bluetooth), sampleRate, events, events, requireUsbAudio
    )

    fun start() {
        if (native != null) native.start()
        else javaDecoder?.start()
    }

    fun close() {
        if (native != null) native.stopRecording()
        else javaDecoder?.close()
    }
}
