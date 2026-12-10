package org.aprsdroid.app

import android.media.{AudioFormat, AudioManager, AudioRecord, AudioTrack}
import android.os.Build
import android.util.Log
import java.io.IOException
import java.util.concurrent.atomic.AtomicReference
import net.ab0oo.aprs.parser.{APRSPacket, Parser}
import scala.util.control.NonFatal

class VaraHfUploader(service: AprsService, prefs: PrefsWrapper) extends AprsBackend(prefs) {
	private val tag = "APRSdroid.VaraHf"
	private val rate = 48000
	private val block = 480
	private val encoding = AudioFormat.ENCODING_PCM_16BIT
	private val input = AudioFormat.CHANNEL_IN_MONO
	private val output = AudioFormat.CHANNEL_OUT_MONO
	private val pending = new AtomicReference[Array[Byte]]()
	@volatile private var running = false
	private var worker: Thread = null

	def start(): Boolean = synchronized {
		if (worker != null) return false
		running = true
		worker = new Thread(new Runnable {
			override def run(): Unit = runAudio()
		}, "VARA HF audio")
		worker.start()
		false // Audio initialization completes on the worker.
	}

	def stop(): Unit = synchronized {
		running = false
		pending.set(null)
		if (worker != null) worker.interrupt()
	}

	def update(packet: APRSPacket): String = synchronized {
		if (!running) "VARA HF stopped"
		else if (pending.compareAndSet(null, packet.toAX25Frame())) "VARA HF queued"
		else "VARA HF busy"
	}

	private def runAudio(): Unit = {
		var mic: AudioRecord = null
		var receiver = 0L
		try {
			if (Build.VERSION.SDK_INT < 21)
				throw new IOException("VARA HF requires Android 5.0 or later")
			receiver = VaraHfModem.create()
			val min = AudioRecord.getMinBufferSize(rate, input, encoding)
			if (min <= 0) throw new IOException("48 kHz audio input is unavailable")
			mic = new AudioRecord(VaraHfModem.AUDIO_SOURCE, rate, input, encoding,
				math.max(min, block * 2 * 8))
			if (mic.getState != AudioRecord.STATE_INITIALIZED)
				throw new IOException("Unable to initialize radio audio input")
			if (!running) return
			mic.startRecording()
			if (mic.getRecordingState != AudioRecord.RECORDSTATE_RECORDING)
				throw new IOException("Unable to start radio audio input")
			if (running) service.postPosterStarted()

			val pcm = new Array[Short](block)
			var filled = 0
			while (running) {
				val frame = pending.getAndSet(null)
				if (frame != null) {
					try {
						val tx = VaraHfModem.encode(frame)
						if (running) {
							mic.stop()
							try play(tx)
							finally {
								if (running) mic.startRecording()
							}
							// Drop any partial burst from before the radio was keyed.
							VaraHfModem.reset(receiver)
							filled = 0
						}
					} catch {
						case e: IOException => if (running) report(e)
					}
				} else {
					val count = mic.read(pcm, filled, block - filled)
					if (count < 0) throw new IOException("Radio audio read failed (" + count + ")")
					filled += count
					if (filled == block && running) {
						VaraHfModem.receive(receiver, pcm)
						deliver(receiver)
						filled = 0
					}
				}
			}
		} catch {
			case _: InterruptedException =>
			case e: LinkageError => if (running) report(e)
			case NonFatal(e) => if (running) report(e)
		} finally {
			try {
				try {
					if (mic != null) mic.release()
				} finally {
					if (receiver != 0L) VaraHfModem.destroy(receiver)
				}
			} finally synchronized {
				running = false
				pending.set(null)
				worker = null
			}
		}
	}

	private def deliver(receiver: Long): Unit = {
		var frame = VaraHfModem.nextPacket(receiver)
		while (running && frame != null) {
			try service.postSubmit(Parser.parseAX25(frame).toString().trim())
			catch {
				case NonFatal(e) => Log.w(tag, "Invalid AX.25 frame", e)
			}
			frame = VaraHfModem.nextPacket(receiver)
		}
	}

	private def play(pcm: Array[Short]): Unit = {
		val track = new AudioTrack(AudioManager.STREAM_MUSIC, rate, output, encoding,
			pcm.length * 2, AudioTrack.MODE_STATIC)
		try {
			if (track.write(pcm, 0, pcm.length) != pcm.length)
				throw new IOException("Unable to buffer VARA HF transmission")
			track.play()
			val timeout = System.nanoTime() + pcm.length.toLong * 1000000000L / rate + 2000000000L
			while (running && track.getPlaybackHeadPosition < pcm.length && System.nanoTime() < timeout)
				Thread.sleep(10)
			if (running && track.getPlaybackHeadPosition < pcm.length)
				throw new IOException("VARA HF audio playback timed out")
		} finally {
			track.release()
		}
	}

	private def report(error: Throwable): Unit = {
		Log.e(tag, "VARA HF audio error", error)
		service.postAbort("VARA HF: " + error.getMessage)
	}
}
