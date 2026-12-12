package org.aprsdroid.app

import android.media.{AudioFormat, AudioRecord}
import android.util.Log
import java.io.IOException
import scala.util.control.NonFatal
import sivantoledo.ax25.Afsk1200Demodulator

class AfskDemodulator(au: AfskUploader, inType: Int, samplerate: Int) extends Thread("AFSK demodulator") {
	private val tag = "APRSdroid.AfskDemod"
	private val channel = AudioFormat.CHANNEL_IN_MONO
	private val encoding = AudioFormat.ENCODING_PCM_16BIT
	private var recorder: AudioRecord = null

	private def openRecorder(rate: Int, source: Int): AudioRecord = {
		val min = AudioRecord.getMinBufferSize(rate, channel, encoding)
		if (min <= 0) throw new IOException("Unsupported AFSK capture rate " + rate)
		val candidate = new AudioRecord(source, rate, channel, encoding, math.max(min, rate / 5))
		try {
			if (candidate.getState != AudioRecord.STATE_INITIALIZED)
				throw new IOException("Unable to initialize AFSK capture at " + rate + " Hz")
			if (!au.use_bt) AfskAudioRoutes.preferUsb(au.audioManager, candidate)
			candidate.startRecording()
			if (candidate.getRecordingState != AudioRecord.RECORDSTATE_RECORDING)
				throw new IOException("Unable to start AFSK capture at " + rate + " Hz")
			candidate
		} catch {
			case NonFatal(e) =>
				candidate.release()
				throw e
		}
	}

	override def run(): Unit = {
		try {
			android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_AUDIO)
			val rates = if (au.use_bt) List(samplerate, 16000) else List(48000, samplerate)
			val sources = List(inType, AfskAudioRoutes.fallbackInputSource()).distinct
			var selectedRate = 0
			val settings = for (rate <- rates; source <- sources) yield (rate, source)
			val attempts = settings.iterator
			var opened: AudioRecord = null
			while (opened == null && attempts.hasNext && !isInterrupted) {
				val (rate, source) = attempts.next()
				try {
					opened = openRecorder(rate, source)
					selectedRate = rate
				} catch {
					case NonFatal(e) => Log.w(tag, "AFSK input " + source + " at " + rate + " Hz", e)
				}
			}
			if (opened == null) {
				if (!isInterrupted) throw new IOException("No usable AFSK audio input")
				return
			}
			synchronized { recorder = opened }
			val demod = new Afsk1200Demodulator(selectedRate, 1, 6, au)
			val pcm = new Array[Short](selectedRate / 20)
			val samples = new Array[Float](pcm.length)
			var routeLogged = false
			var zeroReads = 0
			while (!isInterrupted && opened.getRecordingState == AudioRecord.RECORDSTATE_RECORDING) {
				val count = opened.read(pcm, 0, pcm.length)
				if (count < 0) throw new IOException("AFSK audio read failed (" + count + ")")
				if (count == 0) {
					zeroReads += 1
					if (zeroReads >= 10) throw new IOException("AFSK audio input returned no samples")
					Thread.sleep(10)
				} else {
					zeroReads = 0
					if (!routeLogged) {
						Log.i(tag, "AFSK input at " + selectedRate + " Hz via " + AfskAudioRoutes.input(opened))
						routeLogged = true
					}
					var i = 0
					while (i < count) {
						samples(i) = pcm(i).toFloat / 32768f
						i += 1
					}
					demod.addSamples(samples, count)
					au.notifyMicLevel(demod.peak())
				}
			}
		} catch {
			case _: InterruptedException =>
			case NonFatal(e) =>
				if (!isInterrupted) {
					Log.e(tag, "AFSK capture failed", e)
					au.postAbort(e.toString)
				}
		} finally synchronized {
			if (recorder != null) {
				recorder.release()
				recorder = null
			}
		}
	}

	def close(): Unit = synchronized {
		interrupt()
		if (recorder != null && recorder.getRecordingState == AudioRecord.RECORDSTATE_RECORDING) {
			try recorder.stop()
			catch { case e: IllegalStateException => Log.w(tag, "AFSK capture already stopped", e) }
		}
	}
}
