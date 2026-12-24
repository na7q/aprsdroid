package org.aprsdroid.app

import android.content.ContentUris
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.provider.Settings
import android.util.Log
import android.view.Menu
import android.view.MenuItem
import android.widget.Toast
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import org.aprsdroid.app.settings.R
import org.json.JSONObject

@Suppress("DEPRECATION")
class PrefsAct : XmlPreferenceActivity(R.xml.preferences) {
    private val prefs by lazy { PrefsWrapper(this) }
    override val isMainSettings = true

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        findPreference("all_files_access")?.setOnPreferenceClickListener {
            openAllFilesAccessSettings()
            true
        }
        findPreference("tilepath").setOnPreferenceClickListener {
            pickFile(R.string.p_mbtiles_file_picker_title, PICK_MAP, true)
            true
        }
        // The Maps SDK only reads the key at first initialization, so ask for a restart.
        findPreference("gmaps_api_key").setOnPreferenceChangeListener { _, value ->
            updateMapsKeySummary(value as? String)
            Toast.makeText(this, R.string.p_gmaps_key_restart, Toast.LENGTH_LONG).show()
            true
        }
    }

    override fun onRequestPermissionsResult(action: Int, permissions: Array<String>, results: IntArray) {
        if (!settingsUi.permissionResult(action, permissions, results)) {
            super.onRequestPermissionsResult(action, permissions, results)
        }
    }

    override fun onResume() {
        super.onResume()
        updateMapsKeySummary(prefs.getString("gmaps_api_key", ""))
        val path = prefs.getString("tilepath", null)
        if (!path.isNullOrEmpty()) findPreference("tilepath").summary = path
        findPreference("p_connsetup").summary = prefs.getBackendName()
        findPreference("p_location").summary = prefs.getLocationSourceName()
        findPreference("p_symbol").summary = getString(R.string.p_symbol_summary) +
            ": " + prefs.getString("symbol", "/$")
    }

    // Show only the ends of the key rather than the whole secret.
    private fun updateMapsKeySummary(key: String?) {
        val value = key?.trim().orEmpty()
        val preference = findPreference("gmaps_api_key")
        if (value.isEmpty()) {
            preference.setSummary(R.string.p_gmaps_key_summary)
        } else {
            val masked = if (value.length > 8) value.take(4) + "..." + value.takeLast(4) else "****"
            preference.summary = getString(R.string.p_gmaps_key_set, masked)
        }
    }

    private fun pickFile(title: Int, request: Int, openable: Boolean) {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*")
        if (openable) intent.addCategory(Intent.CATEGORY_OPENABLE)
        startActivityForResult(Intent.createChooser(intent, getString(title)), request)
    }

    override fun onActivityResult(request: Int, result: Int, data: Intent?) {
        if (result != RESULT_OK || data == null) {
            super.onActivityResult(request, result, data)
            return
        }
        when (request) {
            PICK_MAP -> handlePickedMap(data)
            PICK_PROFILE -> startActivity(data.setClass(this, ProfileImportActivity::class.java))
            else -> super.onActivityResult(request, result, data)
        }
    }

    private fun handlePickedMap(data: Intent) {
        val uri = data.data
        val path = if (uri == null) null else when (uri.scheme) {
            "file" -> uri.path
            "content" -> {
                val flags = data.flags and (Intent.FLAG_GRANT_READ_URI_PERMISSION or
                    Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
                try {
                    if (flags != 0) contentResolver.takePersistableUriPermission(uri, flags)
                } catch (error: SecurityException) {
                    Log.w(TAG, "Map picker provided a temporary grant", error)
                }
                localPath(uri)
            }
            else -> null
        }
        if (path != null) {
            prefs.set("tilepath", path)
            Toast.makeText(this, getString(R.string.selected_file, File(path).name), Toast.LENGTH_SHORT).show()
        } else {
            Toast.makeText(this, R.string.mapfile_error, Toast.LENGTH_SHORT).show()
        }
        finish()
        startActivity(intent)
    }

    private fun localPath(uri: Uri): String? {
        val document = runCatching { DocumentsContract.getDocumentId(uri) }.getOrNull()
        if (document != null) {
            if (document.startsWith("raw:")) return document.removePrefix("raw:")
            if (document.startsWith("msf:") && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                val id = document.substringAfter(':').toLongOrNull()
                if (id != null) {
                    val mediaUri = ContentUris.withAppendedId(MediaStore.Downloads.EXTERNAL_CONTENT_URI, id)
                    queryPath(mediaUri)?.let { return it }
                }
            }
            val parts = document.removePrefix("/document/").split(':', limit = 2)
            if (parts.size == 2 && parts[0] != "msf") {
                val parent = if (parts[0] == "primary") Environment.getExternalStorageDirectory()
                    else File("/storage", parts[0])
                return File(parent, parts[1]).path
            }
        }
        return queryPath(uri)
    }

    private fun queryPath(uri: Uri): String? = try {
        contentResolver.query(uri, arrayOf(MediaStore.MediaColumns.DATA), null, null, null)?.use { cursor ->
            val column = cursor.getColumnIndex(MediaStore.MediaColumns.DATA)
            if (column >= 0 && cursor.moveToFirst()) cursor.getString(column)?.takeIf { it.isNotEmpty() }
            else null
        }
    } catch (error: Exception) {
        Log.w(TAG, "Provider did not expose a local map path", error)
        null
    }

    override fun onCreateOptionsMenu(menu: Menu): Boolean {
        menuInflater.inflate(R.menu.options_prefs, menu)
        TrackingToolbar.addTrackingAction(this, menu, settingsUi)
        return true
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean = when (item.itemId) {
        R.id.profile_load -> {
            pickFile(R.string.profile_import_activity, PICK_PROFILE, false)
            true
        }
        R.id.profile_export -> {
            exportProfile()
            true
        }
        else -> super.onOptionsItemSelected(item)
    }

    private fun exportProfile() {
        val stamp = SimpleDateFormat("yyyyMMdd-HHmm", Locale.getDefault()).format(Date())
        val filename = "profile-$stamp.aprs"
        try {
            val folder = ExportFiles.directory()
            folder.mkdirs()
            val file = File(folder, filename)
            val data = prefs.prefs.all.toMutableMap()
            data.remove("map_zoom")
            data.remove("gmaps_api_key") // keep the key out of shared profiles
            file.printWriter().use { it.println(JSONObject(data).toString(2)) }
            ExportFiles.share(this, file, filename)
        } catch (error: Exception) {
            Toast.makeText(this, error.message, Toast.LENGTH_LONG).show()
        }
    }

    private fun openAllFilesAccessSettings() {
        val action = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU)
            Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION
        else Settings.ACTION_APPLICATION_DETAILS_SETTINGS
        startActivity(Intent(action).setData(Uri.parse("package:$packageName")))
    }

    private companion object {
        const val TAG = "PrefsAct"
        const val PICK_MAP = 123456
        const val PICK_PROFILE = 123458
    }
}
