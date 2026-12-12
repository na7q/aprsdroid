package org.aprsdroid.app


import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.SharedPreferences
import android.hardware.usb.UsbManager
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.util.Log
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean
import scala.util.control.NonFatal

import com.felhr.usbserial._

object DigiRig {
	def deviceHandle(dev : UsbDevice) = {
		"usb_%04x_%04x_%s".format(dev.getVendorId(), dev.getProductId(), dev.getDeviceName())
	}

	def checkDeviceHandle(prefs : SharedPreferences, dev_p : android.os.Parcelable) : Boolean = {
		if (dev_p == null)
			return false
		val dev = dev_p.asInstanceOf[UsbDevice]
		val last_use = prefs.getString(deviceHandle(dev), null)
		if (last_use == null)
			return false
		prefs.edit().putString("proto", last_use)
			    .putString("link", "usb").commit()
		true
	}
}

class DigiRig(service: AprsService, prefs: PrefsWrapper) extends AfskUploader(service, prefs) {
	override val TAG = "APRSdroid.Digirig"
	private val ptt = new DigiRigPtt(service, prefs, () => signalReady())
	private val started = new AtomicBoolean(false)

	private def signalReady(): Unit = {
		if (audioRunning && ptt.isReady && (!use_bt || bluetoothReady)
			&& started.compareAndSet(false, true)) service.postPosterStarted()
	}

	override protected def onBluetoothReady(): Unit = signalReady()

	override def start(): Boolean = {
		if (!isCallsignAX25Valid()) return false
		super.start()
		ptt.start()
		false
	}

	override protected def withPtt(play: => Unit): Unit = ptt.transmit(audioRunning)(play)

	override def stop(): Unit = {
		try super.stop()
		finally ptt.stop()
	}
}

private[app] final class DigiRigPtt(service: AprsService, prefs: PrefsWrapper, onReady: () => Unit) {
	private val TAG = "APRSdroid.Digirig"
	private def log(message: String): Unit = {
		Log.i(TAG, message)
		service.postAddPost(StorageDatabase.Post.TYPE_INFO, R.string.post_info, message)
	}

	// USB stuff
	val USB_PERM_ACTION = service.getPackageName + ".DigiRig.PERM." + java.util.UUID.randomUUID()
	val ACTION_USB_DETACHED = "android.hardware.usb.action.USB_DEVICE_DETACHED"
	val pttTailTimeMS = prefs.getStringInt("ptt.tail", 200);

	val usbManager = service.getSystemService(Context.USB_SERVICE).asInstanceOf[UsbManager];
	var thread : UsbThread = null
	var dev : UsbDevice = null
	var con : UsbDeviceConnection = null
	@volatile var ser : UsbSerialInterface = null
	@volatile var alreadyRunning = false
	private val serialLock = new Object

	val intent = new Intent(USB_PERM_ACTION).setPackage(service.getPackageName)
	val pendingIntent = PendingIntent.getBroadcast(service, 0, intent, PendingIntent.FLAG_MUTABLE)

	val receiver = new BroadcastReceiver() {
		override def onReceive(ctx: Context, i: Intent) {
			Log.d(TAG, "onReceive: " + i)
			if (i.getAction() == ACTION_USB_DETACHED) {
				if (dev != i.getParcelableExtra[UsbDevice](UsbManager.EXTRA_DEVICE)) return
				log("USB device detached.")
				ctx.stopService(AprsService.intent(ctx, AprsService.SERVICE))
				return
			}
			if (!alreadyRunning || thread != null || dev != i.getParcelableExtra[UsbDevice](UsbManager.EXTRA_DEVICE)) return
			val granted = i.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)
			if (!granted) {
				service.postAbort(service.getString(R.string.p_serial_noperm))
				return
			}
			log("Obtained USB permissions.")
			thread = new UsbThread()
			thread.start()
		}
	}

	def isReady: Boolean = ser != null

	def start(): Unit = {
		val filter = new IntentFilter(USB_PERM_ACTION)
		filter.addAction(ACTION_USB_DETACHED)
		service.registerReceiver(receiver, filter)
		alreadyRunning = true
		requestPermissions()
	}

	def requestPermissions() {
		Log.d(TAG, "Digirig.requestPermissions");
		val dl = usbManager.getDeviceList();
		import scala.collection.JavaConversions._
		for ((name, dev) <- dl) {
			val deviceVID = dev.getVendorId()
			val devicePID = dev.getProductId()
			if (UsbSerialDevice.isSupported(dev)) {
				// this is not a USB Hub
				log("Found USB device %04x:%04x, requesting permissions.".format(deviceVID, devicePID))
				this.dev = dev
				usbManager.requestPermission(dev, pendingIntent)
				return
			} else
				log("Unsupported USB device %04x:%04x.".format(deviceVID, devicePID))
		}
		service.postAbort(service.getString(R.string.p_serial_notfound))
	}

	def transmit(running: => Boolean, leadMillis: Int = 0)(play: => Unit): Unit = {
		val port = serialLock.synchronized {
			val current = ser
			if (!running || current == null) throw new IOException("DigiRig is not ready")
			try current.setRTS(true)
			catch {
				case NonFatal(e) =>
					current.setRTS(false)
					throw e
			}
			current
		}
		try {
			if (leadMillis > 0) Thread.sleep(leadMillis)
			if (!running) throw new IOException("DigiRig transmission stopped")
			play
			if (running) Thread.sleep(math.max(0, pttTailTimeMS))
		} finally serialLock.synchronized {
			if (ser eq port) port.setRTS(false)
		}
	}

	def stop(): Unit = {
		if (alreadyRunning) {
			alreadyRunning = false
			try service.unregisterReceiver(receiver)
			catch { case _: IllegalArgumentException => () }
		}
		serialLock.synchronized {
			try {
				if (ser != null) {
					val port = ser
					ser = null
					try port.setRTS(false)
					finally port.close()
				}
			} finally {
				if (con != null) {
					con.close()
					con = null
				}
			}
		}
	}

	class UsbThread() extends Thread("APRSdroid USB connection") {
		override def run(): Unit = serialLock.synchronized {
			if (!alreadyRunning) return
			val connection = usbManager.openDevice(dev)
			if (connection == null) {
				service.postAbort(service.getString(R.string.p_serial_noperm))
				return
			}
			val port = UsbSerialDevice.createUsbSerialDevice(dev, connection)
			if (port == null || !port.syncOpen()) {
				connection.close()
				service.postAbort(service.getString(R.string.p_serial_unsupported))
				return
			}
			con = connection
			val baudrate = prefs.getStringInt("baudrate", 115200)
			port.setBaudRate(baudrate)
			port.setDataBits(UsbSerialInterface.DATA_BITS_8)
			port.setStopBits(UsbSerialInterface.STOP_BITS_1)
			port.setParity(UsbSerialInterface.PARITY_NONE)
			port.setFlowControl(UsbSerialInterface.FLOW_CONTROL_OFF)
			port.setRTS(false)
			ser = port
			prefs.prefs.edit().putString(UsbDevicePreferences.key(dev), prefs.getString("proto", "afsk")).commit()
			log("Opened " + port.getClass.getSimpleName() + " at " + baudrate + "bd")
			onReady()
		}
	}
}
