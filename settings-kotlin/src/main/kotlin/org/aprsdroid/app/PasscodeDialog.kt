package org.aprsdroid.app

import android.app.Activity
import android.app.AlertDialog
import android.content.DialogInterface
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.text.Editable
import android.text.InputFilter
import android.text.TextWatcher
import android.view.View
import android.widget.EditText
import java.util.regex.Pattern
import org.aprsdroid.app.settings.R

class PasscodeDialog(private val activity: Activity, private val firstRun: Boolean) :
    AlertDialog(activity), DialogInterface.OnClickListener, TextWatcher, View.OnFocusChangeListener {

    private val prefs = PrefsWrapper(activity)
    private val form = activity.layoutInflater.inflate(R.layout.firstrunview, null, false)
    private val call = form.findViewById(R.id.callsign) as EditText
    private val passcode = form.findViewById(R.id.passcode) as EditText
    private var leftCallsignField = false

    init {
        setTitle(if (firstRun) R.string.fr_title else R.string.p_passcode_entry)
        if (!firstRun) {
            form.findViewById<View>(R.id.fr_text).visibility = View.GONE
            form.findViewById<View>(R.id.fr_text2).visibility = View.GONE
        }
        setView(form)
        setIcon(android.R.drawable.ic_dialog_info)
        call.setText(prefs.getCallsign())
        passcode.setText(prefs.getString("passcode", ""))
        call.filters = arrayOf(InputFilter.AllCaps())
        call.onFocusChangeListener = this
        call.addTextChangedListener(this)
        passcode.addTextChangedListener(this)
        setButton(BUTTON_POSITIVE, activity.getString(android.R.string.ok), this)
        setButton(BUTTON_NEUTRAL, activity.getString(R.string.p_passreq), this)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (call.text.isEmpty()) getButton(BUTTON_POSITIVE).isEnabled = false
        if (!firstRun) passcode.requestFocus()
    }

    override fun onClick(dialog: DialogInterface, which: Int) {
        when (which) {
            BUTTON_POSITIVE -> save(true)
            BUTTON_NEUTRAL -> {
                save(false)
                activity.startActivity(Intent(Intent.ACTION_VIEW,
                    Uri.parse(activity.getString(R.string.passcode_url))))
            }
        }
    }

    override fun onFocusChange(view: View, hasFocus: Boolean) {
        if (!hasFocus) {
            leftCallsignField = true
            validate()
        }
    }

    override fun afterTextChanged(text: Editable?) = validate()
    override fun beforeTextChanged(text: CharSequence?, start: Int, count: Int, after: Int) {}
    override fun onTextChanged(text: CharSequence?, start: Int, before: Int, count: Int) {}

    private fun validPasscode(callsign: String, value: String): Boolean =
        value.isEmpty() || AprsPacket.passcodeAllowed(callsign, value, true)

    private fun validate() {
        val callsign = call.text.toString()
        val valid = validPasscode(callsign, passcode.text.toString())
        call.error = if (callsign.isEmpty() && leftCallsignField) activity.getString(R.string.p_callsign_entry) else null
        passcode.error = if (valid) null else activity.getString(R.string.wrongpasscode)
        getButton(BUTTON_POSITIVE)?.isEnabled = callsign.isNotEmpty() && valid
    }

    private fun save(completed: Boolean) {
        val callsign = call.text.toString()
        val value = passcode.text.toString()
        val parts = SSID_SEPARATOR.split(callsign)
        if (parts.size !in 1..2) {
            activity.finish()
            return
        }
        val editor = prefs.prefs.edit().putString("callsign", parts[0])
        if (parts.size == 2) editor.putString("ssid", parts[1])
        if (validPasscode(callsign, value)) editor.putString("passcode", value)
        editor.putBoolean("firstrun", !completed).commit()
    }

    private companion object {
        val SSID_SEPARATOR: Pattern = Pattern.compile("-")
    }
}
