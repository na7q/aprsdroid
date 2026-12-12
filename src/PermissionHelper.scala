package org.aprsdroid.app

import android.app.Activity
import scala.collection.JavaConverters._

trait PermissionHelper extends Activity {
	def getActionName(action: Int): Int
	def onAllPermissionsGranted(action: Int): Unit
	def onPermissionsFailedCancel(action: Int): Unit

	def checkPermissions(permissions: Array[String], action: Int): Boolean = {
		val granted = PermissionRequests.request(this, permissions, action)
		if (granted) onAllPermissionsGranted(action)
		granted
	}

	abstract override def onRequestPermissionsResult(action: Int, permissions: Array[String], results: Array[Int]): Unit = {
		val denied = PermissionRequests.denied(permissions, results).asScala.toSet
		if (denied.isEmpty) onAllPermissionsGranted(action)
		else onPermissionsFailed(action, denied)
	}

	def onPermissionsFailed(action: Int, permissions: Set[String]): Unit = {
		PermissionRequests.showFailure(this, getActionName(action), permissions.asJava, new Runnable {
			override def run(): Unit = onPermissionsFailedCancel(action)
		})
	}
}
