package org.aprsdroid.app

import android.app.ListActivity
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.database.Cursor
import android.location.Location
import android.text.format.DateUtils
import android.view.View
import android.widget.FilterQueryProvider
import android.widget.SimpleCursorAdapter
import android.widget.TextView
import org.aprsdroid.app.StorageDatabase.Station
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class StationListAdapter(private val owner: Context, private val prefs: PrefsWrapper,
                         private val myCall: String, private val targetCall: String, private val mode: Int) :
    SimpleCursorAdapter(owner, if (mode == NEIGHBORS) R.layout.hub_station_row else R.layout.stationview, null,
        arrayOf(Station.CALL, Station.COMMENT, Station.QRG),
        intArrayOf(R.id.station_call, R.id.listmessage, R.id.station_qrg)),
    LocationReceiver2.Loader<Cursor> {

    private data class Position(val lat: Int, val lon: Int)

    @Volatile private var position: Position? = null
    private val database = StorageDatabase.open(owner)
    private val receiver = LocationReceiver2(this)
    private var destroyed = false

    init {
        if (mode == NEIGHBORS) filterQueryProvider = FilterQueryProvider { constraint ->
            val center = position ?: Position(0, 0)
            val since = System.currentTimeMillis() - prefs.getShowAge()
            if (constraint.isNullOrEmpty()) database.getNeighbors(myCall, center.lat, center.lon, since, "300")
            else database.getNeighborsLike("$constraint%", center.lat, center.lon, since, "300")
        }
        owner.registerReceiver(receiver, IntentFilter("org.aprsdroid.app.UPDATE"))
        reload()
    }

    override fun bindView(view: View, context: Context, cursor: Cursor) {
        val call = cursor.getString(Station.COLUMN_CALL)
        val timestamp = cursor.getLong(Station.COLUMN_TS)
        val qrg = cursor.getString(Station.COLUMN_QRG)
        val symbol = cursor.getString(Station.COLUMN_SYMBOL)
        val speed = cursor.getFloat(Station.COLUMN_SPEED) * 1.15078
        val course = cursor.getFloat(Station.COLUMN_COURSE)
        val comment = cursor.getString(Station.COLUMN_COMMENT)

        val localPosition = position
        val center = localPosition ?: Position(0, 0)
        val result = FloatArray(2)
        Location.distanceBetween(center.lat / COORDINATES, center.lon / COORDINATES,
            cursor.getInt(Station.COLUMN_LAT) / COORDINATES,
            cursor.getInt(Station.COLUMN_LON) / COORDINATES, result)
        val metric = prefs.isMetric()
        val kilometers = result[0] / 1000.0
        val distance = if (metric) kilometers else kilometers * 0.621371
        val unit = if (metric) "km" else "mi"
        val bearing = BEARINGS[((result[1].toInt() + 22 + 720) % 360) / 45]
        val distanceText = "%1.1f %s %s".format(distance, unit, bearing)
        if (mode == NEIGHBORS) {
            bindHubRow(view, context, call, timestamp, symbol, comment, qrg,
                distanceText.takeIf { localPosition != null }, speed, course, metric)
            return
        }

        view.setBackgroundColor(when (call) {
            myCall -> 0x4020ff20
            targetCall -> 0x402020ff
            else -> 0
        })

        val color = ageColor(timestamp)
        val distanceView = view.findViewById(R.id.station_distage) as TextView
        distanceView.setTextColor(color)
        (view.findViewById(R.id.station_call) as TextView).setTextColor(color)
        (view.findViewById(R.id.station_qrg) as TextView).apply {
            setTextColor(color)
            visibility = if (qrg.isNullOrEmpty()) View.GONE else View.VISIBLE
        }

        val age = DateUtils.getRelativeTimeSpanString(context, timestamp)
        distanceView.text = "$distanceText\n$age"
        (view.findViewById(R.id.station_symbol) as SymbolView).setSymbol(symbol)
        (view.findViewById(R.id.listmessage) as TextView).apply {
            visibility = if (comment == null || comment.trim { it <= ' ' }.isEmpty()) View.GONE else View.VISIBLE
        }
        (view.findViewById(R.id.station_speed) as TextView).apply {
            visibility = if (speed > 0) View.VISIBLE else View.GONE
            if (speed > 0) text = if (metric) "Speed: %.1fkmh".format(speed * 1.60934)
                else "Speed: %.1fmph".format(speed)
        }
        (view.findViewById(R.id.station_course) as TextView).apply {
            visibility = if (course > 0) View.VISIBLE else View.GONE
            if (course > 0) text = "Course: %.1f°".format(course)
        }
        super.bindView(view, context, cursor)
    }

    private fun bindHubRow(view: View, context: Context, call: String, timestamp: Long,
                           symbol: String?, comment: String?, qrg: String?, distance: String?,
                           speed: Double, course: Float, metric: Boolean) {
        view.setBackgroundColor(if (call == myCall) 0xff12231e.toInt() else 0)
        view.findViewById<TextView>(R.id.station_call).text = call
        view.findViewById<SymbolView>(R.id.station_symbol).setSymbol(
            symbol?.takeIf { it.length == 2 } ?: context.getString(R.string.default_symbol))
        view.findViewById<TextView>(R.id.hub_station_age).text =
            DateUtils.getRelativeTimeSpanString(timestamp, System.currentTimeMillis(),
                DateUtils.MINUTE_IN_MILLIS, DateUtils.FORMAT_ABBREV_RELATIVE)
        val details = listOfNotNull(
            distance,
            qrg?.takeIf { it.isNotBlank() },
            if (speed <= 0) null else if (metric) context.getString(R.string.hub_speed_metric, speed * 1.60934)
                else context.getString(R.string.hub_speed_imperial, speed),
            course.takeIf { it > 0 }?.let { context.getString(R.string.hub_station_course, it) }
        )
        view.findViewById<TextView>(R.id.station_distage).apply {
            text = details.joinToString("  ·  ")
            visibility = if (details.isEmpty()) View.GONE else View.VISIBLE
        }
        view.findViewById<TextView>(R.id.listmessage).apply {
            text = comment.orEmpty().trim()
            visibility = if (text.isEmpty()) View.GONE else View.VISIBLE
        }
    }

    override fun load(intent: Intent?): Cursor {
        database.getStaPosition(myCall).use { cursor ->
            position = if (cursor.moveToFirst())
                Position(cursor.getInt(Station.COLUMN_LAT), cursor.getInt(Station.COLUMN_LON)) else null
        }
        val center = position ?: Position(0, 0)
        return when (mode) {
            SINGLE -> database.getStaPosition(targetCall)
            NEIGHBORS -> database.getNeighbors(myCall, center.lat, center.lon,
                System.currentTimeMillis() - prefs.getShowAge(), "300")
            SSIDS -> database.getAllSsids(targetCall)
            else -> error("Invalid station list mode $mode")
        }.apply { count }
    }

    override fun finish(result: Cursor) {
        if (destroyed) {
            result.close()
            return
        }
        if ((owner as ListActivity).listView.hasTextFilter()) result.close()
        else changeCursor(result)
        (owner as LoadingIndicator).onStopLoading()
    }

    override fun cancel(result: Cursor) = result.close()
    fun reload() = receiver.startTask(null)

    fun onDestroy() {
        destroyed = true
        owner.unregisterReceiver(receiver)
        changeCursor(null)
    }

    private fun ageColor(timestamp: Long): Int {
        val factor = (System.currentTimeMillis() - timestamp).coerceAtMost(MAX_AGE.toLong()).toInt()
        var color = 0
        for (index in BRIGHT.indices) {
            color = color * 256 + BRIGHT[index] - (BRIGHT[index] - DARK[index]) * factor / MAX_AGE
        }
        return color
    }

    companion object {
        const val SINGLE = 0
        const val NEIGHBORS = 1
        const val SSIDS = 2
        private const val COORDINATES = 1_000_000.0
        private const val MAX_AGE = 30 * 60 * 1000
        private val BRIGHT = intArrayOf(0xff, 0xff, 0xff, 0xe8)
        private val DARK = intArrayOf(0xff, 0x80, 0x80, 0x50)
        private val BEARINGS = arrayOf("N", "NE", "E", "SE", "S", "SW", "W", "NW")
    }
}
