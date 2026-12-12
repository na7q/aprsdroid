package org.aprsdroid.app

import net.ab0oo.aprs.parser.APRSPacket

interface PacketBackend {
    // An asynchronous start calls postPosterStarted when the transport is ready.
    fun start(): Boolean
    fun update(packet: APRSPacket): String
    fun stop()
}
