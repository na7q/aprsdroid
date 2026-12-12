package org.aprsdroid.app

import android.util.Log
import com.jazzido.PacketDroid.AudioBufferProcessor

class AfskInWrapper(hq: Boolean, au: AfskUploader, inType: Int, samplerate: Int) {
	private val legacy = if (hq) None else {
		try Some(new AudioBufferProcessor(au))
		catch {
			case e: LinkageError =>
				Log.w(au.TAG, "Native AFSK decoder unavailable, using the Java decoder", e)
				None
		}
	}
	private val javaDecoder = if (legacy.isEmpty) Some(new AfskDemodulator(au, inType, samplerate)) else None

	def start(): Unit = legacy match {
		case Some(processor) => processor.start()
		case None => javaDecoder.foreach(_.start())
	}

	def close(): Unit = legacy match {
		case Some(processor) => processor.stopRecording()
		case None => javaDecoder.foreach(_.close())
	}
}
