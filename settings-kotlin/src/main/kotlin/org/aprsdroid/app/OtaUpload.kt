package org.aprsdroid.app

import android.content.Context
import android.os.Handler
import android.os.Looper
import org.aprsdroid.app.OtaLogbook.Outcome
import org.aprsdroid.app.OtaLogbook.Reply
import org.aprsdroid.app.settings.R
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.security.MessageDigest
import java.util.Locale
import java.util.concurrent.Executors

// Manual logbook uploads to QRZ and eQSL, one record per request.
internal object OtaUpload {
    enum class Service(val title: String) { QRZ("QRZ"), EQSL("eQSL") }

    private const val QRZ_URL = "https://logbook.qrz.com/api"
    private const val EQSL_URL = "https://www.eqsl.cc/qslcard/ImportADIF.cfm"
    private const val EQSL_CHECK_URL = "https://www.eqsl.cc/qslcard/DisplayLastUploadDate.cfm"
    private const val FORM = "application/x-www-form-urlencoded"
    private const val MAX_REJECTED_IN_A_ROW = 5
    private const val BOUNDARY = "----APRSdroidLogUpload"

    private val worker = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())

    @Volatile var busy = false
        private set

    private fun setting(store: OtaStore, key: String) = store.settings.getString(key, "").orEmpty()

    fun isConfigured(store: OtaStore, service: Service): Boolean = when (service) {
        Service.QRZ -> setting(store, OtaStore.QRZ_KEY).isNotBlank()
        Service.EQSL -> setting(store, OtaStore.EQSL_USER).isNotBlank() &&
            setting(store, OtaStore.EQSL_PASSWORD).isNotEmpty()
    }

    // Sent marks are filed per account, so another account starts with nothing sent.
    private fun account(store: OtaStore, service: Service): String {
        val name = when (service) {
            Service.QRZ -> setting(store, OtaStore.QRZ_KEY).trim()
            Service.EQSL -> setting(store, OtaStore.EQSL_USER).trim().lowercase(Locale.US)
        }
        val hash = MessageDigest.getInstance("SHA-256").digest(name.toByteArray())
        return service.name + ":" + hash.take(8).joinToString("") { "%02x".format(it) }
    }

    fun pending(store: OtaStore, service: Service): List<OtaLogbook.Qso> {
        val done = store.uploaded(account(store, service))
        return store.qsos().filter { it.id !in done }.reversed()
    }

    private fun form(vararg fields: Pair<String, String>) = fields.joinToString("&") {
        it.first + "=" + URLEncoder.encode(it.second, "UTF-8")
    }

    private fun post(context: Context, url: String, type: String, body: String): String {
        val connection = URL(url).openConnection() as HttpURLConnection
        try {
            // Never follow redirects: the request body holds credentials.
            connection.instanceFollowRedirects = false
            connection.requestMethod = "POST"
            connection.connectTimeout = 30_000
            connection.readTimeout = 30_000
            connection.doOutput = true
            connection.setRequestProperty("Content-Type", type)
            connection.setRequestProperty("User-Agent", "APRSdroid/" +
                context.packageManager.getPackageInfo(context.packageName, 0).versionName)
            connection.outputStream.use { it.write(body.toByteArray()) }
            if (connection.responseCode != 200) throw IOException("service answered HTTP ${connection.responseCode}")
            return connection.inputStream.bufferedReader().use {
                val buffer = CharArray(65536)
                var length = 0
                while (length < buffer.size) {
                    val read = it.read(buffer, length, buffer.size - length)
                    if (read < 0) break
                    length += read
                }
                String(buffer, 0, length)
            }
        } finally {
            connection.disconnect()
        }
    }

    private fun send(context: Context, store: OtaStore, service: Service, record: String): Reply = try {
        if (service == Service.QRZ) {
            OtaLogbook.parseQrz(post(context, QRZ_URL, FORM, form(
                "KEY" to setting(store, OtaStore.QRZ_KEY).trim(), "ACTION" to "INSERT", "ADIF" to record)))
        } else {
            val file = OtaLogbook.eqslFile(setting(store, OtaStore.EQSL_USER).trim(),
                setting(store, OtaStore.EQSL_PASSWORD), record)
            val body = "--$BOUNDARY\r\nContent-Disposition: form-data; name=\"Filename\"; " +
                "filename=\"aprsdroid.adi\"\r\nContent-Type: application/octet-stream\r\n\r\n" +
                "$file\r\n--$BOUNDARY--\r\n"
            OtaLogbook.parseEqsl(post(context, EQSL_URL, "multipart/form-data; boundary=$BOUNDARY", body))
        }
    } catch (error: IOException) {
        Reply(Outcome.FATAL, "${service.title}: ${error.message}")
    }

    /** Checks the stored login without uploading anything. */
    fun test(context: Context, service: Service, done: (String) -> Unit) {
        val app = context.applicationContext
        val store = OtaStore.open(app)
        if (!isConfigured(store, service)) return done(app.getString(R.string.ota_upload_setup, service.title))
        worker.execute {
            val message = try {
                if (service == Service.QRZ) {
                    OtaLogbook.parseQrzStatus(post(app, QRZ_URL, FORM, form(
                        "KEY" to setting(store, OtaStore.QRZ_KEY).trim(), "ACTION" to "STATUS"))).second
                } else {
                    // POST keeps the password out of URLs.
                    OtaLogbook.parseEqslCheck(post(app, EQSL_CHECK_URL, FORM, form(
                        "Username" to setting(store, OtaStore.EQSL_USER).trim(),
                        "Password" to setting(store, OtaStore.EQSL_PASSWORD)))).second
                }
            } catch (error: IOException) {
                "${service.title}: ${error.message}"
            }
            main.post { done(message) }
        }
    }

    /** Sends every QSO the service has not accepted yet. */
    fun upload(context: Context, service: Service, done: (String) -> Unit) {
        val app = context.applicationContext
        val store = OtaStore.open(app)
        if (!isConfigured(store, service)) return done(app.getString(R.string.ota_upload_setup, service.title))
        if (busy) return done(app.getString(R.string.ota_upload_busy))
        busy = true
        val mark = account(store, service)
        val queue = pending(store, service)
        val call = PrefsWrapper(app).getCallSsid()
        val band = setting(store, OtaStore.BAND).ifEmpty { "2m" }
        worker.execute {
            var sent = 0
            var duplicates = 0
            var rejected = 0
            var inARow = 0
            var stopped = ""
            try {
                for (qso in queue) {
                    val reply = send(app, store, service, OtaLogbook.record(qso, call, band))
                    if (reply.outcome == Outcome.FATAL) {
                        stopped = reply.reason
                        break
                    }
                    if (reply.outcome == Outcome.REJECTED) {
                        rejected++
                        stopped = reply.reason
                        if (++inARow >= MAX_REJECTED_IN_A_ROW) break
                        continue
                    }
                    inARow = 0
                    store.markUploaded(qso.id, mark)
                    if (reply.outcome == Outcome.DUPLICATE) duplicates++ else sent++
                }
            } finally {
                busy = false
            }
            val summary = app.getString(R.string.ota_upload_result, service.title, sent, duplicates, rejected,
                queue.size - sent - duplicates)
            main.post { done(if (stopped.isEmpty()) summary else "$summary\n${stopped.take(200)}") }
        }
    }
}
