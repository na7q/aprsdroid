package org.aprsdroid.app

import android.app.ActivityManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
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

class MapLibreMode : MapMode("maplibre", R.id.maplibre, "org.aprsdroid.app.MapLibreAct") {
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
    private val google = GoogleMapMode("google", R.id.normal, NORMAL_MAP_TYPE)
    private val satellite = GoogleMapMode("satellite", R.id.satellite, HYBRID_MAP_TYPE)
    private val osmMapLibre = MapMode("osm", R.id.mapsforge, "org.aprsdroid.app.MapLibreAct")
    private val osmLegacy = MapMode("osm", R.id.mapsforge, "org.aprsdroid.app.MapAct")

    @JvmStatic
    fun modes(context: Context): List<MapMode> = listOf(google, satellite,
        if (mapLibre.isAvailable(context)) osmMapLibre else osmLegacy, mapLibre)

    @JvmStatic
    fun defaultMapMode(context: Context, prefs: PrefsWrapper): MapMode {
        val tag = prefs.getString("mapmode", "google")
        val available = modes(context).filter { it.isAvailable(context) }
        return available.firstOrNull { it.tag == tag } ?: available.first()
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
        modes(context).firstOrNull { it.menuId == item.itemId }
}
