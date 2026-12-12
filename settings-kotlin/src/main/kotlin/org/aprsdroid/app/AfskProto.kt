package org.aprsdroid.app

import java.io.OutputStream
import net.ab0oo.aprs.parser.APRSPacket

class AfskProto(output: OutputStream?) : TncProto(output) {
    override fun readPacket() = ""
    override fun writePacket(packet: APRSPacket) {}
}
