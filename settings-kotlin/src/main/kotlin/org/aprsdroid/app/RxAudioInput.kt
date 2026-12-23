package org.aprsdroid.app

import android.content.SharedPreferences
import android.os.SystemClock
import java.util.concurrent.ConcurrentHashMap
import kotlin.math.abs
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sqrt

/** Measures the original PCM and applies receive gain immediately before decoding. */
class RxAudioInput internal constructor(private val prefs: SharedPreferences, private val key: String) {
    internal data class Reading(
        val at: Long, val rms: Double, val peak: Double, val clippedAt: Long?,
        val decoderPeak: Double, val gainClippedAt: Long?, val route: String
    )

    @Volatile internal var reading: Reading? = null
        private set
    @Volatile internal var decodedAt: Long? = null
        private set

    private var gainDb = 0
    private var gain = 1.0
    private var sampleCount = 0
    private var sumSquares = 0.0
    private var peak = 0
    private var decoderPeak = 0
    private var clippedAt: Long? = null
    private var gainClippedAt: Long? = null
    private var nextReadingAt = 0L

    internal fun start() {
        active[key] = this
    }

    internal fun close() {
        active.remove(key, this)
    }

    internal fun decoded() {
        decodedAt = SystemClock.elapsedRealtime()
    }

    internal fun process(pcm: ShortArray, count: Int = pcm.size, route: () -> String) {
        if (count <= 0) return
        val db = readGain(prefs, key)
        if (db != gainDb) {
            gainDb = db
            gain = 10.0.pow(db / 20.0)
            decoderPeak = 0
            gainClippedAt = null
        }
        val now = SystemClock.elapsedRealtime()
        for (index in 0 until count) {
            val sample = pcm[index].toInt()
            peak = maxOf(peak, abs(sample))
            sumSquares += sample.toDouble() * sample
            if (sample == Short.MIN_VALUE.toInt() || sample == Short.MAX_VALUE.toInt()) clippedAt = now
            val adjusted = if (gainDb == 0) sample else (sample * gain).roundToInt()
            if (adjusted !in PCM_RANGE) gainClippedAt = now
            val decoderSample = adjusted.coerceIn(PCM_RANGE)
            decoderPeak = maxOf(decoderPeak, abs(decoderSample))
            if (gainDb != 0) pcm[index] = decoderSample.toShort()
        }
        sampleCount += count
        if (now >= nextReadingAt) {
            reading = Reading(now, sqrt(sumSquares / sampleCount) / 32768.0, peak / 32768.0,
                clippedAt, decoderPeak / 32768.0, gainClippedAt, route())
            nextReadingAt = now + 120
            sampleCount = 0
            peak = 0
            decoderPeak = 0
            sumSquares = 0.0
        }
    }

    internal companion object {
        const val MIN_GAIN_DB = -48
        const val MAX_GAIN_DB = 18
        private val PCM_RANGE = Short.MIN_VALUE.toInt()..Short.MAX_VALUE.toInt()
        private val active = ConcurrentHashMap<String, RxAudioInput>()
        private val protocols = setOf("afsk", "afsk300", "varahf")

        fun profile(prefs: PrefsWrapper): String? {
            val protocol = prefs.getProto()
            if (protocol !in protocols) return null
            val backend = AprsBackend.defaultBackendInfo(prefs).name
            val bluetooth = if (protocol == "afsk" && backend != "ic7100" && prefs.getAfskBluetooth())
                ".bluetooth" else ""
            return "rx_audio.gain.$protocol.$backend$bluetooth"
        }

        fun create(prefs: PrefsWrapper): RxAudioInput =
            RxAudioInput(prefs.prefs, requireNotNull(profile(prefs)))

        fun current(key: String): RxAudioInput? = active[key]

        fun readGain(prefs: SharedPreferences, key: String): Int =
            prefs.getInt(key, 0).coerceIn(MIN_GAIN_DB, MAX_GAIN_DB)
    }
}
