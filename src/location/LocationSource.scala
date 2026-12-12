package org.aprsdroid.app

import android.Manifest

object LocationSource {
	val DEFAULT_CONNTYPE = "smartbeaconing"

	def instanciateLocation(service: AprsService, prefs: PrefsWrapper): LocationTracker = {
		val host = new LocationTrackingHost {
			override def getContext(): android.content.Context = service
			override def getHandler(): android.os.Handler = service.handler
			override def getRunning(): Boolean = AprsService.running
			override def getString(key: String, defaultValue: String): String =
				prefs.getString(key, defaultValue)
			override def getInt(key: String, defaultValue: Int): Int =
				prefs.getStringInt(key, defaultValue)
			override def getFloat(key: String, defaultValue: Float): Float =
				prefs.getStringFloat(key, defaultValue)
			override def getBoolean(key: String, defaultValue: Boolean): Boolean =
				prefs.getBoolean(key, defaultValue)
			override def postLocation(location: android.location.Location): Unit = service.postLocation(location)
			override def postAbort(message: String): Unit = service.postAbort(message)
		}
		prefs.getString("loc_source", DEFAULT_CONNTYPE) match {
			case "smartbeaconing" => new SmartBeaconing(host)
			case "periodic" => new PeriodicGPS(host)
			case "manual" => new FixedPosition(host)
		}
	}

	def instanciatePrefsAct(prefs : PrefsWrapper) = {
		val isMetric = prefs.getString("p.units", "1") == "1"
		prefs.getString("loc_source", DEFAULT_CONNTYPE) match {
			case "smartbeaconing" => if (isMetric) R.xml.location_smartbeaconing else R.xml.location_smartbeaconing_imperial
			case "periodic" => if (isMetric) R.xml.location_periodic else R.xml.location_periodic_imperial
			case "manual" => R.xml.location_manual
		}
	}
	def getPermissions(prefs : PrefsWrapper) = {
		prefs.getString("loc_source", DEFAULT_CONNTYPE) match {
			case "smartbeaconing" => Set(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION)
			case "periodic" => Set(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION)
			case "manual" => Set()
		}
	}
}
