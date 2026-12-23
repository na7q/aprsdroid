package org.aprsdroid.app

import net.ab0oo.aprs.parser.APRSPacket

interface PacketBackend {
    // An asynchronous start calls postPosterStarted when the transport is ready.
    fun start(): Boolean
    fun update(packet: APRSPacket): String
    fun send(packet: APRSPacket): PacketSendResult = PacketSendResult(update(packet))
    fun stop()
}

data class PacketSendResult(val status: String, val pending: PendingPacketSend? = null)

class PendingPacketSend(internal val frame: ByteArray) {
    private var status: String? = null
    private var listener: ((String) -> Unit)? = null

    internal fun complete(result: String) {
        val callback = synchronized(this) {
            if (status != null) return
            status = result
            listener.also { listener = null }
        }
        callback?.invoke(result)
    }

    internal fun onComplete(callback: (String) -> Unit) {
        val result = synchronized(this) {
            status ?: run {
                listener = callback
                return
            }
        }
        callback(result)
    }
}
