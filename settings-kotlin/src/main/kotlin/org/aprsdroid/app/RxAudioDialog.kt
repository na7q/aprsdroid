package org.aprsdroid.app

import android.app.AlertDialog
import android.content.Context
import android.content.res.ColorStateList
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.text.format.DateUtils
import android.view.View
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.TextView
import org.aprsdroid.app.settings.R
import kotlin.math.log10
import kotlin.math.roundToInt

internal fun showRxAudioDialog(context: Context, prefs: PrefsWrapper, profile: String): AlertDialog {
    val builder = AlertDialog.Builder(context, R.style.RoundedAlertDialogTheme)
    val themed = builder.context
    fun dp(value: Int) = (value * themed.resources.displayMetrics.density).roundToInt()
    val body = LinearLayout(themed).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(24), dp(12), dp(24), dp(4))
    }
    fun label(spacing: Int = 6) = TextView(themed).also {
        body.addView(it, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(spacing) })
    }

    fun peakMeter() = ProgressBar(themed, null, android.R.attr.progressBarStyleHorizontal).apply {
        max = 60
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        body.addView(this, LinearLayout.LayoutParams(-1, dp(16)))
    }
    val input = label(0)
    val rawMeter = peakMeter()
    val levels = label(0)
    val decoderLevel = label()
    val decoderMeter = peakMeter()
    val rawTint = rawMeter.progressTintList
    val decoderTint = decoderMeter.progressTintList
    val clipTint = ColorStateList.valueOf(0xFFFFB4AB.toInt())
    label(8).setText(R.string.rx_audio_target)
    val clipping = label().apply {
        setTextColor(0xFFFFB4AB.toInt())
        accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
    }
    val decoded = label()
    val gainLabel = label(16)
    val minGain = RxAudioInput.MIN_GAIN_DB
    val gain = SeekBar(themed).apply {
        max = RxAudioInput.MAX_GAIN_DB - minGain
        progress = RxAudioInput.readGain(prefs.prefs, profile) - minGain
        contentDescription = themed.getString(R.string.rx_audio_gain_control)
    }
    body.addView(gain, LinearLayout.LayoutParams(-1, -2))
    label(8).setText(R.string.rx_audio_gain_help)

    fun setGain(db: Int, save: Boolean) {
        gainLabel.text = themed.getString(R.string.rx_audio_gain, db)
        if (save) prefs.prefs.edit().putInt(profile, db).apply()
    }
    setGain(gain.progress + minGain, false)
    gain.setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
        override fun onProgressChanged(bar: SeekBar, progress: Int, fromUser: Boolean) {
            setGain(progress + minGain, fromUser)
        }

        override fun onStartTrackingTouch(bar: SeekBar) = Unit
        override fun onStopTrackingTouch(bar: SeekBar) = Unit
    })

    val dialog = builder.setTitle(R.string.rx_audio)
        .setView(ScrollView(themed).apply { addView(body) })
        .setNeutralButton(R.string.rx_audio_reset, null)
        .setPositiveButton(android.R.string.ok, null)
        .create()
    val handler = Handler(Looper.getMainLooper())
    fun dbfs(value: Double) = (20 * log10(value.coerceAtLeast(0.001))).roundToInt()
    val refresh = object : Runnable {
        override fun run() {
            val now = SystemClock.elapsedRealtime()
            val active = RxAudioInput.current(profile)
            val reading = active?.reading?.takeIf { now - it.at < 1500 }
            val rawClipped = reading?.clippedAt?.let { now - it < 1500 } == true
            val gainClipped = reading?.gainClippedAt?.let { now - it < 1500 } == true
            val decoderAtLimit = gainClipped || (rawClipped &&
                RxAudioInput.readGain(prefs.prefs, profile) >= 0)
            if (reading == null) {
                input.setText(R.string.rx_audio_waiting)
                rawMeter.progress = 0
                decoderMeter.progress = 0
                levels.text = ""
                decoderLevel.text = ""
            } else {
                input.text = themed.getString(R.string.rx_audio_input, reading.route)
                val rawPeak = if (rawClipped) 0 else dbfs(reading.peak)
                val decoderPeak = if (decoderAtLimit) 0 else dbfs(reading.decoderPeak)
                rawMeter.progress = rawPeak + 60
                decoderMeter.progress = decoderPeak + 60
                levels.text = themed.getString(R.string.rx_audio_levels, dbfs(reading.rms), rawPeak)
                decoderLevel.text = themed.getString(R.string.rx_audio_decoder_peak, decoderPeak)
            }
            rawMeter.progressTintList = if (rawClipped) clipTint else rawTint
            decoderMeter.progressTintList = if (decoderAtLimit) clipTint else decoderTint
            val warning = when {
                rawClipped -> R.string.rx_audio_clipped
                gainClipped -> R.string.rx_audio_gain_clipped
                else -> 0
            }
            val warningText = if (warning == 0) "" else themed.getString(warning)
            if (clipping.text != warningText) clipping.text = warningText
            clipping.visibility = if (warning == 0) View.GONE else View.VISIBLE
            decoded.text = active?.decodedAt?.let {
                val ago = DateUtils.getRelativeTimeSpanString(
                    System.currentTimeMillis() - (now - it).coerceAtLeast(0),
                    System.currentTimeMillis(), DateUtils.SECOND_IN_MILLIS
                )
                themed.getString(R.string.rx_audio_decoded, ago)
            } ?: themed.getString(R.string.rx_audio_no_decode)
            handler.postDelayed(this, 150)
        }
    }
    dialog.setOnDismissListener { handler.removeCallbacks(refresh) }
    dialog.show()
    dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener {
        gain.progress = -minGain
        setGain(0, true)
    }
    refresh.run()
    return dialog
}
