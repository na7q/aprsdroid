package org.aprsdroid.app

import android.Manifest
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.location.Location
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import android.widget.Toast
import java.io.InputStream
import java.io.OutputStream
import java.util.concurrent.Executors
import net.ab0oo.aprs.parser.*
import org.aprsdroid.app.StorageDatabase.Post
import org.aprsdroid.app.settings.R

class AprsService : Service(), PacketServiceHost {
    override val service: Service get() = this
    override val handler = Handler(Looper.getMainLooper())
    override val prefs by lazy { PrefsWrapper(this) }
    private val version by lazy {
        "APDR" + packageManager.getPackageInfo(packageName, 0).versionName.orEmpty()
            .filter { it.isDigit() }.take(2)
    }
    private val database by lazy { StorageDatabase.open(this) }
    private val transmitter = Executors.newCachedThreadPool()
    @Volatile private var poster: PacketBackend? = null
    private var singleShot = false
    private var pendingPositionNotification: PendingPacketSend? = null
    private var primaryReady = false
    private var aprsIsPrimary = false
    private var sendOnlyPrimary = false
    private var igateRunning = false
    private var receiverRegistered = false

    private val messages by lazy { MessageService(this, object : MessageService.Sender {
        override fun canSendBroadcast() = running && primaryReady && poster != null && link_error == 0

        override fun send(message: MessagePacket, digiPathOverride: String?) {
            val packet = newPacket(message, digiPathOverride)
            sendPacket(packet)
            sendIsPacket(packet.toString())
        }

        override fun otaAcknowledged(id: String) {
            otaPending.remove(id)?.let(handler::removeCallbacks)
            OtaController.get(this@AprsService).answered(id)
        }

        override fun otaPrompted() {
            if (OtaStore.open(this@AprsService).settings.getBoolean(OtaStore.AUTO_BEACON, true)) sendOtaBeacon()
        }
    }) }
    private val otaSender by lazy { OtaSender() }
    /** Unacknowledged OTA commands, by message number. */
    private val otaPending = mutableMapOf<String, Runnable>()
    private var otaNumber = 0
    private val messageReceiver by lazy { messages.createMessageNotifier() }
    private val locationSource by lazy { LocationSource.create(object : LocationTrackingHost {
        override val context: Context get() = this@AprsService
        override val handler: Handler get() = this@AprsService.handler
        override val running: Boolean get() = AprsService.running
        override fun getString(key: String, defaultValue: String) = prefs.getString(key, defaultValue) ?: defaultValue
        override fun getInt(key: String, defaultValue: Int) = prefs.getStringInt(key, defaultValue)
        override fun getFloat(key: String, defaultValue: Float) = prefs.getStringFloat(key, defaultValue)
        override fun getBoolean(key: String, defaultValue: Boolean) = prefs.getBoolean(key, defaultValue)
        override fun postLocation(location: Location) = this@AprsService.postLocation(location)
        override fun postAbort(message: String) = this@AprsService.postAbort(message)
    }, prefs) }
    private val digipeater by lazy { DigipeaterService(prefs, TAG, object : DigipeaterService.Sender {
        override fun send(packet: String) = sendForwardedPacket(packet, DIGIPEATED)
    }) }
    private val igate by lazy { IgateService(object : IgateService.Host {
        override val version: String get() = this@AprsService.version
        override fun connectionChanged() {
            handler.post {
                if (running && poster != null) publishHubStatus()
            }
        }
        override fun addPost(type: Int, status: String, message: String) {
            this@AprsService.addPost(type, status, message)
        }
        override fun sendThirdPartyPacket(packet: String) = sendForwardedPacket(packet, IS_TO_RF)
    }, prefs) }

    override fun createProtocol(input: InputStream, output: OutputStream): TncProto =
        AprsBackend.createProtocol(this, input, output)

    override fun createRadioBackend(name: String, prefs: PrefsWrapper): PacketBackend = when (name) {
        "afsk300" -> Afsk300Uploader(this, prefs, false)
        "varahf" -> VaraHfUploader(this, prefs, false)
        "afsk300.trusdx" -> TruSdxUploader(this) { openAfsk300Modem(prefs) }
        "afsk300.ic7100" -> Afsk300Uploader(this, prefs, digiRig = false, ic7100 = true)
        "varahf.cm108" -> VaraHfUploader(this, prefs, digiRig = false, cm108 = true)
        "varahf.ic7100" -> VaraHfUploader(this, prefs, digiRig = false, ic7100 = true)
        "varahf.trusdx" -> TruSdxUploader(this, ::openVaraHfModem)
        "afsk300.digirig" -> Afsk300Uploader(this, prefs, true)
        "varahf.digirig" -> VaraHfUploader(this, prefs, true)
        "vox" -> AfskUploader(this, prefs)
        "bluetooth" -> BluetoothTnc(this, prefs)
        "ble" -> BluetoothLETnc(this, prefs)
        "usb" -> UsbTnc(this, prefs)
        "digirig" -> DigiRig(this, prefs)
        "ic7100" -> DigiRig(this, prefs, ic7100 = true)
        else -> error("Unknown radio backend $name")
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent != null) handleStart(intent)
        return START_REDELIVER_INTENT
    }

    private fun handleStart(intent: Intent) {
        when (intent.action) {
            SERVICE_STOP -> {
                prefs.setBoolean("service_running", false)
                clearObjectRepeats()
                stopSelf()
                return
            }
            IGATE_START -> { startIgate(); return }
            IGATE_STOP -> { stopIgate(); return }
            SERVICE_SEND_PACKET -> {
                val data = intent.getStringExtra("data")
                if (running && data != null) sendPacket(Parser.parseBody(prefs.getCallSsid(), version, null, data))
                return
            }
            SERVICE_FREQUENCY -> {
                val raw = intent.getStringExtra("frequency") ?: return
                val frequency = raw.replace("MHz", "").trim { it <= ' ' }
                val stored = if (frequency.toFloatOrNull() == null) "" else frequency
                if (prefs.getString("frequency", null) == stored) return
                prefs.set("frequency", stored)
                if (!running) return
            }
        }
        if (intent.action == SERVICE_ONCE) {
            singleShot = !running || singleShot
            if (singleShot) toastStart(R.string.service_once)
        } else {
            if (intent.action == SERVICE) singleShot = false
            toastStart(R.string.service_start)
        }

        try {
            foreground(prefs.getCallSsid())
        } catch (error: SecurityException) {
            Log.w(TAG, "Foreground tracking could not start", error)
            addPost(Post.TYPE_ERROR, getString(R.string.post_error), error.toString())
            stopSelf()
            return
        }
        if (running) {
            publishHubStatus()
            if (primaryReady) posterStarted()
        } else {
            running = true
            aprsIsPrimary = prefs.getProto() == "aprsis"
            sendOnlyPrimary = aprsIsPrimary && AprsBackend.defaultBackendInfo(prefs).name in setOf("http", "udp")
            publishHubStatus()
            val adapter = AprsBackend.createUploader(this, prefs)
            poster = adapter
            if (adapter.start()) posterStarted()
            registerAppReceiver(messageReceiver, IntentFilter(SEND_PENDING_MESSAGES).apply { addAction(SEND_READ_RECEIPTS) })
            receiverRegistered = true
        }
    }

    private fun foreground(text: String) {
        val recordAudio = Manifest.permission.RECORD_AUDIO in AprsBackend.defaultBackendPermissions(prefs)
        ServiceNotifier.start(this, text, recordAudio)
    }
    private fun toastStart(id: Int) = showToast(getString(id, prefs.getLocationSourceName(), prefs.getBackendName()))
    private fun showToast(text: String) {
        Toast.makeText(this, text, Toast.LENGTH_SHORT).show()
        addPost(Post.TYPE_INFO, null, text)
    }

    private fun supportsIgate(): Boolean {
        if (aprsIsPrimary || prefs.getProto() == "aprsis") return false
        val name = prefs.getBackendName()
        return "KISS" in name || "AFSK" in name
    }

    private fun startIgate() {
        if (prefs.getBoolean("service_running", false) && prefs.isIgateEnabled() && supportsIgate()) {
            igate.start()
            igateRunning = true
            publishHubStatus()
        }
    }

    private fun stopIgate() {
        igate.stop()
        igateRunning = false
        publishHubStatus()
    }

    private fun posterStarted() {
        if (!running) return
        primaryReady = true
        restorePermanentObjectRepeats()
        publishHubStatus()
        Log.d(TAG, "onPosterStarted")
        val locationStatus = locationSource.start(singleShot)
        val call = prefs.getCallSsid()
        foreground("$call: $locationStatus")
        messages.sendPendingMessages()
        sendBroadcast(Intent(SERVICE_STARTED).putExtra(API_VERSION, API_VERSION_CODE).putExtra(CALLSIGN, call))
        if (!singleShot) prefs.setBoolean("service_running", true)
        if (!igateRunning && prefs.isIgateEnabled()) startIgate()
    }

    private val publishedObjects by lazy { PublishedObjects(this) }
    private val objectPublisher by lazy { ObjectPublisher() }
    private val statusSender by lazy { StatusSender() }
    internal data class StatusRepeatSettings(val text: String, val intervalMinutes: Int, val durationMinutes: Int?)
    private data class StatusRepeat(
        val packet: APRSPacket,
        val schedule: ObjectRepeatSchedule,
        val settings: StatusRepeatSettings
    )
    private var statusRepeat: StatusRepeat? = null
    private val statusRepeatTick = Runnable { repeatStatus() }
    private val objectRepeats = mutableMapOf<String, ObjectRepeatSchedule>()
    private val objectDecays = mutableMapOf<String, ObjectDecaySchedule>()
    private val objectRepeatTick = Runnable { repeatObjects() }

    private fun canPublishObjects() = running && primaryReady && poster != null && !singleShot && link_error == 0

    private fun sendObject(entry: PublishedObject): Boolean {
        if (!canPublishObjects() || !entry.owner.equals(prefs.getCallSsid(), ignoreCase = true)) return false
        val path = Digipeater.parseList(prefs.getString("digi_path", "WIDE1-1"), true)
        val packet = try {
            Parser.parseBody(entry.owner, version, path, entry.withTimestamp(System.currentTimeMillis()))
        } catch (error: Exception) {
            Log.w(TAG, "Cannot encode APRS object", error)
            return false
        }
        sendPacket(packet)
        sendIsPacket(packet.toString())
        return true
    }

    private fun restorePermanentObjectRepeats() {
        if (singleShot) return
        val now = android.os.SystemClock.elapsedRealtime()
        for (entry in publishedObjects.list()) {
            if (!entry.owner.equals(prefs.getCallSsid(), ignoreCase = true) || entry.key in objectRepeats || entry.key in objectDecays) continue
            val minutes = publishedObjects.permanentInterval(entry)
            if (minutes > 0) objectRepeats[entry.key] = ObjectRepeatSchedule(minutes * 60_000L, Long.MAX_VALUE, now)
        }
        scheduleObjectRepeatTick()
    }

    private fun setObjectRepeat(entry: PublishedObject, intervalMinutes: Int, durationMinutes: Int?) {
        val now = android.os.SystemClock.elapsedRealtime()
        val endAt = durationMinutes?.let { now + it * 60_000L } ?: Long.MAX_VALUE
        objectDecays.remove(entry.key)
        objectRepeats[entry.key] = ObjectRepeatSchedule(intervalMinutes * 60_000L, endAt, now)
        scheduleObjectRepeatTick()
    }

    private fun scheduleObjectRepeatTick() {
        handler.removeCallbacks(objectRepeatTick)
        val next = (objectRepeats.values.map { minOf(it.nextAt, it.endAt) } +
            objectDecays.values.map { it.nextAt }).minOrNull() ?: return
        handler.postDelayed(objectRepeatTick, (next - android.os.SystemClock.elapsedRealtime()).coerceAtLeast(0L))
    }

    private fun repeatObjects() {
        val now = android.os.SystemClock.elapsedRealtime()
        val iterator = objectRepeats.iterator()
        while (iterator.hasNext()) {
            val (key, repeat) = iterator.next()
            if (now >= repeat.endAt) iterator.remove()
            else if (repeat.advance(now)) {
                val entry = publishedObjects.read(key)
                if (entry == null) iterator.remove() else sendObject(entry)
            }
        }
        val decays = objectDecays.iterator()
        while (decays.hasNext()) {
            val (key, decay) = decays.next()
            if (decay.nextAt > now) continue
            val entry = publishedObjects.read(key)
            if (entry == null || !entry.owner.equals(prefs.getCallSsid(), ignoreCase = true)) {
                decays.remove()
            } else if (!sendObject(entry)) {
                decay.defer(now)
            } else {
                decay.sent(now)
                if (decay.remaining == 0) decays.remove()
            }
        }
        scheduleObjectRepeatTick()
    }

    override fun onBind(intent: Intent?): IBinder? = when (intent?.action) {
        OBJECT_PUBLISH_BIND -> objectPublisher
        STATUS_SEND_BIND -> statusSender
        OTA_BIND -> otaSender
        else -> null
    }

    internal inner class OtaSender : android.os.Binder() {
        /** Transmits a command to the OTA bot; returns why it could not, or null. */
        fun send(input: String): String? {
            val text = OtaProtocol.words(input).joinToString(" ")
            val command = OtaProtocol.commandOf(text)
            if (!OtaProtocol.isValidText(text)) return getString(R.string.ota_error_text)
            val call = prefs.getCallSsid()
            if (call.isBlank() || OtaProtocol.baseCall(call) == "N0CALL") return getString(R.string.ota_error_call)
            if (!canPublishObjects()) return getString(R.string.ota_error_tracking)
            if (OtaProtocol.isRfOnly(command) && aprsIsPrimary) return getString(R.string.ota_error_rf, command)
            val controller = OtaController.get(this@AprsService)
            val wait = controller.limiter.waitFor(command, System.currentTimeMillis())
            if (wait > 0) return getString(R.string.ota_error_wait, command, (wait + 999) / 1000)
            val id = "o" + (++otaNumber % 1000)
            otaPending.remove(id)?.let(handler::removeCallbacks)
            transmitOta(text, command, id, OTA_RETRIES)
            controller.sent(text)
            controller.expect(id, text)
            return null
        }

        /** Sends the position report the bot asked for; returns why it could not, or null. */
        fun beacon(): String? = if (sendOtaBeacon()) null else getString(R.string.ota_error_beacon)
    }

    private fun transmitOta(text: String, command: String, id: String, retries: Int) {
        // A retry that falls while the link is down is skipped, not the ones after it.
        if (canPublishObjects()) {
            val packet = newPacket(MessagePacket(OtaProtocol.BOT, text, id))
            sendPacket(packet)
            // HOST and QSL are never copied to APRS-IS.
            if (!OtaProtocol.isRfOnly(command)) sendIsPacket(packet.toString())
        }
        val retry = Runnable {
            if (running && retries > 0) {
                transmitOta(text, command, id, retries - 1)
            } else {
                // The last try has had its time to be acknowledged.
                otaPending.remove(id)
                OtaController.get(this).unanswered(id)
            }
        }
        otaPending[id] = retry
        handler.postDelayed(retry, OTA_RETRY_MS)
    }

    private fun sendOtaBeacon(): Boolean {
        if (!canPublishObjects()) return false
        val controller = OtaController.get(this)
        val location = OtaLocation.lastKnown(this, prefs) ?: return false
        postLocation(location)
        controller.note(getString(R.string.ota_beacon_sent))
        return true
    }

    internal inner class StatusSender : android.os.Binder() {
        fun send(text: String, intervalMinutes: Int, durationMinutes: Int?): Boolean {
            val body = AprsStatusReport.encode(text) ?: return false
            if (!canPublishObjects() || intervalMinutes < 0 ||
                (durationMinutes != null && (intervalMinutes == 0 || durationMinutes <= intervalMinutes))) return false
            val path = Digipeater.parseList(prefs.getString("digi_path", "WIDE1-1"), true)
            val packet = try {
                Parser.parseBody(prefs.getCallSsid(), version, path, body)
            } catch (error: Exception) {
                Log.w(TAG, "Cannot encode APRS status", error)
                return false
            }
            sendPacket(packet)
            if (intervalMinutes > 0) {
                val now = android.os.SystemClock.elapsedRealtime()
                val intervalMs = intervalMinutes * 60_000L
                val endAt = durationMinutes?.let { now + it * 60_000L } ?: Long.MAX_VALUE
                statusRepeat = StatusRepeat(packet, ObjectRepeatSchedule(intervalMs, endAt, now),
                    StatusRepeatSettings(body.drop(1), intervalMinutes, durationMinutes))
                scheduleStatusRepeat()
            }
            return true
        }

        fun activeRepeat(): StatusRepeatSettings? = statusRepeat?.takeIf {
            running && android.os.SystemClock.elapsedRealtime() < it.schedule.endAt &&
                it.packet.sourceCall.equals(prefs.getCallSsid(), ignoreCase = true)
        }?.settings

        fun stopRepeating() = clearStatusRepeat()
    }

    private fun clearStatusRepeat() {
        handler.removeCallbacks(statusRepeatTick)
        statusRepeat = null
    }

    private fun scheduleStatusRepeat() {
        handler.removeCallbacks(statusRepeatTick)
        val repeat = statusRepeat?.schedule ?: return
        val next = minOf(repeat.nextAt, repeat.endAt)
        handler.postDelayed(statusRepeatTick, (next - android.os.SystemClock.elapsedRealtime()).coerceAtLeast(0L))
    }

    private fun repeatStatus() {
        val (packet, repeat) = statusRepeat ?: return
        val now = android.os.SystemClock.elapsedRealtime()
        if (now >= repeat.endAt || !running || !packet.sourceCall.equals(prefs.getCallSsid(), ignoreCase = true)) {
            clearStatusRepeat()
            return
        }
        if (repeat.advance(now) && canPublishObjects()) sendPacket(packet)
        scheduleStatusRepeat()
    }

    internal inner class ObjectPublisher : android.os.Binder() {
        fun publish(name: String, latitude: Double, longitude: Double, symbol: String, comment: String): PublishedObject? {
            val body = AprsObjectReport.encode(name, latitude, longitude, symbol, comment, System.currentTimeMillis())
            val entry = PublishedObject(prefs.getCallSsid(), name, body)
            if (!sendObject(entry)) return null
            if (publishedObjects.read(entry.key) == null) {
                objectRepeats.remove(entry.key)
                objectDecays.remove(entry.key)
                scheduleObjectRepeatTick()
            }
            publishedObjects.save(entry)
            return entry
        }

        fun resend(entry: PublishedObject): Boolean = publishedObjects.read(entry.key)?.let(::sendObject) ?: false

        fun startRepeat(entry: PublishedObject, intervalMinutes: Int, durationMinutes: Int): Boolean {
            if (!canPublishObjects() || !entry.owner.equals(prefs.getCallSsid(), ignoreCase = true)) return false
            require(intervalMinutes > 0 && durationMinutes > intervalMinutes)
            publishedObjects.setPermanentInterval(entry, 0)
            setObjectRepeat(entry, intervalMinutes, durationMinutes)
            return true
        }

        fun setPermanentRepeat(entry: PublishedObject, intervalMinutes: Int) {
            require(intervalMinutes > 0)
            publishedObjects.setPermanentInterval(entry, intervalMinutes)
            if (running && primaryReady && !singleShot) {
                setObjectRepeat(entry, intervalMinutes, null)
            } else {
                objectRepeats.remove(entry.key)
                objectDecays.remove(entry.key)
                scheduleObjectRepeatTick()
            }
        }

        fun startDecay(entry: PublishedObject, intervalSeconds: Int, repeats: Int): Boolean {
            require(intervalSeconds > 0 && repeats > 0)
            if (!canPublishObjects() || !entry.owner.equals(prefs.getCallSsid(), ignoreCase = true)) return false
            publishedObjects.setPermanentInterval(entry, 0)
            objectRepeats.remove(entry.key)
            objectDecays[entry.key] = ObjectDecaySchedule(intervalSeconds, repeats, android.os.SystemClock.elapsedRealtime())
            scheduleObjectRepeatTick()
            return true
        }

        fun repeatStatus(entry: PublishedObject): ObjectRepeatStatus? {
            val ready = canPublishObjects() && entry.owner.equals(prefs.getCallSsid(), ignoreCase = true)
            objectDecays[entry.key]?.let {
                return ObjectRepeatStatus(0, null, it.nextAt, null, ready, it)
            }
            val now = android.os.SystemClock.elapsedRealtime()
            val repeat = objectRepeats[entry.key]?.takeIf { now < it.endAt } ?: return null
            return ObjectRepeatStatus(
                intervalMinutes = (repeat.interval / 60_000L).toInt(),
                durationMinutes = if (repeat.endAt == Long.MAX_VALUE) null
                    else ((repeat.endAt - repeat.startAt) / 60_000L).toInt(),
                nextAt = repeat.nextAt.takeIf { it < repeat.endAt },
                endsAt = repeat.endAt.takeIf { it != Long.MAX_VALUE },
                ready = ready
            )
        }

        fun delete(entry: PublishedObject) {
            objectRepeats.remove(entry.key)
            objectDecays.remove(entry.key)
            publishedObjects.delete(entry)
            scheduleObjectRepeatTick()
        }

        fun stopRepeat(entry: PublishedObject) {
            publishedObjects.setPermanentInterval(entry, 0)
            objectRepeats.remove(entry.key)
            objectDecays.remove(entry.key)
            scheduleObjectRepeatTick()
        }
    }

    private fun clearObjectRepeats() {
        handler.removeCallbacks(objectRepeatTick)
        objectRepeats.clear()
        objectDecays.clear()
    }

    override fun onDestroy() {
        clearObjectRepeats()
        clearStatusRepeat()
        otaPending.values.forEach(handler::removeCallbacks)
        otaPending.clear()
        OtaController.get(this).stopWaiting()
        val previous = poster
        running = false
        link_error = 0
        poster = null
        publishHubStatus()
        if (previous != null) {
            previous.stop()
            showToast(getString(R.string.service_stop))
            sendBroadcast(Intent(SERVICE_STOPPED))
            messages.stopTracking()
            locationSource.stop()
        }
        stopIgate()
        igate.shutdownLocalSender()
        if (receiverRegistered) unregisterReceiver(messageReceiver)
        transmitter.shutdownNow()
        ServiceNotifier.stop(this)
        super.onDestroy()
    }

    private fun newPacket(payload: InformationField, digiPathOverride: String? = null): APRSPacket =
        APRSPacket(prefs.getCallSsid(), version,
            Digipeater.parseList(digiPathOverride ?: prefs.getString("digi_path", "WIDE1-1"), true), payload)

    private fun formatLocation(symbol: String, status: String, location: Location): APRSPacket {
        val position = Position(location.latitude, location.longitude, 0, symbol[0], symbol[1])
        position.positionAmbiguity = prefs.getStringInt("priv_ambiguity", 0)
        val compressed = prefs.getBoolean("compressed_location", false)
        val speed = if (!prefs.getBoolean("priv_spdbear", true)) ""
            else if (compressed) AprsPacket.formatCourseSpeedCompressed(location)
            else AprsPacket.formatCourseSpeed(location)
        val frequency = AprsPacket.formatFreq(speed, prefs.getStringFloat("frequency", 0f))
        val altitude = if (!prefs.getBoolean("priv_altitude", true)) ""
            else if (compressed && speed.isEmpty()) AprsPacket.formatAltitudeCompressed(location)
            else AprsPacket.formatAltitude(location)
        val comment = if (compressed) {
            position.setCsTField(when {
                speed.isNotEmpty() -> "$speed["
                altitude.isEmpty() -> " sT"
                else -> altitude + "3"
            })
            frequency + (if (speed.isEmpty()) "" else altitude) + " " + status
        } else "$speed$frequency$altitude $status"
        return newPacket(PositionPacket(position, comment, true).apply {
            if (compressed) setCompressedFormat(true)
        })
    }

    private fun formatMicE(symbol: String, status: String, location: Location): APRSPacket {
        val privacy = 5 - prefs.getStringInt("priv_ambiguity", 0)
        val ambiguity = if (privacy == 5) 0 else privacy
        val bits = AprsPacket.statusToBits(prefs.getString("p__location_mice_status", "Off Duty") ?: "Off Duty")
        val frequency = AprsPacket.formatFreqMice(prefs.getStringFloat("frequency", 0f))
        val motion = AprsPacket.formatCourseSpeedMice(location)
        val info = AprsPacket.encodeInfo(location.longitude, motion.speed.toDouble(), motion.course.toDouble(), symbol)
        val destination = AprsPacket.encodeDest(location.latitude, info.longOffset, info.west, bits.a, bits.b, bits.c, ambiguity)
        val altitude = if (prefs.getBoolean("priv_altitude", true))
            AprsPacket.formatAltitudeMice(location)?.let { AprsPacket.altitude(it.toDouble()) }.orEmpty() else ""
        val separator = if (status.isNotEmpty() && frequency.isNotEmpty()) " " else ""
        val path = prefs.getString("digi_path", "WIDE1-1")
        val route = if (path.isNullOrEmpty()) "" else ",$path"
        return Parser.parse("${prefs.getCallSsid()}>$destination$route:${info.payload}$altitude$status$separator${frequency}[1")
    }

    private fun postLocation(location: Location) {
        val symbol = prefs.getString("symbol", "")?.takeIf { it.length == 2 } ?: getString(R.string.default_symbol)
        val status = prefs.getString("status", getString(R.string.default_status)) ?: ""
        val packet = if (prefs.getBoolean("compressed_mice", false)) formatMicE(symbol, status, location)
            else formatLocation(symbol, status, location)
        Log.d(TAG, "packet: $packet")
        sendPacket(packet, " (±${location.accuracy.toInt()}m)")
        sendIsPacket(packet.toString())
    }

    private fun sendIsPacket(packet: String) {
        if (prefs.getBoolean("p.positiontois", false)) igate.sendLocalPacket(packet)
    }

    private fun sendForwardedPacket(packet: String, status: String) {
        try {
            sendPacket(Parser.parse(packet), status)
        } catch (error: Exception) {
            Log.e(TAG, "Cannot send forwarded packet", error)
        }
    }

    private fun sendPacket(packet: APRSPacket, suffix: String = "") {
        val output = poster ?: return
        if (transmitter.isShutdown) return
        transmitter.execute {
            try {
                val result = output.send(packet)
                val status = when (suffix) {
                    DIGIPEATED, IS_TO_RF -> suffix
                    else -> result.status + suffix
                }
                val type = when (suffix) {
                    DIGIPEATED -> Post.TYPE_DIGI
                    IS_TO_RF -> Post.TYPE_TX
                    else -> Post.TYPE_POST
                }
                val rowId = addPost(type, status, packet.toString())
                val pending = result.pending
                handler.post {
                    if (!running || poster !== output) return@post
                    pendingPositionNotification = pending
                    if (pending == null || !singleShot) showPacketStatus(status, finished = pending == null)
                }
                pending?.onComplete { terminalStatus ->
                    val finalStatus = if (type == Post.TYPE_POST) terminalStatus + suffix
                        else "$suffix · $terminalStatus"
                    handler.post {
                        if (database.updatePostStatus(rowId, finalStatus) > 0) PacketUpdates.notifyChanged()
                        if (!running || poster !== output || pendingPositionNotification !== pending) return@post
                        pendingPositionNotification = null
                        showPacketStatus(finalStatus, finished = true)
                    }
                }
            } catch (error: Exception) {
                Log.w(TAG, "Packet transmit failed", error)
                val status = error.toString()
                addPost(Post.TYPE_ERROR, "Error", status)
                handler.post {
                    if (!running || poster !== output) return@post
                    pendingPositionNotification = null
                    showPacketStatus(status, finished = true)
                }
            }
        }
    }

    private fun showPacketStatus(status: String, finished: Boolean) {
        if (singleShot && finished) {
            singleShot = false
            stopSelf()
        } else {
            ServiceNotifier.notifyPosition(this, prefs.prefs, "${prefs.getCallSsid()}: $status", "pos_")
        }
    }

    private fun parsePacket(timestamp: Long, message: String, source: Int) {
        try {
            val outer = Parser.parse(message)
            val packet = if (outer.type == APRSTypes.T_THIRDPARTY)
                Parser.parse(outer.aprsInformation.toString().substring(1)) else outer
            if (source == Post.TYPE_INCMG && packet.sourceCall.equals(prefs.getCallSsid(), ignoreCase = true) &&
                packet.lastUsedDigi != null) {
                val text = getString(R.string.got_digipeated, packet.lastUsedDigi, packet.aprsInformation.toString())
                ServiceNotifier.notifyPosition(this, prefs.prefs, text, "dgp_")
                return
            }
            val field = packet.aprsInformation ?: return
            if (packet.hasFault()) error("FAP fault")
            when (field) {
                is PositionPacket -> addPosition(timestamp, packet, field, field.position, null)
                is ObjectPacket -> addPosition(timestamp, packet, field, field.position, field.objectName)
                is MessagePacket -> messages.handleMessage(timestamp, packet, field, outer.digiString)
            }
        } catch (error: Exception) {
            Log.d(TAG, "Unsupported packet: $message", error)
        }
    }

    private fun addPosition(timestamp: Long, packet: APRSPacket, field: InformationField, position: Position, name: String?) {
        val extension = field.extension as? CourseAndSpeedExtension
        database.addPosition(timestamp, packet, position, extension, name)
        sendBroadcast(Intent(POSITION).putExtra(SOURCE, packet.sourceCall)
            .putExtra(LOCATION, AprsPacket.position2location(timestamp, position, extension))
            .putExtra(CALLSIGN, name ?: packet.sourceCall).putExtra(PACKET, packet.toString()))
    }

    private fun parseHud(message: String) {
        try {
            val packet = Parser.parse(message)
            val field = packet.aprsInformation ?: return
            if (packet.hasFault()) error("FAP fault")
            when (field) {
                is PositionPacket -> hudPosition(packet, field, field.position, null)
                is ObjectPacket -> hudPosition(packet, field, field.position, field.objectName)
            }
        } catch (error: Exception) {
            sendBroadcast(Intent(HUD).putExtra("$PACKAGE.PACKET", message))
        }
    }

    private fun hudPosition(packet: APRSPacket, field: InformationField, position: Position, name: String?) {
        val comment = field.comment.orEmpty()
        val intent = Intent(HUD)
            .putExtra("$PACKAGE.SOURCE", packet.sourceCall)
            .putExtra("$PACKAGE.LOCATION_LAT", (position.latitude * 1_000_000).toInt())
            .putExtra("$PACKAGE.LOCATION_LON", (position.longitude * 1_000_000).toInt())
            .putExtra("$PACKAGE.CALLSIGN", name ?: packet.sourceCall)
            .putExtra("$PACKAGE.PACKET", packet.toString())
            .putExtra("$PACKAGE.COMMENT", comment)
            .putExtra("$PACKAGE.SYMBOL", "${position.symbolTable}${position.symbolCode}")
            .putExtra("$PACKAGE.QRG", AprsPacket.parseQrg(comment).orEmpty())
        (field.extension as? CourseAndSpeedExtension)?.let {
            intent.putExtra("$PACKAGE.SPEED", it.speed * 115078 / 100000)
            intent.putExtra("$PACKAGE.COURSE", it.course)
        }
        sendBroadcast(intent)
    }

    private fun addPost(type: Int, status: String?, message: String): Long {
        val now = System.currentTimeMillis()
        val id = database.addPost(now, type, status, message)
        if (type == Post.TYPE_POST || type == Post.TYPE_INCMG ||
            (type == Post.TYPE_IG && prefs.getBoolean("p.positiontois", false))) {
            parsePacket(now, message, type)
            parseHud(message)
        }
        PacketUpdates.notifyChanged()
        return id
    }

    override fun postAddPost(type: Int, status: Int, message: String) {
        if (type == Post.TYPE_INFO && !prefs.getBoolean("conn_log", false)) return
        handler.post {
            addPost(type, getString(status), message)
            when (type) {
                Post.TYPE_INCMG -> messages.sendPendingMessages()
                Post.TYPE_ERROR -> stopSelf()
            }
        }
    }

    override fun postSubmit(packet: String) {
        postAddPost(Post.TYPE_INCMG, R.string.post_incmg, packet)
        digipeater.processIncomingPost(packet)
        if (prefs.isIgateEnabled() && supportsIgate()) igate.handlePostSubmitData(packet)
    }

    override fun postAbort(message: String) = postAddPost(Post.TYPE_ERROR, R.string.post_error, message)
    override fun postPosterStarted() { handler.post { posterStarted() } }

    private fun publishHubStatus() {
        val primary = when {
            !running -> LinkState.OFF
            sendOnlyPrimary -> LinkState.SEND_ONLY
            !primaryReady || link_error != 0 -> LinkState.CONNECTING
            else -> LinkState.READY
        }
        val updated = HubStatus(
            rf = if (aprsIsPrimary) LinkState.OFF else primary,
            aprsIs = if (aprsIsPrimary) primary else when {
                !running || !igateRunning -> LinkState.OFF
                igate.isConnectionRunning() -> LinkState.READY
                igate.isActive() -> LinkState.CONNECTING
                else -> LinkState.OFF
            },
            tracking = running && !singleShot
        )
        if (hubStatus == updated) return
        hubStatus = updated
        sendBroadcast(Intent(HUB_STATUS_CHANGED).setPackage(packageName))
    }

    override fun postLinkOn(message: Int) {
        link_error = 0
        sendAppBroadcast(Intent(LINK_ON).putExtra(LINK_INFO, message))
        foreground(getString(R.string.status_linkon, getString(message)))
        handler.post { if (running && poster != null) publishHubStatus() }
    }

    override fun postLinkOff(message: Int) {
        val status = getString(R.string.status_linkoff, getString(message))
        if (link_error != message) {
            handler.post { addPost(Post.TYPE_ERROR, getString(message), status) }
        }
        link_error = message
        sendAppBroadcast(Intent(LINK_OFF).putExtra(LINK_INFO, message))
        foreground(status)
        handler.post { if (running && poster != null) publishHubStatus() }
    }

    internal data class ObjectRepeatStatus(
        val intervalMinutes: Int,
        val durationMinutes: Int?,
        val nextAt: Long?,
        val endsAt: Long?,
        val ready: Boolean,
        val decay: ObjectDecaySchedule? = null
    )

    internal enum class LinkState { OFF, CONNECTING, READY, SEND_ONLY }

    internal data class HubStatus(
        val rf: LinkState = LinkState.OFF,
        val aprsIs: LinkState = LinkState.OFF,
        val tracking: Boolean = false
    )

    companion object {
        internal const val HUB_STATUS_CHANGED = "org.aprsdroid.app.HUB_STATUS_CHANGED"

        @Volatile internal var hubStatus = HubStatus()
            private set

        private const val TAG = "APRSdroid.Service"
        private const val DIGIPEATED = "Digipeated"
        private const val OTA_RETRIES = 2
        private const val OTA_RETRY_MS = 30_000L
        private const val IS_TO_RF = "APRS-IS > RF"
        const val PACKAGE = "org.aprsdroid.app"
        const val SERVICE = "$PACKAGE.SERVICE"
        const val SERVICE_ONCE = "$PACKAGE.ONCE"
        const val SERVICE_SEND_PACKET = "$PACKAGE.SEND_PACKET"
        internal const val STATUS_SEND_BIND = "$PACKAGE.STATUS_SEND_BIND"
        internal const val OBJECT_PUBLISH_BIND = "$PACKAGE.OBJECT_PUBLISH_BIND"
        internal const val OTA_BIND = "$PACKAGE.OTA_BIND"
        const val SERVICE_FREQUENCY = "$PACKAGE.FREQUENCY"
        const val SERVICE_STOP = "$PACKAGE.SERVICE_STOP"
        const val SERVICE_STARTED = "$PACKAGE.SERVICE_STARTED"
        const val SERVICE_STOPPED = "$PACKAGE.SERVICE_STOPPED"
        const val POSITION = "$PACKAGE.POSITION"
        const val HUD = "$PACKAGE.HUD"
        const val MICLEVEL = "$PACKAGE.MICLEVEL"
        const val LINK_ON = "$PACKAGE.LINK_ON"
        const val LINK_OFF = "$PACKAGE.LINK_OFF"
        const val LINK_INFO = "$PACKAGE.LINK_INFO"
        const val UPDATE = "$PACKAGE.UPDATE"
        const val MESSAGE = "$PACKAGE.MESSAGE"
        internal const val MESSAGES_CHANGED = "$PACKAGE.MESSAGES_CHANGED"
        const val MESSAGETX = "$PACKAGE.MESSAGETX"
        internal const val SEND_READ_RECEIPTS = "$PACKAGE.SEND_READ_RECEIPTS"
        internal const val READ_RECEIPT_ROWS = "read_receipt_rows"
        private const val SEND_PENDING_MESSAGES = "$PACKAGE.SEND_PENDING_MESSAGES"
        const val API_VERSION = "api_version"
        const val CALLSIGN = "callsign"
        const val TYPE = "type"
        const val STATUS = "status"
        const val LOCATION = "location"
        const val SOURCE = "source"
        const val PACKET = "packet"
        const val DEST = "dest"
        const val BODY = "body"
        const val IGATE_START = "$PACKAGE.IGATE_START"
        const val IGATE_STOP = "$PACKAGE.IGATE_STOP"
        const val API_VERSION_CODE = 1

        @JvmField val MSG_PRIV_INTENT = Intent(MESSAGES_CHANGED).setPackage(PACKAGE)
        @JvmField val MSG_TX_PRIV_INTENT = Intent(SEND_PENDING_MESSAGES).setPackage(PACKAGE)
        @JvmField @Volatile var running = false
        @JvmField @Volatile var link_error = 0

        @JvmStatic fun intent(context: Context, action: String): Intent =
            Intent(action, null, context, AprsService::class.java)
    }
}
