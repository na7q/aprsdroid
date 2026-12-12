package org.aprsdroid.app

import android.util.Log
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import net.ab0oo.aprs.parser.APRSPacket
import net.ab0oo.aprs.parser.Parser

class KissProto(private val input: InputStream, private val output: OutputStream) :
    TncProto(output) {

    override fun readPacket(): String {
        val frame = ByteArrayOutputStream()
        while (true) {
            val byte = input.read()
            when (byte) {
                FEND -> if (frame.size() > 0) {
                    try {
                        return Parser.parseAX25(frame.toByteArray()).toString().trim { it <= ' ' }
                    } catch (ignored: Exception) {
                        frame.reset()
                    }
                }
                FESC -> when (input.read()) {
                    TFEND -> frame.write(FEND)
                    TFESC -> frame.write(FESC)
                }
                -1 -> throw IOException("KissReader out of data")
                CMD_DATA -> if (frame.size() > 0) {
                    frame.write(byte)
                }
                10 -> if (frame.size() > 1) {
                    // Some TNCs emit ASCII status lines between binary frames.
                    val bytes = frame.toByteArray()
                    if (bytes[0] > 0 && bytes.last() == 13.toByte()) {
                        return String(bytes, java.nio.charset.Charset.defaultCharset()).trim { it <= ' ' }
                    }
                }
                else -> frame.write(byte)
            }
        }
    }

    override fun writePacket(packet: APRSPacket) {
        Log.d(TAG, "writePacket: $packet")
        output.write(byteArrayOf(FEND.toByte(), CMD_DATA.toByte()) +
            packet.toAX25Frame() + FEND.toByte())
        output.flush()
    }

    fun writeFrequency(frequencyMhz: Float) {
        val frequencyHz = (frequencyMhz * 1_000_000).toLong()
        val frame = ByteArrayOutputStream(12)
        frame.write(FEND)
        frame.write(CONTROL_COMMAND)
        frame.write(FREQ)
        for (shift in 24 downTo 0 step 8) {
            val byte = ((frequencyHz shr shift) and 0xff).toInt()
            if (byte == FEND) {
                frame.write(FESC)
                frame.write(TFEND)
            } else {
                frame.write(byte)
            }
        }
        frame.write(FEND)
        output.write(frame.toByteArray())
        output.flush()
    }

    companion object {
        private const val TAG = "APRSdroid.KissProto"
        private const val FEND = 0xc0
        private const val FESC = 0xdb
        private const val TFEND = 0xdc
        private const val TFESC = 0xdd
        private const val CMD_DATA = 0x00
        private const val CONTROL_COMMAND = 0x06
        private const val FREQ = 0xea
    }
}
