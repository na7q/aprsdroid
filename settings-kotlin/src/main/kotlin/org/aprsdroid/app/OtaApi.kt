package org.aprsdroid.app

import android.content.Context
import android.os.Handler
import android.os.Looper
import org.aprsdroid.app.settings.R
import org.json.JSONException
import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.text.ParseException
import java.text.SimpleDateFormat
import java.util.Locale
import java.util.TimeZone
import java.util.UUID
import java.util.concurrent.Executors

// The optional read-only API (https://aprsota.org/handbook/api): the live op
// list. Tokens are issued by the site's operator.
internal object OtaApi {
    private const val NOW_URL = "https://aprsota.org/api/v1/now"
    private const val POLL_MS = 60_000L
    private const val USER_ID = "ota_user_id"

    private val worker = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private var lastPoll = 0L
    private var etag: String? = null

    fun hasToken(store: OtaStore) = !store.settings.getString(OtaStore.API_TOKEN, "").isNullOrBlank()

    /** Fetches the ops on the air, at most once a minute. Call on the main thread. */
    fun refresh(context: Context, done: (String?) -> Unit) {
        val app = context.applicationContext
        val controller = OtaController.get(app)
        val token = controller.store.settings.getString(OtaStore.API_TOKEN, "").orEmpty().trim()
        val now = System.currentTimeMillis()
        if (token.isEmpty() || now - lastPoll < POLL_MS) return
        lastPoll = now
        // A random id with nothing personal in it, as the API asks.
        val user = controller.store.settings.getString(USER_ID, null) ?: UUID.randomUUID().toString().also {
            controller.store.settings.edit().putString(USER_ID, it).apply()
        }
        val previous = if (controller.ops.isEmpty()) null else etag
        worker.execute {
            var ops: List<OtaProtocol.Op>? = null
            var error: String? = null
            try {
                val connection = URL(NOW_URL).openConnection() as HttpURLConnection
                try {
                    connection.instanceFollowRedirects = false
                    connection.connectTimeout = 20_000
                    connection.readTimeout = 20_000
                    connection.setRequestProperty("Authorization", "Bearer $token")
                    connection.setRequestProperty("OTA-User", user)
                    previous?.let { connection.setRequestProperty("If-None-Match", it) }
                    when (connection.responseCode) {
                        200 -> {
                            etag = connection.getHeaderField("ETag")
                            ops = parse(connection.inputStream.bufferedReader().use { it.readText() })
                        }
                        304 -> Unit
                        401 -> error = app.getString(R.string.ota_api_refused)
                        else -> error = "aprsota.org: HTTP ${connection.responseCode}"
                    }
                } finally {
                    connection.disconnect()
                }
            } catch (failure: IOException) {
                error = "aprsota.org: ${failure.message}"
            } catch (failure: JSONException) {
                error = "aprsota.org: ${failure.message}"
            }
            main.post {
                ops?.let(controller::replaceOps)
                done(error)
            }
        }
    }

    private fun time(value: String): Long? = try {
        SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss'Z'", Locale.US)
            .apply { timeZone = TimeZone.getTimeZone("UTC") }.parse(value)?.time
    } catch (_: ParseException) {
        null
    }

    private fun parse(body: String): List<OtaProtocol.Op> {
        val list = JSONObject(body).getJSONArray("on_air")
        return (0 until list.length()).map { index ->
            val op = list.getJSONObject(index)
            fun string(name: String) = if (op.isNull(name)) "" else op.optString(name)
            fun number(name: String) = if (op.isNull(name)) null else op.optInt(name)
            OtaProtocol.Op(string("station"), string("grid"), time(string("expires_at")),
                string("description"), number("qsos"), number("points"))
        }
    }
}
