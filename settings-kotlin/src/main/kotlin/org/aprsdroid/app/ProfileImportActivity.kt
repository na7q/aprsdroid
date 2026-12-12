package org.aprsdroid.app

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.util.Log
import android.widget.Toast
import org.aprsdroid.app.settings.R
import org.json.JSONObject

class ProfileImportActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val database = StorageDatabase.open(this)
        try {
            val uri = requireNotNull(intent.data)
            val json = requireNotNull(contentResolver.openInputStream(uri)).bufferedReader().use {
                JSONObject(it.readText())
            }
            val editor = PrefsWrapper(this).prefs.edit()
            val keys = json.keys()
            while (keys.hasNext()) {
                val key = keys.next()
                when (val value = json.get(key)) {
                    is String -> editor.putString(key, value)
                    is Boolean -> editor.putBoolean(key, value)
                    is Int -> editor.putInt(key, value)
                    is Double -> editor.putFloat(key, value.toFloat())
                    else -> throw IllegalArgumentException("Unsupported preference type for $key")
                }
            }
            editor.commit()
            val message = getString(R.string.profile_import_done, uri.path)
            Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
            database.addPost(System.currentTimeMillis(), StorageDatabase.Post.TYPE_INFO,
                getString(R.string.profile_import_activity), message)
            startActivity(Intent().setClassName(this, "org.aprsdroid.app.LogActivity"))
        } catch (error: Exception) {
            val message = getString(R.string.profile_import_error, error.message)
            Toast.makeText(this, message, Toast.LENGTH_LONG).show()
            database.addPost(System.currentTimeMillis(), StorageDatabase.Post.TYPE_ERROR,
                getString(R.string.profile_import_activity), message)
            Log.e("APRSdroid.ProfileImport", "Profile import failed", error)
        }
        finish()
    }
}
