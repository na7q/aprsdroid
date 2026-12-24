package org.aprsdroid.app

import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper
import android.preference.PreferenceManager
import android.util.Log
import java.util.Locale
import kotlin.math.PI
import kotlin.math.cos
import net.ab0oo.aprs.parser.APRSPacket
import net.ab0oo.aprs.parser.CourseAndSpeedExtension
import net.ab0oo.aprs.parser.MessagePacket
import net.ab0oo.aprs.parser.Position as AprsPosition

@Suppress("DEPRECATION")
class StorageDatabase(context: Context) :
    SQLiteOpenHelper(context, DB_NAME, null, DB_VERSION) {

    private val prefs by lazy { PreferenceManager.getDefaultSharedPreferences(context) }
    private var trimCounter = 0

    object Post {
        const val TABLE = "posts"
        const val _ID = "_id"
        const val TS = "ts"
        const val TYPE = "type"
        const val STATUS = "status"
        const val MESSAGE = "message"
        val TABLE_CREATE = "CREATE TABLE %s (%s INTEGER PRIMARY KEY AUTOINCREMENT, %s LONG, %s INTEGER, %s TEXT, %s TEXT)"
                    .format(TABLE, _ID, TS, TYPE, STATUS, MESSAGE)
        val COLUMNS = arrayOf(_ID, TS, TSS_COL, TYPE, STATUS, MESSAGE)

        const val TYPE_POST    = 0
        const val TYPE_INFO    = 1
        const val TYPE_ERROR    = 2
        const val TYPE_INCMG    = 3
        const val TYPE_TX    = 4
        const val TYPE_DIGI = 5
        const val TYPE_IG = 6

        const val COLUMN_TS        = 1
        const val COLUMN_TSS        = 2
        const val COLUMN_TYPE        = 3
        const val COLUMN_MESSAGE    = 5


    }

    object Station {
        const val TABLE = "stations"
        const val _ID = "_id"
        const val TS = "ts"
        const val CALL = "call"
        const val LAT = "lat"
        const val LON = "lon"
        const val SPEED = "speed"
        const val COURSE = "course"
        const val ALT = "alt"
        const val SYMBOL = "symbol"
        const val COMMENT = "comment"
        const val ORIGIN = "origin"    // originator call for object/item
        const val QRG = "qrg"        // voice frequency
        const val FLAGS = "flags"    // bitmask for attributes like "messaging capable"
        val TABLE_CREATE = """CREATE TABLE %s (%s INTEGER PRIMARY KEY AUTOINCREMENT, %s LONG,
            %s TEXT UNIQUE, %s INTEGER, %s INTEGER,
            %s INTEGER, %s INTEGER, %s INTEGER,
            %s TEXT, %s TEXT, %s TEXT, %s TEXT, %s INTEGER)"""
            .format(TABLE, _ID, TS,
                CALL, LAT, LON,
                SPEED, COURSE, ALT,
                SYMBOL, COMMENT, ORIGIN, QRG, FLAGS)
        val TABLE_DROP = "DROP TABLE %s".format(TABLE)
        val COLUMNS = arrayOf(_ID, TS, CALL, LAT, LON, SYMBOL, COMMENT, SPEED, COURSE, ALT, ORIGIN, QRG)
        val COL_DIST = "((lat - %d)*(lat - %d) + (lon - %d)*(lon - %d)*%d/100) as dist"

        const val COLUMN_TS        = 1
        const val COLUMN_CALL        = 2
        const val COLUMN_LAT        = 3
        const val COLUMN_LON        = 4
        const val COLUMN_SYMBOL    = 5
        const val COLUMN_COMMENT    = 6
        const val COLUMN_SPEED    = 7
        const val COLUMN_COURSE    = 8
        const val COLUMN_ALT        = 9
        const val COLUMN_ORIGIN    = 10
        const val COLUMN_QRG        = 11
        const val COLUMN_FLAGS    = 12

        val COLUMNS_MAP = arrayOf(_ID, CALL, LAT, LON, SYMBOL, ORIGIN, QRG, COMMENT, SPEED, COURSE, TS, ALT)
        const val COLUMN_MAP_CALL    = 1
        const val COLUMN_MAP_LAT    = 2
        const val COLUMN_MAP_LON    = 3
        const val COLUMN_MAP_SYMBOL    = 4
        const val COLUMN_MAP_ORIGIN    = 5
        const val COLUMN_MAP_QRG    = 6
        const val COLUMN_MAP_COMMENT    = 7
        const val COLUMN_MAP_SPEED    = 8
        const val COLUMN_MAP_CSE    = 9
        const val COLUMN_MAP_TS     = 10
        const val COLUMN_MAP_ALT    = 11

        // binary flags used for symbol coloring
        const val FLAG_MSGCAPABLE    = 1
        const val FLAG_OBJECT        = 2
        const val FLAG_MOVING        = 4
    }

    object Position {
        const val TABLE = "positions"
        const val _ID = "_id"
        const val TS = "ts"
        const val CALL = "call"
        const val LAT = "lat"
        const val LON = "lon"
        val TABLE_CREATE = """CREATE TABLE %s (%s INTEGER PRIMARY KEY AUTOINCREMENT, %s LONG,
            %s TEXT, %s INTEGER, %s INTEGER)"""
            .format(TABLE, _ID, TS,
                CALL, LAT, LON)
        val COLUMNS = arrayOf(_ID, TS, CALL, LAT, LON)
        const val COLUMN_TS        = 1
        const val COLUMN_CALL        = 2
        const val COLUMN_LAT        = 3
        const val COLUMN_LON        = 4
    }

    object Message {
        const val TABLE = "messages"
        const val _ID = "_id"
        const val TS = "ts"            // timestamp of RX or first TX
        const val RETRYCNT = "retrycnt"    // attemp number for sending msg
        const val CALL = "call"        // callsign of comms partner
        const val MSGID = "msgid"        // message id (up to 5 alphanumeric symbols)
        const val TYPE = "type"        // incoming / out-new / out-acked
        const val TEXT = "text"        // message text
        const val KIND = "is_group" // Direct and Group already use values 0 and 1 in v6.
        const val SENDER = "sender"
        const val DIGI_PATH_OVERRIDE = "digi_path_override"
        const val REPEAT_MODE = "repeat_mode"
        const val REPEAT_INTERVAL = "repeat_interval"
        const val REPEAT_LIMIT = "repeat_limit"
        const val REPEAT_END = "repeat_end"
        const val REPEAT_EXTRA = "repeat_extra"
        const val REPEAT_CONFIGURED = "repeat_configured"
        const val GROUP_LAST_HEARD = "group_last_heard"
        const val MULTIPART_ID = "multipart_id"
        const val UNREAD = "unread"
        const val RECEIPT_TARGET = "receipt_target"
        const val UNREAD_COUNT = "unread_count"
        const val DELIVERY_TYPE = "delivery_type"
        val TABLE_CREATE = """CREATE TABLE %s (%s INTEGER PRIMARY KEY AUTOINCREMENT,
            %s LONG, %s INT,
            %s TEXT, %s TEXT,
            %s INTEGER, %s TEXT)"""
            .format(TABLE, _ID, TS, RETRYCNT,
                CALL, MSGID,
                TYPE, TEXT)
        val COLUMNS = arrayOf(_ID, TS, TSS_COL, RETRYCNT, CALL, MSGID, TYPE, TEXT, KIND, SENDER)
        const val COLUMN_TS        = 1
        const val COLUMN_TTS        = 2
        const val COLUMN_RETRYCNT    = 3
        const val COLUMN_CALL        = 4
        const val COLUMN_MSGID    = 5
        const val COLUMN_TYPE        = 6
        const val COLUMN_TEXT        = 7
        const val COLUMN_KIND = 8
        const val COLUMN_SENDER = 9


        const val TYPE_INCOMING    = 1
        const val TYPE_OUT_NEW    = 2
        const val TYPE_OUT_ACKED    = 3
        const val TYPE_OUT_REJECTED    = 4
        const val TYPE_OUT_ABORTED    = 5
        const val TYPE_OUT_SENT       = 6
        const val TYPE_OUT_READ       = 7

    }

    override fun onCreate(db: SQLiteDatabase) {
        Log.d(TAG, "onCreate(): creating new database $DB_NAME")
        db.execSQL(Post.TABLE_CREATE)
        db.execSQL(Station.TABLE_CREATE)
        for (column in listOf(Station.LAT, Station.LON)) {
            db.execSQL(TABLE_INDEX.format(Station.TABLE, column))
        }
        db.execSQL(Position.TABLE_CREATE)
        db.execSQL(Message.TABLE_CREATE)
        createVersionFourIndexes(db)
        addMessageUnreadColumn(db)
        addMessageGroupColumns(db)
        addBroadcastRepeatColumns(db)
        addGroupLastHeardColumn(db)
        addDigiPathOverrideColumn(db)
        addRepeatExtraColumn(db)
        addRepeatConfiguredColumn(db)
        addMultipartColumn(db)
        addReadReceiptColumn(db)
    }

    override fun onUpgrade(db: SQLiteDatabase, from: Int, to: Int) {
        if (from <= 1 && to >= 3) db.execSQL(Message.TABLE_CREATE)
        if (from == 2 && to >= 3) db.execSQL("ALTER TABLE message RENAME TO messages")
        if (from <= 2 && to >= 3) {
            db.execSQL("DROP TABLE position")
            db.execSQL(Station.TABLE_CREATE)
            db.execSQL(Position.TABLE_CREATE)
        }
        if (from < 4 && to >= 4) createVersionFourIndexes(db)
        if (from < 5 && to >= 5) addMessageUnreadColumn(db)
        if (from < 6 && to >= 6) addMessageGroupColumns(db)
        if (from < 7 && to >= 7) addBroadcastRepeatColumns(db)
        if (from < 8 && to >= 8) addGroupLastHeardColumn(db)
        if (from < 9 && to >= 9) addDigiPathOverrideColumn(db)
        if (from < 10 && to >= 10) addRepeatExtraColumn(db)
        if (from < 11 && to >= 11) addRepeatConfiguredColumn(db)
        if (from < 12 && to >= 12) addMultipartColumn(db)
        if (from < 13 && to >= 13) addReadReceiptColumn(db)
    }

    private fun addReadReceiptColumn(db: SQLiteDatabase) {
        db.execSQL("ALTER TABLE messages ADD COLUMN ${Message.RECEIPT_TARGET} TEXT")
    }

    private fun addMultipartColumn(db: SQLiteDatabase) {
        db.execSQL("ALTER TABLE messages ADD COLUMN ${Message.MULTIPART_ID} INTEGER")
        db.execSQL(TABLE_INDEX.format(Message.TABLE, Message.MULTIPART_ID))
    }

    private fun addRepeatConfiguredColumn(db: SQLiteDatabase) {
        db.execSQL("ALTER TABLE messages ADD COLUMN ${Message.REPEAT_CONFIGURED} INTEGER NOT NULL DEFAULT 0")
    }

    private fun addRepeatExtraColumn(db: SQLiteDatabase) {
        db.execSQL("ALTER TABLE messages ADD COLUMN ${Message.REPEAT_EXTRA} INTEGER NOT NULL DEFAULT 0")
    }

    private fun addDigiPathOverrideColumn(db: SQLiteDatabase) {
        db.execSQL("ALTER TABLE messages ADD COLUMN ${Message.DIGI_PATH_OVERRIDE} TEXT")
    }

    private fun addGroupLastHeardColumn(db: SQLiteDatabase) {
        db.execSQL("ALTER TABLE messages ADD COLUMN ${Message.GROUP_LAST_HEARD} INTEGER")
    }

    private fun addBroadcastRepeatColumns(db: SQLiteDatabase) {
        for (column in listOf(Message.REPEAT_MODE, Message.REPEAT_INTERVAL, Message.REPEAT_LIMIT, Message.REPEAT_END)) {
            db.execSQL("ALTER TABLE messages ADD COLUMN $column INTEGER NOT NULL DEFAULT 0")
        }
    }

    private fun addMessageGroupColumns(db: SQLiteDatabase) {
        db.execSQL("ALTER TABLE messages ADD COLUMN is_group INTEGER NOT NULL DEFAULT 0")
        db.execSQL("ALTER TABLE messages ADD COLUMN sender TEXT")
    }

    private fun addMessageUnreadColumn(db: SQLiteDatabase) {
        db.execSQL("ALTER TABLE ${Message.TABLE} ADD COLUMN ${Message.UNREAD} INTEGER NOT NULL DEFAULT 0")
    }

    private fun createVersionFourIndexes(db: SQLiteDatabase) {
        for (table in listOf(Position.TABLE, Station.TABLE)) {
            db.execSQL(TABLE_INDEX.format(table, "ts"))
        }
        for (column in listOf(Message.CALL, Message.TYPE)) {
            db.execSQL(TABLE_INDEX.format(Message.TABLE, column))
        }
    }

    fun trimPosts(ts: Long) = Benchmark.measure("trimPosts", Runnable {
        writableDatabase.execSQL("DELETE FROM posts WHERE ts < ?", arrayOf(ts))
        writableDatabase.execSQL("DELETE FROM positions WHERE ts < ?", arrayOf(ts))
        if (ts == Long.MAX_VALUE) {
            writableDatabase.execSQL("DELETE FROM stations WHERE ts < ?", arrayOf(ts))
        }
    })

    fun trimPosts() = trimPosts(System.currentTimeMillis() - 2L * 24 * 3600 * 1000)

    fun addPosition(ts: Long, packet: APRSPacket, position: AprsPosition,
                    courseSpeed: CourseAndSpeedExtension?, objectName: String?) {
        val call = packet.sourceCall
        val latitude = (position.latitude * 1_000_000).toInt()
        val longitude = (position.longitude * 1_000_000).toInt()
        val symbol = "${position.symbolTable}${position.symbolCode}"
        val comment = AprsPacket.parseComment(packet.aprsInformation.comment)
        val values = ContentValues().apply {
            put(Station.TS, ts)
            put(Station.CALL, objectName ?: call)
            put(Station.LAT, latitude)
            put(Station.LON, longitude)
        }
        val db = writableDatabase
        db.insertOrThrow(Position.TABLE, Position.CALL, values)

        if (objectName != null) values.put(Station.ORIGIN, call)
        values.put(Station.SYMBOL, symbol)
        AprsPacket.reportedAltitudeFeet(packet.aprsInformation, position)?.let {
            values.put(Station.ALT, it)
        }
        values.put(Station.COMMENT, comment)
        values.put(Station.QRG, AprsPacket.parseQrg(comment))
        if (courseSpeed != null) {
            values.put(Station.SPEED, courseSpeed.speed)
            values.put(Station.COURSE, courseSpeed.course)
        }
        Log.d(TAG, "got $call($latitude, $longitude)$symbol -> $comment")
        db.replaceOrThrow(Station.TABLE, Station.CALL, values)
    }

    private fun isMessageDuplicate(call: String, source: String, message: MessagePacket,
                                   currentTs: Long, kind: MessageKind): Boolean {
        if (kind == MessageKind.BULLETIN) {
            val window = prefs.bulletinDuplicateWindowMs()
            if (window == 0L) return false
            // Only accepted copies become rows, so a suppressed repeat cannot extend the window.
            val selection = """type = ? AND call = ? AND is_group = ? AND sender = ? COLLATE NOCASE
                AND text = ? AND ts > ? AND ts <= ?"""
            val args = arrayOf(Message.TYPE_INCOMING.toString(), call, kind.id.toString(), source,
                message.messageBody, (currentTs - window).toString(), currentTs.toString())
            return readableDatabase.query(Message.TABLE, arrayOf(Message._ID), selection, args,
                null, null, null, "1").use { it.moveToFirst() }
        }
        var selection = "type = 1 AND call = ? AND is_group = ? AND COALESCE(msgid, '') = ? AND text = ?"
        var args = arrayOf(call, kind.id.toString(), message.messageNumber.orEmpty(), message.messageBody)
        if (kind == MessageKind.GROUP) {
            if (!prefs.getBoolean("p.msgdupetoggle", false)) return false
            selection += " AND sender = ? COLLATE NOCASE"
            args += source
        }
        if (prefs.getBoolean("p.msgdupetoggle", false)) {
            val duration = runCatching { prefs.getString("p.msgdupetime", null)?.trim()?.toInt() }
                .getOrNull() ?: 30
            if (duration == 0) return false
            selection += " AND ts >= ?"
            args += (currentTs - duration * 1000L).toString()
        }
        return readableDatabase.query(Message.TABLE, Message.COLUMNS, selection, args,
            null, null, null, null).use { it.moveToFirst() }
    }

    fun addMessage(ts: Long, sourceCall: String, message: MessagePacket,
                   kind: MessageKind, call: String, receiptTarget: String? = null): Boolean {
        if (kind != MessageKind.GROUP || !useRollingGroupFilter()) {
            return storeIncomingMessage(ts, sourceCall, message, kind, call,
                isMessageDuplicate(call, sourceCall, message, ts, kind), receiptTarget)
        }

        val db = writableDatabase
        db.beginTransaction()
        try {
            // Keep the original thread timestamp and unread state when a repeated packet arrives.
            val updated = db.compileStatement("""UPDATE messages
                SET group_last_heard = MAX(COALESCE(group_last_heard, ts), ?)
                WHERE type = ? AND is_group = ? AND call = ? AND sender = ? COLLATE NOCASE AND text = ?
                  AND COALESCE(group_last_heard, ts) >= ?""").use { query ->
                query.bindLong(1, ts)
                query.bindLong(2, Message.TYPE_INCOMING.toLong())
                query.bindLong(3, MessageKind.GROUP.id.toLong())
                query.bindString(4, call)
                query.bindString(5, sourceCall)
                query.bindString(6, message.messageBody)
                query.bindLong(7, ts - GROUP_REPEAT_WINDOW_MS)
                query.executeUpdateDelete()
            }
            val stored = storeIncomingMessage(ts, sourceCall, message, kind, call, updated > 0)
            db.setTransactionSuccessful()
            return stored
        } finally {
            db.endTransaction()
        }
    }

    private fun storeIncomingMessage(ts: Long, sourceCall: String, message: MessagePacket,
                                     kind: MessageKind, call: String, duplicate: Boolean, receiptTarget: String? = null): Boolean {
        if (duplicate) {
            Log.i(TAG, "received duplicate message from $sourceCall: $message")
            return false
        }
        val eligibleTarget = receiptTarget?.takeUnless {
            readableDatabase.query(Message.TABLE, arrayOf(Message._ID),
                """type = ${Message.TYPE_INCOMING} AND is_group = ${MessageKind.DIRECT.id}
                    AND call = ? COLLATE NOCASE AND msgid = ? AND receipt_target = '' AND ts >= ?""",
                arrayOf(call, message.messageNumber, (ts - ReadReceipts.MAX_AGE_MS).toString()),
                null, null, null, "1").use { it.moveToFirst() }
        }
        addMessage(ContentValues().apply {
            put(Message.TS, ts)
            put(Message.RETRYCNT, 0)
            put(Message.CALL, call)
            if (kind != MessageKind.DIRECT) {
                put(Message.KIND, kind.id)
                put(Message.SENDER, sourceCall)
            }
            put(Message.MSGID, message.messageNumber)
            if (eligibleTarget != null) put(Message.RECEIPT_TARGET, eligibleTarget)
            put(Message.TYPE, Message.TYPE_INCOMING)
            put(Message.UNREAD, 1)
            put(Message.TEXT, message.messageBody)
        })
        return true
    }

    fun getStations(selection: String?, args: Array<String>?, limit: String?): Cursor =
        readableDatabase.query(Station.TABLE, Station.COLUMNS_MAP, selection, args,
            null, null, "CALL", limit)

    fun getRectStations(lat1: Int, lon1: Int, lat2: Int, lon2: Int, limit: String?): Cursor {
        val query = if (lon1 <= lon2) "LAT >= ? AND LAT <= ? AND LON >= ? AND LON <= ?"
            else "LAT >= ? AND LAT <= ? AND (LON <= ? OR LON >= ?)"
        return getStations(query, arrayOf(lat1.toString(), lat2.toString(),
            lon1.toString(), lon2.toString()), limit)
    }

    fun getStaPosition(call: String): Cursor =
        readableDatabase.query(Station.TABLE, Station.COLUMNS, "call LIKE ?", arrayOf(call),
            null, null, "_ID DESC", "1")

    fun getAllStaPositions(since: String): Cursor =
        readableDatabase.query(Position.TABLE, Position.COLUMNS, "TS > ?", arrayOf(since),
            null, null, "CALL, _ID", null)

    fun getAllSsids(call: String): Cursor {
        val bareCall = SSID_SEPARATOR.split(call)[0]
        val wildcard = "$bareCall-%"
        return readableDatabase.query(Station.TABLE, Station.COLUMNS,
            "call = ? OR call LIKE ? OR origin = ? OR origin LIKE ?",
            arrayOf(bareCall, wildcard, bareCall, wildcard), null, null, "ts DESC, _id DESC", null)
    }

    internal fun getNeighbors(myCall: String, lat: Int, lon: Int, ts: Long, limit: String?,
                     search: String, filter: HubFilter, weatherCalls: Set<String> = emptySet()): Cursor {
        val category = when (filter) {
            HubFilter.STATIONS -> " AND (origin IS NULL OR origin = '')"
            HubFilter.OBJECTS -> " AND origin IS NOT NULL AND origin <> ''"
            HubFilter.WEATHER -> if (weatherCalls.isEmpty()) " AND substr(symbol, 2, 1) = '_'"
                else " AND (substr(symbol, 2, 1) = '_' OR call IN (${weatherCalls.joinToString(",") { "?" }}))"
            else -> ""
        }
        val scope = "(ts > ? OR call = ?)$category"
        val args = arrayOf(ts.toString(), myCall) + weatherCalls.toTypedArray()
        if (search.isEmpty()) return queryNeighbors(lat, lon, scope, args, limit)
        val pattern = "%" + search.replace("!", "!!").replace("%", "!%").replace("_", "!_") + "%"
        return queryNeighbors(lat, lon,
            "$scope AND (call LIKE ? ESCAPE '!' OR comment LIKE ? ESCAPE '!' OR qrg LIKE ? ESCAPE '!')",
            args + arrayOf(pattern, pattern, pattern), limit)
    }

    private fun queryNeighbors(lat: Int, lon: Int, query: String,
                               args: Array<String>, limit: String?): Cursor {
        val longitudeScale = cos(PI * lat / 180000000.0)
        val correction = (longitudeScale * longitudeScale * 100).toInt()
        val distance = Station.COL_DIST.format(Locale.ROOT, lat, lat, lon, lon, correction)
        val sort = if (prefs.getBoolean("sort_by_hub_distance", false)) "dist" else "ts DESC"
        return readableDatabase.query(Station.TABLE, Station.COLUMNS + distance,
            query, args, null, null, sort, limit)
    }

    fun addPost(ts: Long, postType: Int, status: String?, message: String?): Long {
        val values = ContentValues().apply {
            put(Post.TS, ts)
            put(Post.TYPE, postType)
            put(Post.STATUS, status)
            put(Post.MESSAGE, message)
        }
        val id = writableDatabase.insertOrThrow(Post.TABLE, Post.MESSAGE, values)
        if (trimCounter == 0) {
            trimPosts()
            trimCounter = 100
        } else {
            trimCounter--
        }
        return id
    }

    fun updatePostStatus(id: Long, status: String): Int =
        writableDatabase.update(Post.TABLE, ContentValues().apply { put(Post.STATUS, status) },
            "_id = ?", arrayOf(id.toString()))

    fun getPosts(selection: String?, args: Array<String>?, limit: String?): Cursor =
        readableDatabase.query(Post.TABLE, Post.COLUMNS, selection, args,
            null, null, "_ID DESC", limit)

    fun getPosts(limit: String?): Cursor = getPosts(null, null, limit)

    fun getPosts(): Cursor = getPosts(null)

    fun getStaPosts(call: String, limit: String?): Cursor =
        getPosts("message LIKE ? OR message LIKE ? OR message LIKE ?",
            arrayOf("$call%", "%;$call%", "%)$call%"), limit)

    fun getSentObjectReports(): Cursor =
        readableDatabase.query(Post.TABLE, arrayOf(Post.MESSAGE), "type = ? AND message LIKE ?",
            arrayOf(Post.TYPE_POST.toString(), "%:;%"), null, null, "_id DESC")

    fun getExportPosts(call: String?): Cursor {
        val types = "type in (0, 3, 5, 6)"
        val selection = if (call == null) types else "$types and message LIKE ?"
        val args = if (call == null) null else arrayOf("$call%")
        return writableDatabase.query(Post.TABLE, Post.COLUMNS, selection, args,
            null, null, null, null)
    }

    fun getFilteredPosts(query: String, limit: String?): Cursor {
        if (query.isEmpty()) return getPosts(limit)
        val escaped = query.replace("!", "!!").replace("%", "!%").replace("_", "!_")
        val pattern = "%$escaped%"
        return getPosts("message LIKE ? ESCAPE '!' OR status LIKE ? ESCAPE '!'",
            arrayOf(pattern, pattern), limit)
    }

    internal fun useRollingGroupFilter(): Boolean =
        prefs.groupDuplicateFilter() != "messaging"

    fun getMessages(call: String, kind: MessageKind): Cursor {
        val selection = "call = ? AND is_group = ?"
        val args = arrayOf(call, kind.id.toString())
        val columns = Message.COLUMNS + arrayOf(Message.REPEAT_LIMIT, Message.REPEAT_EXTRA,
            Message.REPEAT_CONFIGURED, Message.MULTIPART_ID, Message.RECEIPT_TARGET)
        if (kind != MessageKind.GROUP || !useRollingGroupFilter()) {
            return readableDatabase.query(Message.TABLE, columns, selection,
                args, null, null, "_id ASC", null)
        }
        // Each matching successor within the rolling window hides its predecessor in the thread.
        // Keep the stored rows so switching filters restores the full history.
        val deduplicated = """$selection AND (type != ? OR NOT EXISTS (
            SELECT 1 FROM messages AS newer
            WHERE newer.call = messages.call AND newer.is_group = messages.is_group
                AND newer.type = messages.type AND newer._id > messages._id
                AND newer.sender = messages.sender COLLATE NOCASE AND newer.text = messages.text
                AND newer.ts BETWEEN messages.ts AND COALESCE(messages.group_last_heard, messages.ts) + ?
        ))"""
        return readableDatabase.query(Message.TABLE, columns, deduplicated,
            args + arrayOf(Message.TYPE_INCOMING.toString(), GROUP_REPEAT_WINDOW_MS.toString()),
            null, null, "_id ASC", null)
    }

    fun countUnreadByKind(): Map<MessageKind, Int> =
        readableDatabase.query(Message.TABLE, arrayOf(Message.KIND, "COUNT(*)"),
            "${Message.UNREAD} = 1", null, Message.KIND, null, null).use { rows ->
            val counts = mutableMapOf<MessageKind, Int>()
            while (rows.moveToNext()) counts[MessageKind.fromId(rows.getInt(0))] = rows.getInt(1)
            counts
        }

    fun markMessagesRead(call: String, throughId: Long, kind: MessageKind): Int =
        writableDatabase.update(Message.TABLE, ContentValues().apply { put(Message.UNREAD, 0) },
            "call = ? AND _id <= ? AND unread = 1 AND is_group = ?", arrayOf(call, throughId.toString(), kind.id.toString()))

    fun getPendingMessages(retries: Int): Cursor =
        readableDatabase.query(Message.TABLE, Message.COLUMNS + arrayOf(Message.REPEAT_MODE,
            Message.REPEAT_INTERVAL, Message.REPEAT_LIMIT, Message.REPEAT_END, Message.REPEAT_EXTRA,
            Message.DIGI_PATH_OVERRIDE, Message.REPEAT_CONFIGURED),
            "type = 2 AND (is_group != 0 OR repeat_configured = 1 OR retrycnt <= ?)",
            arrayOf(retries.toString()), null, null, "_id ASC", null)

    internal fun queueOutgoingMessage(call: String, parts: List<String>, assignIds: Boolean, kind: MessageKind,
                                      broadcastRepeat: BroadcastRepeat, digiPathOverride: String? = null): Boolean {
        val db = writableDatabase
        val timestamp = System.currentTimeMillis()
        db.beginTransaction()
        try {
            val numbered = assignIds && kind == MessageKind.DIRECT
            val shortIds = if (numbered && prefs.getBoolean(ReadReceipts.ENABLED, false)) {
                allocateReadReceiptIds(db, call, parts.size) ?: return false
            } else null
            if (kind == MessageKind.BULLETIN) {
                db.execSQL("""UPDATE messages SET type = CASE WHEN retrycnt > 0 THEN 3 ELSE 5 END,
                    repeat_mode = 0, repeat_extra = 0 WHERE call = ? AND is_group = ? AND type = 2""",
                    arrayOf(call, kind.id.toString()))
            }
            var multipartId: Long? = null
            for ((index, part) in parts.withIndex()) {
                val id = addMessage(ContentValues().apply {
                    multipartId?.let { put(Message.MULTIPART_ID, it) }
                    put(Message.TS, timestamp)
                    put(Message.RETRYCNT, 0)
                    put(Message.CALL, call)
                    put(Message.KIND, kind.id)
                    if (kind == MessageKind.BULLETIN && digiPathOverride != null) {
                        put(Message.DIGI_PATH_OVERRIDE, digiPathOverride)
                    }
                    put(Message.REPEAT_CONFIGURED, 1)
                    put(Message.REPEAT_MODE, broadcastRepeat.mode.ordinal)
                    put(Message.REPEAT_INTERVAL, broadcastRepeat.intervalSeconds)
                    put(Message.REPEAT_LIMIT, broadcastRepeat.limit)
                    if (broadcastRepeat.mode == BroadcastRepeat.Mode.OFF && broadcastRepeat.extraSend) {
                        put(Message.REPEAT_EXTRA, 1)
                    }
                    if (numbered) put(Message.MSGID, shortIds?.get(index) ?: createMsgId(call).toString())
                    put(Message.TYPE, Message.TYPE_OUT_NEW)
                    put(Message.TEXT, part)
                })
                if (parts.size > 1 && multipartId == null) {
                    multipartId = id
                    updateMessage(id, ContentValues().apply { put(Message.MULTIPART_ID, id) })
                }
            }
            db.setTransactionSuccessful()
            return true
        } finally {
            db.endTransaction()
        }
    }

    private fun allocateReadReceiptIds(db: SQLiteDatabase, call: String, count: Int): List<String>? {
        // A separate namespace keeps short IDs distinct from the existing numeric allocator.
        val used = db.query(Message.TABLE, arrayOf(Message.MSGID),
            """call = ? COLLATE NOCASE AND is_group = ${MessageKind.DIRECT.id}
                AND type != ${Message.TYPE_INCOMING} AND msgid GLOB 'Q[0-9A-Z][0-9A-Z][0-9A-Z]'""",
            arrayOf(call), null, null, null).use { rows ->
            buildSet { while (rows.moveToNext()) add(rows.getString(0)) }
        }
        return ReadReceipts.allocateIds(used, count)
    }

    fun addMessage(values: ContentValues): Long =
        writableDatabase.insertOrThrow(Message.TABLE, Message._ID, values)

    fun updateMessage(id: Long, values: ContentValues): Int =
        writableDatabase.update(Message.TABLE, values, "_id = ?", arrayOf(id.toString()))

    internal fun updateMultipartMessage(id: Long, resend: Boolean) {
        val selection = if (resend) {
            "${Message.TYPE} NOT IN (?, ${Message.TYPE_OUT_READ}) OR ${Message.MSGID} IS NULL OR ${Message.MSGID} = ''"
        } else {
            "${Message.TYPE} = ?"
        }
        val type = if (resend) Message.TYPE_OUT_ACKED else Message.TYPE_OUT_NEW
        writableDatabase.update(Message.TABLE, ContentValues().apply {
            put(Message.TYPE, if (resend) Message.TYPE_OUT_NEW else Message.TYPE_OUT_ABORTED)
            if (resend) {
                put(Message.RETRYCNT, 0)
                put(Message.REPEAT_END, 0)
                put(Message.TS, System.currentTimeMillis())
            }
        }, "${Message.MULTIPART_ID} = ? AND ($selection)", arrayOf(id.toString(), type.toString()))
    }

    fun updateMessageType(id: Long, type: Int): Int =
        updateMessage(id, ContentValues().apply { put(Message.TYPE, type) })

    fun updateMessageAcked(call: String, msgid: String, type: Int): Int =
        writableDatabase.update(Message.TABLE, ContentValues().apply { put(Message.TYPE, type) },
            "type = 2 AND is_group = 0 AND call = ? AND msgid = ?", arrayOf(call, msgid))

    internal fun claimReadReceipt(rowId: Long, ownCall: String, now: Long): Pair<String, String>? {
        val db = writableDatabase
        val cutoff = (now - ReadReceipts.MAX_AGE_MS).toString()
        val eligible = """type = ${Message.TYPE_INCOMING} AND is_group = ${MessageKind.DIRECT.id}
            AND receipt_target = ? COLLATE NOCASE AND ts >= ?"""
        db.beginTransaction()
        try {
            val receipt = db.query(Message.TABLE, arrayOf(Message.CALL, Message.MSGID),
                "_id = ? AND $eligible", arrayOf(rowId.toString(), ownCall, cutoff), null, null, null)
                .use { rows ->
                    if (!rows.moveToFirst()) return null
                    val id = rows.getString(1)
                    rows.getString(0) to id
                }
            val companion = ReadReceipts.companionId(receipt.second) ?: return null
            // Retries can be stored as separate rows when the user's duplicate window is short.
            db.update(Message.TABLE, ContentValues().apply { put(Message.RECEIPT_TARGET, "") },
                "call = ? COLLATE NOCASE AND msgid = ? AND $eligible",
                arrayOf(receipt.first, receipt.second, ownCall, cutoff))
            db.setTransactionSuccessful()
            return receipt.first to companion
        } finally {
            db.endTransaction()
        }
    }

    internal fun updateMessageRead(call: String, msgId: String, now: Long): Int =
        writableDatabase.update(Message.TABLE,
            ContentValues().apply { put(Message.TYPE, Message.TYPE_OUT_READ) },
            """_id = (SELECT MAX(_id) FROM messages WHERE is_group = ${MessageKind.DIRECT.id}
                AND type != ${Message.TYPE_INCOMING} AND call = ? COLLATE NOCASE AND msgid = ?)
                AND retrycnt > 0 AND ts >= ? AND type IN (${Message.TYPE_OUT_NEW},
                ${Message.TYPE_OUT_ACKED}, ${Message.TYPE_OUT_ABORTED}, ${Message.TYPE_OUT_SENT})""",
            arrayOf(call, msgId, (now - ReadReceipts.MAX_AGE_MS).toString()))

    fun createMsgId(call: String): Int =
        readableDatabase.query(Message.TABLE, arrayOf("MAX(CAST(msgid AS INTEGER))"),
            "call = ? AND type != ?", arrayOf(call, Message.TYPE_INCOMING.toString()),
            null, null, null, null).use { if (it.moveToFirst()) it.getInt(0) + 1 else 0 }

    internal fun stopSessionBulletinRepeats() {
        writableDatabase.update(Message.TABLE, ContentValues().apply {
            put(Message.TYPE, Message.TYPE_OUT_ACKED)
            put(Message.REPEAT_MODE, BroadcastRepeat.Mode.OFF.ordinal)
            put(Message.REPEAT_EXTRA, 0)
        }, "type = ? AND is_group = ? AND retrycnt > 0 AND (repeat_mode IN (?, ?) OR repeat_extra = 1)",
            arrayOf(Message.TYPE_OUT_NEW.toString(), MessageKind.BULLETIN.id.toString(),
                BroadcastRepeat.Mode.TEMP.ordinal.toString(), BroadcastRepeat.Mode.DECAY.ordinal.toString()))
    }

    fun deleteMessages(call: String, kind: MessageKind = MessageKind.DIRECT) {
        writableDatabase.delete(Message.TABLE, "call = ? AND is_group = ?", arrayOf(call, kind.id.toString()))
    }

    fun bulletinDeletionSnapshot(): Pair<Int, Long> =
        readableDatabase.query(Message.TABLE, arrayOf("COUNT(*)", "MAX(_id)"),
            "is_group = ?", arrayOf(MessageKind.BULLETIN.id.toString()), null, null, null).use { rows ->
            rows.moveToFirst()
            rows.getInt(0) to rows.getLong(1)
        }

    fun deleteBulletins(throughId: Long) {
        writableDatabase.delete(Message.TABLE, "is_group = ? AND _id <= ?",
            arrayOf(MessageKind.BULLETIN.id.toString(), throughId.toString()))
    }

    fun deleteBulletin(id: Long) {
        writableDatabase.delete(Message.TABLE, "is_group = ? AND _id = ?",
            arrayOf(MessageKind.BULLETIN.id.toString(), id.toString()))
    }

    fun deleteAllMessages() {
        writableDatabase.execSQL("DELETE FROM messages")
    }

    fun getConversations(query: String, kind: MessageKind?): Cursor {
        val selection = mutableListOf("_id IN (SELECT MAX(_id) FROM messages GROUP BY call, is_group)")
        if (kind != null) selection += "is_group = ${kind.id}"
        if (query.isNotEmpty()) selection += """EXISTS (SELECT 1 FROM messages AS match
            WHERE match.call = messages.call AND match.is_group = messages.is_group
            AND (match.call LIKE ? ESCAPE '!' OR match.text LIKE ? ESCAPE '!' OR match.sender LIKE ? ESCAPE '!'))"""
        val pattern = "%" + query.replace("!", "!!").replace("%", "!%").replace("_", "!_") + "%"
        // Keep the preview on the latest activity and track delivery on the latest outgoing message.
        // Any pending multipart packet takes priority over a terminal status.
        val deliveryType = """CASE WHEN is_group = ${MessageKind.DIRECT.id} THEN (
            SELECT CASE WHEN outgoing.msgid != '' THEN
                CASE WHEN outgoing.multipart_id IS NULL THEN outgoing.type ELSE (
                    SELECT CASE WHEN part.msgid != '' THEN part.type END FROM messages AS part
                    WHERE part.multipart_id = outgoing.multipart_id
                    ORDER BY CASE
                        WHEN part.msgid IS NULL OR part.msgid = '' THEN 1
                        WHEN part.type = ${Message.TYPE_OUT_NEW} THEN 4
                        WHEN part.type IN (${Message.TYPE_OUT_SENT}, ${Message.TYPE_OUT_ABORTED}) THEN 3
                        WHEN part.type = ${Message.TYPE_OUT_REJECTED} THEN 2
                        WHEN part.type = ${Message.TYPE_OUT_ACKED} THEN 0
                        WHEN part.type = ${Message.TYPE_OUT_READ} THEN -1
                        ELSE 1
                    END DESC LIMIT 1
                ) END
            END FROM messages AS outgoing
            WHERE outgoing.call = messages.call AND outgoing.is_group = messages.is_group
                AND outgoing.type != ${Message.TYPE_INCOMING}
            ORDER BY outgoing._id DESC LIMIT 1
        ) END AS ${Message.DELIVERY_TYPE}"""
        return readableDatabase.query(Message.TABLE, Message.COLUMNS + arrayOf(
            "(SELECT COUNT(*) FROM messages AS pending WHERE pending.call = messages.call AND pending.is_group = messages.is_group AND pending.unread = 1) AS ${Message.UNREAD_COUNT}",
            deliveryType
        ),
            selection.joinToString(" AND "),
            if (query.isEmpty()) null else arrayOf(pattern, pattern, pattern), null, null, "_id DESC")
    }

    companion object {
        private const val TAG = "APRSdroid.Storage"
        private const val DB_VERSION = 13
        private const val GROUP_REPEAT_WINDOW_MS = 35 * 60_000L
        private const val DB_NAME = "storage.db"
        private const val TSS_COL = "DATETIME(TS/1000, 'unixepoch', 'localtime') as TSS"
        private const val TABLE_INDEX = "CREATE INDEX idx_%1\$s_%2\$s ON %1\$s (%2\$s)"
        private val SSID_SEPARATOR = java.util.regex.Pattern.compile("[- _]+")
        private val PACKET_HEADER = java.util.regex.Pattern.compile(">")

        private var singleton: StorageDatabase? = null

        @JvmStatic
        @Synchronized
        fun open(context: Context): StorageDatabase =
            singleton ?: StorageDatabase(context.applicationContext).also { singleton = it }

        @JvmStatic
        fun cursor2call(cursor: Cursor): String? {
            val messageIndex = cursor.getColumnIndex(Post.MESSAGE)
            val callIndex = cursor.getColumnIndex(Station.CALL)
            if (messageIndex == -1 || callIndex != -1) return cursor.getString(callIndex)
            return when (cursor.getInt(Post.COLUMN_TYPE)) {
                Post.TYPE_POST, Post.TYPE_INCMG -> PACKET_HEADER.split(cursor.getString(messageIndex))[0]
                else -> null
            }
        }
    }
}
