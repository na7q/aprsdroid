package org.aprsdroid.app

import android.app.ActivityManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.util.Log
import android.view.MenuItem
import org.aprsdroid.app.settings.R

open class MapMode(
    @JvmField val tag: String,
    @JvmField val menuId: Int,
    @JvmField val activityClassName: String
) {
    open fun isAvailable(context: Context): Boolean = true

    fun intent(context: Context): Intent = Intent().setClassName(context, activityClassName)
}

class GoogleMapMode(tag: String, menuId: Int, @JvmField val mapType: Int) :
    MapMode(tag, menuId, "org.aprsdroid.app.GoogleMapAct") {
    override fun isAvailable(context: Context): Boolean = try {
        context.packageManager.getPackageInfo("com.google.android.gms", 0)
        true
    } catch (error: PackageManager.NameNotFoundException) {
        false
    }
}

class MapLibreMode(tag: String = "maplibre", menuId: Int = R.id.maplibre) :
    MapMode(tag, menuId, "org.aprsdroid.app.MapLibreAct") {
    override fun isAvailable(context: Context): Boolean {
        val manager = context.getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager
        return Build.VERSION.SDK_INT >= 21 && manager != null &&
            manager.deviceConfigurationInfo.reqGlEsVersion >= 0x00030000
    }
}

object MapModes {
    private const val NORMAL_MAP_TYPE = 1
    private const val HYBRID_MAP_TYPE = 4
    private val mapLibre = MapLibreMode()
    private val openStreetMap = MapLibreMode("osm", R.id.openstreetmap)
    private val google = GoogleMapMode("google", R.id.normal, NORMAL_MAP_TYPE)
    private val satellite = GoogleMapMode("satellite", R.id.satellite, HYBRID_MAP_TYPE)

    @JvmStatic
    fun modes(): List<MapMode> = listOf(google, satellite, openStreetMap, mapLibre)

    private const val GMAPS_KEY_META = "com.google.android.geo.API_KEY"

    // Override the manifest's Google Maps API key with the user's own
    // ("gmaps_api_key" preference). The Maps SDK reads the key when it first
    // initializes, so this must run before any map view is created; changing
    // the key later needs an app restart.
    @JvmStatic
    fun applyGoogleMapsKey(context: Context) {
        try {
            val key = PrefsWrapper(context).getString("gmaps_api_key", "")?.trim().orEmpty()
            if (key.isEmpty()) return
            context.packageManager
                .getApplicationInfo(context.packageName, PackageManager.GET_META_DATA)
                .metaData?.putString(GMAPS_KEY_META, key)
            context.applicationInfo.metaData?.putString(GMAPS_KEY_META, key)
        } catch (error: Exception) {
            Log.w("MapModes", "Cannot apply the Google Maps API key", error)
        }
    }

    @JvmStatic
    fun defaultMapMode(context: Context, prefs: PrefsWrapper): MapMode {
        val tag = prefs.getString("mapmode", "google")
        val available = modes().filter { it.isAvailable(context) }
        return available.firstOrNull { it.tag == tag } ?: available.firstOrNull() ?: mapLibre
    }

    @JvmStatic
    fun startMap(context: Context, prefs: PrefsWrapper, targetCall: String?) {
        val intent = defaultMapMode(context, prefs).intent(context)
        if (targetCall.isNullOrEmpty()) intent.addFlags(Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)
        else intent.data = Uri.parse(targetCall)
        context.startActivity(intent)
    }

    @JvmStatic
    fun setDefault(prefs: PrefsWrapper, tag: String) {
        prefs.set("mapmode", tag)
    }

    @JvmStatic
    fun fromMenuItem(context: Context, item: MenuItem): MapMode? =
        modes().firstOrNull { it.menuId == item.itemId }
}
