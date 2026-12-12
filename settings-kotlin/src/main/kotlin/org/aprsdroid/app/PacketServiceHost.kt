package org.aprsdroid.app

import android.app.Service
import android.os.Handler
import java.io.InputStream
import java.io.OutputStream

interface PacketServiceHost {
    val service: Service
    val handler: Handler
    val prefs: PrefsWrapper

    fun createRadioBackend(name: String, prefs: PrefsWrapper): PacketBackend
    fun createProtocol(input: InputStream, output: OutputStream): TncProto
    fun postAbort(message: String)
    fun postSubmit(packet: String)
    fun postAddPost(type: Int, status: Int, message: String)
    fun postPosterStarted()
    fun postLinkOn(message: Int)
    fun postLinkOff(message: Int)
}
