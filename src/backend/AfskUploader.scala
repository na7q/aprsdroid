package org.aprsdroid.app

import _root_.android.content.{BroadcastReceiver, Context, Intent, IntentFilter}
import _root_.android.media.{AudioFormat, AudioManager, AudioTrack}
import _root_.android.util.Log
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean
import _root_.net.ab0oo.aprs.parser.{APRSPacket, Digipeater, Parser}
import com.nogy.afu.soundmodem.{Message, APRSFrame, AfskEncoder}

import com.jazzido.PacketDroid.PacketCallback
import sivantoledo.ax25.PacketHandler

class AfskUploader(service : AprsService, prefs : PrefsWrapper) extends AprsBackend(prefs)
		with PacketHandler with PacketCallback {
	val TAG = "APRSdroid.Afsk"
	// frame prefix: bytes = milliseconds * baudrate / 8 / 1000
	var FrameLength = prefs.getStringInt("afsk.prefix", 200)*1200/8/1000
	var Digis = prefs.getString("digi_path", "WIDE1-1")
	val use_hq = prefs.getAfskHQ()
	val use_bt = prefs.getAfskBluetooth()
	val samplerate = if (use_bt) 16000 else 22050
	val out_type = prefs.getAfskOutput()
	private[app] val audioManager = service.getSystemService(Context.AUDIO_SERVICE).asInstanceOf[AudioManager]
	val aw = new AfskInWrapper(use_hq, this, AfskAudioRoutes.inputSource(use_bt), samplerate / 2)
	private val transmitting = new AtomicBoolean(false)
	@volatile protected var audioRunning = false
	@volatile protected var bluetoothReady = false

	protected def onBluetoothReady(): Unit = service.postPosterStarted()
	protected def withPtt(play: => Unit): Unit = play

	val btScoReceiver = new BroadcastReceiver() {
		override def onReceive(ctx : Context, i : Intent) {
			val state = i.getIntExtra(AudioManager.EXTRA_SCO_AUDIO_STATE, -1)
			Log.d(TAG, "AudioManager SCO event: " + state)
			if (audioRunning && state == AudioManager.SCO_AUDIO_STATE_CONNECTED) {
				// we are connected, perform actual start
				log(service.getString(R.string.afsk_info_sco_est))
				bluetoothReady = true
				aw.start()
				service.unregisterReceiver(this)
				onBluetoothReady()
			}
		}
	}

	def isCallsignAX25Valid() : Boolean = {
		if (prefs.getCallsign().length() > 6) {
			service.postAbort(service.getString(R.string.e_toolong_callsign))
			false
		} else
			true
	}

	def start() : Boolean = {
		if (!isCallsignAX25Valid())
			return false
		audioRunning = true
		if (use_bt) {
			log(service.getString(R.string.afsk_info_sco_req))
			service.registerReceiver(btScoReceiver, new IntentFilter(AudioManager.ACTION_SCO_AUDIO_STATE_CHANGED))
			audioManager.startBluetoothSco()
			false
		} else {
			aw.start()
			true
		}
	}

	def sendMessage(msg: Message): Boolean = {
		if (!audioRunning || (use_bt && !bluetoothReady))
			throw new IOException("AFSK audio is stopped or waiting for Bluetooth")
		if (!transmitting.compareAndSet(false, true)) return false
		try {
			val usb = !use_bt && AfskAudioRoutes.hasUsbOutput(audioManager)
			// The legacy default uses a call stream, which can stay on the handset instead of USB.
			val stream = if (usb && out_type == AudioManager.STREAM_VOICE_CALL)
				AudioManager.STREAM_MUSIC else out_type
			val nativeRate = AudioTrack.getNativeOutputSampleRate(stream)
			val rate = if (use_bt) samplerate else if (nativeRate > 0) nativeRate else 48000
			val pcm = AfskEncoder.encodeMessagePCM(msg, rate)
			val track = new AudioTrack(stream, rate, AudioFormat.CHANNEL_OUT_MONO,
				AudioFormat.ENCODING_PCM_16BIT, pcm.length * 2, AudioTrack.MODE_STATIC)
			try {
				if (track.getState == AudioTrack.STATE_UNINITIALIZED)
					throw new IOException("Unable to initialize AFSK playback")
				if (usb) AfskAudioRoutes.preferUsb(audioManager, track)
				val written = track.write(pcm, 0, pcm.length)
				if (written != pcm.length || track.getState != AudioTrack.STATE_INITIALIZED)
					throw new IOException("AFSK playback buffered " + written + " of " + pcm.length + " samples")
				withPtt {
					if (!audioRunning) throw new IOException("AFSK playback stopped")
					track.play()
					try {
						val timeout = System.nanoTime() + pcm.length.toLong * 1000000000L / rate + 2000000000L
						var route = "unavailable"
						while (audioRunning && track.getPlaybackHeadPosition < pcm.length && System.nanoTime() < timeout) {
							if (route == "unavailable") route = AfskAudioRoutes.output(track)
							Thread.sleep(10)
						}
						Log.i(TAG, "AFSK output at " + rate + " Hz via " + route)
						if (!audioRunning) throw new IOException("AFSK playback stopped")
						if (track.getPlaybackHeadPosition < pcm.length)
							throw new IOException("AFSK playback timed out")
					} finally track.stop()
				}
				true
			} finally track.release()
		} finally transmitting.set(false)
	}

	def update(packet : APRSPacket) : String = {
		// Need to "parse" the packet in order to replace the Digipeaters		
		val digipathlist = if (packet.getDigiString().nonEmpty) packet.getDigiString().substring(1) else ""
		packet.setDigipeaters(Digipeater.parseList(digipathlist, true))
		val from = packet.getSourceCall()
		val to = packet.getDestinationCall()
		val data = packet.getAprsInformation().toString()
		val msg = new APRSFrame(from,to,digipathlist,data,FrameLength).getMessage()
		Log.d(TAG, "update(): From: " + from +" To: "+ to +" Via: " + digipathlist + " telling " + data)
		if (sendMessage(msg))
			"AFSK OK"
		else
			"AFSK busy"
	}

	def stop() {
		audioRunning = false
		aw.close()
		if (use_bt) {
			service.getSystemService(Context.AUDIO_SERVICE)
				.asInstanceOf[AudioManager].stopBluetoothSco()
			try {
				service.unregisterReceiver(btScoReceiver)
			} catch {
				case e : RuntimeException => // ignore, receiver already unregistered
			}
		}
	}

	def received(data : Array[Byte]) = handlePacket(data)

	def handlePacket(data : Array[Byte]) {
		try {
			service.postSubmit(Parser.parseAX25(data).toString().trim())
		} catch {
			case e : Exception =>
				Log.e(TAG, "bad packet: %s".format(data.map("%02x".format(_)).mkString(" "))); e.printStackTrace()
		}
	}

	def peak(peak_value : Short) = notifyMicLevel(peak_value / 330)

	def notifyMicLevel(level : Int) {
		val i = new Intent(AprsService.MICLEVEL)
		i.putExtra("level", level)
		service.sendBroadcast(i)
	}

	def log(s : String) {
		Log.i(TAG, s)
		service.postAddPost(StorageDatabase.Post.TYPE_INFO, R.string.post_info, s)
	}

	def postAbort(s : String) {
		service.postAbort(s)
	}
}
