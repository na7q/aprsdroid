package org.aprsdroid.app

import android.content.Context
import android.media.{AudioFormat, AudioManager, AudioRecord, AudioTrack}
import android.os.Build
import android.util.Log
import java.io.IOException
import java.util.concurrent.atomic.{AtomicBoolean, AtomicReference}
import net.ab0oo.aprs.parser.{APRSPacket, Parser}
import scala.util.control.NonFatal

private[app] trait VoxPacketModem {
	def encode(frame: Array[Byte]): Array[Short]
	def receive(pcm: Array[Short]): Unit
	def nextPacket(): Array[Byte]
	def reset(): Unit
	def close(): Unit
}

class VaraHfUploader(service: AprsService, prefs: PrefsWrapper, digiRig: Boolean = false)
		extends VoxAudioUploader(service, prefs, "VARA HF", digiRig) {
	override protected def openModem(): VoxPacketModem = {
		val receiver = VaraHfModem.create()
		new VoxPacketModem {
			def encode(frame: Array[Byte]): Array[Short] = VaraHfModem.encode(frame)
			def receive(pcm: Array[Short]): Unit = VaraHfModem.receive(receiver, pcm)
			def nextPacket(): Array[Byte] = VaraHfModem.nextPacket(receiver)
			def reset(): Unit = VaraHfModem.reset(receiver)
			def close(): Unit = VaraHfModem.destroy(receiver)
		}
	}
}

class Afsk300Uploader(service: AprsService, prefs: PrefsWrapper, digiRig: Boolean = false)
		extends VoxAudioUploader(service, prefs, "AFSK 300", digiRig) {
	override protected def openModem(): VoxPacketModem = new VoxPacketModem {
		private val modem = new Afsk300Modem()
		def encode(frame: Array[Byte]): Array[Short] =
			Afsk300Modem.encode(frame, prefs.getStringInt("afsk300.prefix", 500))
		def receive(pcm: Array[Short]): Unit = modem.receive(pcm)
		def nextPacket(): Array[Byte] = modem.nextPacket()
		def reset(): Unit = modem.reset()
		def close(): Unit = ()
	}
}

abstract class VoxAudioUploader(service: AprsService, prefs: PrefsWrapper, name: String, digiRig: Boolean)
		extends AprsBackend(prefs) {
	protected def openModem(): VoxPacketModem
	private val tag = "APRSdroid.VoxAudio"
	private val rate = 48000
	private val block = 480
	private val encoding = AudioFormat.ENCODING_PCM_16BIT
	private val input = AudioFormat.CHANNEL_IN_MONO
	private val output = AudioFormat.CHANNEL_OUT_MONO
	private val pending = new AtomicReference[Array[Byte]]()
	@volatile private var running = false
	private var worker: Thread = null
	private lazy val audioManager = service.getSystemService(Context.AUDIO_SERVICE).asInstanceOf[AudioManager]
	private val ptt = if (digiRig) Some(new DigiRigPtt(service, prefs, () => signalReady())) else None
	private val started = new AtomicBoolean(false)
	@volatile private var captureReady = false

	private def signalReady(): Unit = {
		if (running && captureReady && ptt.forall(_.isReady) && started.compareAndSet(false, true))
			service.postPosterStarted()
	}

	def start(): Boolean = synchronized {
		if (worker != null) return false
		running = true
		ptt.foreach(_.start())
		worker = new Thread(new Runnable {
			override def run(): Unit = runAudio()
		}, name + " audio")
		worker.start()
		false // Audio initialization completes on the worker.
	}

	def stop(): Unit = {
		synchronized {
			running = false
			pending.set(null)
			if (worker != null) worker.interrupt()
		}
		ptt.foreach(_.stop())
	}

	def update(packet: APRSPacket): String = synchronized {
		if (!running) name + " stopped"
		else if (ptt.exists(!_.isReady)) name + " waiting for DigiRig"
		else if (pending.compareAndSet(null, packet.toAX25Frame())) name + " queued"
		else name + " busy"
	}

	private def runAudio(): Unit = {
		var mic: AudioRecord = null
		var modem: VoxPacketModem = null
		try {
			if (Build.VERSION.SDK_INT < 21)
				throw new IOException(name + " requires Android 5.0 or later")
			modem = openModem()
			val min = AudioRecord.getMinBufferSize(rate, input, encoding)
			if (min <= 0) throw new IOException("48 kHz audio input is unavailable")
			mic = new AudioRecord(VaraHfModem.AUDIO_SOURCE, rate, input, encoding,
				math.max(min, block * 2 * 8))
			if (mic.getState != AudioRecord.STATE_INITIALIZED)
				throw new IOException("Unable to initialize radio audio input")
			if (!running) return
			if (digiRig) AfskAudioRoutes.preferUsb(audioManager, mic)
			mic.startRecording()
			if (mic.getRecordingState != AudioRecord.RECORDSTATE_RECORDING)
				throw new IOException("Unable to start radio audio input")
			captureReady = true
			signalReady()

			val pcm = new Array[Short](block)
			var filled = 0
			while (running) {
				val frame = pending.getAndSet(null)
				if (frame != null) {
					try {
						val tx = modem.encode(frame)
						if (running) {
							mic.stop()
							try play(tx)
							finally {
								if (running) mic.startRecording()
							}
							// Drop any partial burst from before the radio was keyed.
							modem.reset()
							filled = 0
						}
					} catch {
						case NonFatal(e) => if (running) report(e)
					}
				} else {
					val count = mic.read(pcm, filled, block - filled)
					if (count < 0) throw new IOException("Radio audio read failed (" + count + ")")
					filled += count
					if (filled == block && running) {
						modem.receive(pcm)
						deliver(modem)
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
					if (modem != null) modem.close()
				}
			} finally {
				try ptt.foreach(_.stop())
				finally synchronized {
					running = false
					captureReady = false
					started.set(false)
					pending.set(null)
					worker = null
				}
			}
		}
	}

	private def deliver(modem: VoxPacketModem): Unit = {
		var frame = modem.nextPacket()
		while (running && frame != null) {
			try service.postSubmit(Parser.parseAX25(frame).toString().trim())
			catch {
				case NonFatal(e) => Log.w(tag, "Invalid AX.25 frame", e)
			}
			frame = modem.nextPacket()
		}
	}

	private def play(pcm: Array[Short]): Unit = {
		val track = new AudioTrack(AudioManager.STREAM_MUSIC, rate, output, encoding,
			pcm.length * 2, AudioTrack.MODE_STATIC)
		try {
			if (digiRig) AfskAudioRoutes.preferUsb(audioManager, track)
			if (track.write(pcm, 0, pcm.length) != pcm.length)
				throw new IOException("Unable to buffer " + name + " transmission")
			def playBuffered(): Unit = {
				track.play()
				try {
					val timeout = System.nanoTime() + pcm.length.toLong * 1000000000L / rate + 2000000000L
					while (running && track.getPlaybackHeadPosition < pcm.length && System.nanoTime() < timeout)
						Thread.sleep(10)
					if (running && track.getPlaybackHeadPosition < pcm.length)
						throw new IOException(name + " audio playback timed out")
				} finally track.stop()
			}
			ptt match {
				case Some(controller) => controller.transmit(running, leadMillis = 100)(playBuffered())
				case None => if (running) playBuffered()
			}
		} finally {
			track.release()
		}
	}

	private def report(error: Throwable): Unit = {
		Log.e(tag, name + " audio error", error)
		service.postAbort(name + ": " + error.getMessage)
	}
}
