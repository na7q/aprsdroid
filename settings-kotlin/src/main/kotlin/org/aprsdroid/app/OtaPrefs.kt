package org.aprsdroid.app

import android.os.Bundle
import android.widget.Toast
import org.aprsdroid.app.settings.R

@Suppress("DEPRECATION")
class OtaPrefs : XmlPreferenceActivity(R.xml.aprsota) {
    // These settings live in their own file, away from profile export.
    override fun addPreferencesFromResource(preferencesResId: Int) {
        preferenceManager.sharedPreferencesName = OtaStore.SETTINGS
        super.addPreferencesFromResource(preferencesResId)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val settings = OtaStore.open(this).settings
        // A stored password belongs to the user it was entered for.
        findPreference(OtaStore.EQSL_USER).setOnPreferenceChangeListener { _, value ->
            if (!(value as String).trim().equals(settings.getString(OtaStore.EQSL_USER, ""), ignoreCase = true)) {
                settings.edit().remove(OtaStore.EQSL_PASSWORD).apply()
            }
            true
        }
        test("ota_test_qrz", OtaUpload.Service.QRZ)
        test("ota_test_eqsl", OtaUpload.Service.EQSL)
    }

    private fun test(key: String, service: OtaUpload.Service) {
        findPreference(key).setOnPreferenceClickListener {
            Toast.makeText(applicationContext, getString(R.string.ota_checking, service.title),
                Toast.LENGTH_SHORT).show()
            OtaUpload.test(this, service) { Toast.makeText(applicationContext, it, Toast.LENGTH_LONG).show() }
            true
        }
    }
}
