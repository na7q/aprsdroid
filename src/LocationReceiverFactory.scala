package org.aprsdroid.app

import android.content.Intent

object LocationReceiverFactory {
	def apply[Result](loadResult: Intent => Result, finishResult: Result => Unit,
			cancelResult: Result => Unit): LocationReceiver2[Result] = {
		new LocationReceiver2(new LocationReceiver2.Loader[Result] {
			override def load(intent: Intent): Result = loadResult(intent)
			override def finish(result: Result): Unit = finishResult(result)
			override def cancel(result: Result): Unit = {
				if (cancelResult != null) cancelResult(result)
			}
		})
	}
}
