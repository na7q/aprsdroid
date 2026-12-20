package org.aprsdroid.app

import android.app.ListActivity
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.database.Cursor
import android.location.Location
import android.text.format.DateUtils
import android.view.View
import android.widget.SimpleCursorAdapter
import android.widget.TextView
import org.aprsdroid.app.StorageDatabase.Station
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
internal class StationListAdapter(private val owner: Context, private val prefs: PrefsWrapper,
                         private val myCall: String, private val targetCall: String, private val mode: Int,
                         private val openStationInfo: ((String) -> Unit)? = null) :
    SimpleCursorAdapter(owner, if (mode != SINGLE) R.layout.hub_station_row else R.layout.stationview, null,
        arrayOf(Station.CALL, Station.COMMENT, Station.QRG),
        intArrayOf(R.id.station_call, R.id.listmessage, R.id.station_qrg)),
    LocationReceiver2.Loader<StationListAdapter.Result> {

    private data class Position(val lat: Int, val lon: Int)

    @Volatile private var position: Position? = null
    private val database = StorageDatabase.open(owner)
    private val receiver = LocationReceiver2(this)
    private var destroyed = false
    class Query internal constructor(internal val search: String, internal val filter: HubFilter)
    data class Result(val query: Query, val cursor: Cursor, val weather: Map<String, HubWeather.Report> = emptyMap())
    @Volatile private var query = Query("", HubFilter.ALL)
    private var displayedFilter = HubFilter.ALL
    private var expandedWeatherCall: String? = null
    private var weatherReports = emptyMap<String, HubWeather.Report>()

    init {
        owner.registerAppReceiver(receiver, IntentFilter("org.aprsdroid.app.UPDATE"))
        reload()
    }

    override fun bindView(view: View, context: Context, cursor: Cursor) {
        if (mode == NEIGHBORS) {
            val recipient = cursor.getColumnIndex(HeardMessageFeed.RECIPIENT)
            view.findViewById<View>(R.id.station_symbol).visibility = if (recipient < 0) View.VISIBLE else View.GONE
            view.findViewById<View>(R.id.hub_message_icon).visibility = if (recipient < 0) View.GONE else View.VISIBLE
            if (recipient >= 0) {
                bindHeardPacket(view, context, cursor, cursor.getString(recipient))
                return
            }
        }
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
        if (mode != SINGLE) {
            bindStationRow(view, context, call, timestamp, symbol, comment, qrg,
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

    private fun bindStationRow(view: View, context: Context, call: String, timestamp: Long,
                           symbol: String?, comment: String?, qrg: String?, distance: String?,
                           speed: Double, course: Float, metric: Boolean) {
        view.setBackgroundColor(when {
            call == myCall -> 0xff1d3029.toInt()
            mode == SSIDS && call == targetCall -> 0xff233149.toInt()
            else -> 0
        })
        view.findViewById<TextView>(R.id.station_call).text = call
        view.findViewById<SymbolView>(R.id.station_symbol).setSymbol(
            symbol?.takeIf { it.length == 2 } ?: context.getString(R.string.default_symbol))
        val weatherRow = displayedFilter == HubFilter.WEATHER
        val weather = weatherReports[call]
        val readings = weather?.forHub(metric)
        view.findViewById<TextView>(R.id.hub_station_age).apply {
            text = ageText(weather?.time ?: timestamp)
            contentDescription = weather?.let { context.getString(R.string.hub_weather_age, text) }
        }
        view.findViewById<TextView>(R.id.station_distage).apply {
            text = distance.orEmpty()
            visibility = if (distance == null) View.GONE else View.VISIBLE
        }
        view.findViewById<TextView>(R.id.station_qrg).apply {
            val frequency = qrg.orEmpty()
            val tone = AprsPacket.parseAdvertisedTone(comment, frequency)
            text = when {
                frequency.isBlank() -> ""
                tone == null -> context.getString(R.string.hub_frequency_mhz, frequency)
                else -> context.getString(R.string.hub_frequency_with_tone, frequency, tone)
            }
            visibility = if (text.isBlank()) View.GONE else View.VISIBLE
        }
        val motion = listOfNotNull(
            if (speed <= 0) null else if (metric) context.getString(R.string.hub_speed_metric, speed * 1.60934)
                else context.getString(R.string.hub_speed_imperial, speed),
            course.takeIf { it > 0 }?.let { context.getString(R.string.hub_station_course, it) }
        )
        val expanded = weatherRow && expandedWeatherCall == call
        view.findViewById<TextView>(R.id.hub_weather_expand).apply {
            visibility = if (weatherRow) View.VISIBLE else View.GONE
            text = if (expanded) "▴" else "▾"
            contentDescription = context.getString(if (expanded) R.string.hub_weather_collapse else R.string.hub_weather_expand)
        }
        val weatherSummary = if (weatherRow && !expanded) readings?.summary(context, metric).orEmpty() else ""
        view.findViewById<TextView>(R.id.hub_station_motion).apply {
            textSize = if (weatherRow) 14f else 12f
            text = when {
                expanded -> readings?.details(context, metric).orEmpty()
                weatherRow -> weatherSummary
                else -> motion.joinToString("  ·  ")
            }
            visibility = if (text.isEmpty()) View.GONE else View.VISIBLE
        }
        view.findViewById<TextView>(R.id.listmessage).apply {
            text = if (!weatherRow || expanded || weatherSummary.isEmpty()) comment.orEmpty().trim() else ""
            visibility = if (text.isEmpty()) View.GONE else View.VISIBLE
        }
        view.findViewById<View>(R.id.hub_weather_station_info).apply {
            val action = openStationInfo
            visibility = if (expanded && action != null) View.VISIBLE else View.GONE
            setOnClickListener(if (expanded && action != null) View.OnClickListener { action(call) } else null)
        }
    }

    private fun bindHeardPacket(view: View, context: Context, cursor: Cursor, recipient: String?) {
        view.setBackgroundColor(0)
        val sender = cursor.getString(cursor.getColumnIndexOrThrow(Station.CALL))
        view.findViewById<TextView>(R.id.station_call).text =
            if (recipient == null) sender else context.getString(R.string.hub_heard_route, sender, recipient)
        view.findViewById<TextView>(R.id.hub_station_age).apply {
            text = ageText(cursor.getLong(cursor.getColumnIndexOrThrow(Station.TS)))
            contentDescription = null
        }
        view.findViewById<TextView>(R.id.listmessage).apply {
            text = cursor.getString(cursor.getColumnIndexOrThrow(Station.COMMENT))
            visibility = View.VISIBLE
        }
        view.findViewById<View>(R.id.station_distage).visibility = View.GONE
        view.findViewById<View>(R.id.station_qrg).visibility = View.GONE
        view.findViewById<View>(R.id.hub_station_motion).visibility = View.GONE
        view.findViewById<View>(R.id.hub_weather_expand).visibility = View.GONE
        view.findViewById<View>(R.id.hub_weather_station_info).visibility = View.GONE
    }

    private fun ageText(timestamp: Long) = DateUtils.getRelativeTimeSpanString(
        timestamp, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS, DateUtils.FORMAT_ABBREV_RELATIVE)

    override fun load(intent: Intent?): Result {
        val request = query
        val since = System.currentTimeMillis() - prefs.getShowAge()
        val statuses = request.filter == HubFilter.STATUSES
        if (statuses || request.filter == HubFilter.HEARD_MESSAGES) {
            return Result(request, HeardMessageFeed.load(database, myCall, since, request.search, statuses,
                statuses && prefs.getBoolean("sort_status_oldest", false)))
        }
        database.getStaPosition(myCall).use { cursor ->
            position = if (cursor.moveToFirst())
                Position(cursor.getInt(Station.COLUMN_LAT), cursor.getInt(Station.COLUMN_LON)) else null
        }
        val center = position ?: Position(0, 0)
        val weather = if (request.filter == HubFilter.WEATHER) HubWeather.load(database, since) else emptyMap()
        val cursor = when (mode) {
            SINGLE -> database.getStaPosition(targetCall)
            NEIGHBORS -> database.getNeighbors(myCall, center.lat, center.lon,
                since, "300", request.search, request.filter, weather.keys)
            SSIDS -> database.getAllSsids(targetCall)
            else -> error("Invalid station list mode $mode")
        }.apply { count }
        return Result(request, cursor, weather)
    }

    override fun finish(result: Result) {
        val (request, cursor, weather) = result
        if (destroyed || request !== query) {
            cursor.close()
            return
        }
        if ((owner as ListActivity).listView.hasTextFilter()) cursor.close()
        else {
            displayedFilter = request.filter
            weatherReports = weather
            changeCursor(cursor)
        }
        (owner as LoadingIndicator).onStopLoading()
    }

    override fun cancel(result: Result) = result.cursor.close()

    internal fun filter(search: String, filter: HubFilter) {
        if (search == query.search && filter == query.filter) return
        if (filter != query.filter) expandedWeatherCall = null
        query = Query(search, filter)
        reload()
    }

    internal fun toggleWeather(call: String): Boolean {
        if (displayedFilter != HubFilter.WEATHER) return false
        expandedWeatherCall = call.takeUnless { it == expandedWeatherCall }
        notifyDataSetChanged()
        return true
    }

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
