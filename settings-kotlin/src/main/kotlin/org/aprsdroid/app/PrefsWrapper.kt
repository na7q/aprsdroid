package org.aprsdroid.app

import android.content.Context
import android.content.SharedPreferences
import android.location.LocationManager
import android.media.AudioManager
import android.os.Build
import android.preference.PreferenceManager
import android.util.Log
import java.util.Locale
import org.aprsdroid.app.settings.R

internal fun SharedPreferences.groupDuplicateFilter(): String {
    val legacyDefault = if (getBoolean("p.group_use_message_duplicate_filter", false)) "messaging" else "rolling"
    return getString("p.group_duplicate_filter", null) ?: legacyDefault
}

internal fun SharedPreferences.bulletinDuplicateWindowMs(): Long {
    val minutes = when (getString("p.bulletin_duplicate_filter", "30")) {
        "off" -> 0
        "60" -> 60
        "120" -> 120
        "240" -> 240
        "360" -> 360
        else -> 30
    }
    return minutes * 60_000L
}

@Suppress("DEPRECATION")
class PrefsWrapper(private val context: Context) {
    @JvmField
    val prefs = PreferenceManager.getDefaultSharedPreferences(context)

    fun getString(key: String, defaultValue: String?): String? = prefs.getString(key, defaultValue)
    fun getBoolean(key: String, defaultValue: Boolean): Boolean = prefs.getBoolean(key, defaultValue)

    fun getTilePath(): String {
        val defaultPath = "/sdcard/map.mbtiles"
        val path = prefs.getString("tilepath", defaultPath)
        return if (path == null || path.trim { it <= ' ' }.isEmpty()) defaultPath else path
    }

    fun isIgateEnabled() = getBoolean("p.igating", false)
    fun isDigipeaterEnabled() = getBoolean("p.digipeating", false)
    fun isRegenerateEnabled() = getBoolean("p.regenerate", false)
    fun isAckDupeEnabled() = getBoolean("p.ackdupetoggle", false)
    fun isMsgDupeEnabled() = getBoolean("p.msgdupetoggle", false)
    fun isMetric() = getString("p.units", "1") == "1"
    fun isOfflineMap() = getBoolean("p.offlinemap", false)

    fun getStringInt(key: String, defaultValue: Int): Int =
        runCatching { prefs.getString(key, null)?.trim { it <= ' ' }?.toInt() }
            .getOrNull() ?: defaultValue

    fun getStringFloat(key: String, defaultValue: Float): Float =
        runCatching { prefs.getString(key, null)?.trim { it <= ' ' }?.toFloat() }
            .getOrNull() ?: defaultValue

    fun getCallsign(): String =
        prefs.getString("callsign", "")!!.trim { it <= ' ' }.toUpperCase(Locale.getDefault())

    fun getPasscode(): String? = getString("passcode", "").let { if (it == "") "-1" else it }
    fun getSsid(): String? = getString("ssid", "10")
    fun getCallSsid(): String = AprsPacket.formatCallSsid(getCallsign(), getSsid())

    fun toggleBoolean(name: String, defaultValue: Boolean): Boolean {
        val enabled = !prefs.getBoolean(name, defaultValue)
        Log.d("toggleBoolean", "$name=$enabled")
        return setBoolean(name, enabled)
    }

    fun setBoolean(name: String, value: Boolean): Boolean {
        prefs.edit().putBoolean(name, value).commit()
        return value
    }

    fun set(name: String, value: String?): String? {
        prefs.edit().putString(name, value).commit()
        return value
    }

    fun getShowObjects() = getBoolean("show_objects", true)
    fun getShowSatellite() = getBoolean("show_satellite", false)
    fun getShowAge() = getStringInt("show_age", 30) * 60L * 1000
    fun getSortByHubDistance() = getBoolean("sort_by_hub_distance", false)

    fun getListItemIndex(key: String, defaultValue: String, values: Int): Int =
        context.resources.getStringArray(values).indexOf(getString(key, defaultValue))

    fun getListItemName(key: String, defaultValue: String, values: Int, names: Int): String {
        val index = getListItemIndex(key, defaultValue, values)
        return if (index < 0) "<not in list>" else context.resources.getStringArray(names)[index]
    }

    fun getLocationSourceName(): String = getListItemName("loc_source", "smartbeaconing",
        R.array.p_locsource_ev, R.array.p_locsource_e)

    fun getBackendName(): String {
        val protocol = getListItemName("proto", ConnectionTypes.DEFAULT_PROTOCOL,
            R.array.p_conntype_ev, R.array.p_conntype_e)
        val link = ConnectionTypes.linkPreference(getProto())
        val transport = when (link) {
            "afsk" -> getListItemName(link, ConnectionTypes.DEFAULT_CONNECTION,
                R.array.p_afsk_ev, R.array.p_afsk_e)
            "varahf.ptt" -> getListItemName(link, "vox", R.array.p_varahf_ptt_ev, R.array.p_varahf_ptt_e)
            "afsk300.ptt" ->
                getListItemName(link, "vox", R.array.p_hf_ptt_ev, R.array.p_hf_ptt_e)
            "aprsis" -> getListItemName(link, ConnectionTypes.DEFAULT_CONNECTION,
                R.array.p_aprsis_ev, R.array.p_aprsis_e)
            "link" -> if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
                getListItemName(link, ConnectionTypes.DEFAULT_CONNECTION,
                    R.array.p_link_ev, R.array.p_link_e)
            } else {
                getListItemName(link, ConnectionTypes.DEFAULT_CONNECTION,
                    R.array.p_link_ble_ev, R.array.p_link_ble_e)
            }
            else -> return protocol
        }
        return "$protocol, $transport"
    }

    fun getVersion(): String =
        context.getString(R.string.build_version).split(' ').take(2).joinToString(" ")

    fun getLoginString(): String =
        AprsPacket.formatLogin(getCallsign(), getSsid(), getPasscode() ?: "null", getVersion())

    fun getFilterString(service: Context): String {
        val distance = getStringInt("tcp.filterdist", 50)
        val filter = getString("tcp.filter", "")
        val lastLocation = try {
            val manager = service.getSystemService(Context.LOCATION_SERVICE) as LocationManager
            val provider = requireNotNull(PeriodicGPS.bestProvider(manager))
            AprsPacket.formatRangeFilter(manager.getLastKnownLocation(provider), distance)
        } catch (error: IllegalArgumentException) {
            ""
        }
        val bulletinFilter = if (getBoolean(MessageBulletins.APRS_IS_PREFERENCE, false)) " g/BLN*" else ""
        val groups = MessageGroups.filter(this) + bulletinFilter
        return if (distance == 0) " filter $filter $lastLocation$groups" else
            " filter m/$distance $filter $lastLocation$groups"
    }

    fun getProto() = getString("proto", ConnectionTypes.DEFAULT_PROTOCOL)
    fun getAfskHQ() = getBoolean("afsk.hqdemod", true)
    fun getAfskRTS() = getBoolean("afsk.ptt", false)
    fun getPTTPort() = getString("afsk.pttport", "")
    fun getAfskBluetooth() = getBoolean("afsk.btsco", false) && getAfskHQ()
    fun getAfskOutput() = if (getAfskBluetooth()) AudioManager.STREAM_VOICE_CALL else getStringInt("afsk.output", 0)
}

object ConnectionTypes {
    const val DEFAULT_CONNECTION = "tcp"
    const val DEFAULT_LINK = "tcpip"
    const val DEFAULT_PROTOCOL = "aprsis"

    @JvmStatic
    fun linkPreference(protocol: String?): String =
        when (protocol) {
            "afsk" -> "afsk"
            "afsk300" -> "afsk300.ptt"
            "varahf" -> "varahf.ptt"
            "kiss", "tnc2", "kenwood" -> "link"
            else -> "aprsis"
        }
}
