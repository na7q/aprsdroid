package org.aprsdroid.app

import java.io.BufferedReader
import java.io.InputStream
import java.io.InputStreamReader
import java.io.OutputStream
import java.io.OutputStreamWriter
import java.io.PrintWriter
import net.ab0oo.aprs.parser.APRSPacket

open class Tnc2Proto(input: InputStream, output: OutputStream) : TncProto(output) {
    val reader = BufferedReader(InputStreamReader(input), 256)
    val writer = PrintWriter(OutputStreamWriter(output), true)

    override fun readPacket(): String? = reader.readLine()

    override fun writePacket(packet: APRSPacket) {
        writer.println(packet)
    }
}
