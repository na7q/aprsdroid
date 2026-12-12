package org.aprsdroid.app

import java.io.OutputStream
import net.ab0oo.aprs.parser.APRSPacket

abstract class TncProto(private val output: OutputStream?) {
    abstract fun readPacket(): String?
    abstract fun writePacket(packet: APRSPacket)

    open fun writeReturn() {
        val stream = requireNotNull(output)
        stream.write(byteArrayOf(0xc0.toByte(), 0x06, 0xeb.toByte(), 0xc0.toByte()))
        stream.flush()
    }

    open fun stop() {}
}
