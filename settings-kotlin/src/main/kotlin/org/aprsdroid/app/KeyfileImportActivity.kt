package org.aprsdroid.app

import android.app.Activity
import android.app.AlertDialog
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.text.InputType
import android.util.Log
import android.widget.EditText
import android.widget.Toast
import java.io.File
import java.security.KeyStore
import java.security.cert.X509Certificate
import org.aprsdroid.app.settings.R

class KeyfileImportActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val passwordField = EditText(this).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        }
        AlertDialog.Builder(this)
            .setTitle(R.string.ssl_import_activity)
            .setMessage(R.string.ssl_import_password)
            .setView(passwordField)
            .setPositiveButton(android.R.string.ok) { _, _ -> importKey(passwordField.text.toString()) }
            .setNegativeButton(android.R.string.cancel) { _, _ -> finish() }
            .setOnCancelListener { finish() }
            .show()
    }

    private fun importKey(password: String) {
        val database = StorageDatabase.open(this)
        try {
            val uri = requireNotNull(intent.data)
            val store = KeyStore.getInstance("PKCS12")
            requireNotNull(contentResolver.openInputStream(uri)).use { store.load(it, password.toCharArray()) }
            val callsign = callsignFrom(store) ?: return
            val directory = applicationContext.getDir("keystore", Context.MODE_PRIVATE)
            File(directory, "$callsign.p12").outputStream().use { store.store(it, "APRS".toCharArray()) }
            PrefsWrapper(this).set("callsign", callsign)

            val message = getString(R.string.ssl_import_ok, callsign)
            Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
            database.addPost(System.currentTimeMillis(), StorageDatabase.Post.TYPE_INFO,
                getString(R.string.post_info), message)
            startActivity(Intent().setClassName(this, "org.aprsdroid.app.LogActivity"))
        } catch (error: Exception) {
            val message = getString(R.string.ssl_import_error, error.message)
            Toast.makeText(this, message, Toast.LENGTH_LONG).show()
            database.addPost(System.currentTimeMillis(), StorageDatabase.Post.TYPE_ERROR,
                getString(R.string.post_error), message)
            Log.e("APRSdroid.KeyImport", "Key import failed", error)
        } finally {
            finish()
        }
    }

    private fun callsignFrom(store: KeyStore): String? {
        var callsign: String? = null
        for (alias in store.aliases()) {
            if (!store.isKeyEntry(alias)) continue
            val certificate = store.getCertificate(alias) as X509Certificate
            val subject = certificate.subjectX500Principal.toString()
                .replace("OID.1.3.6.1.4.1.12348.1.1=", "CALLSIGN=")
            val match = CALLSIGN.matchEntire(subject)
            if (match != null) callsign = match.groupValues[1]
        }
        return callsign
    }

    private companion object {
        val CALLSIGN = Regex(".*CALLSIGN=([0-9A-Za-z]+).*")
    }
}
