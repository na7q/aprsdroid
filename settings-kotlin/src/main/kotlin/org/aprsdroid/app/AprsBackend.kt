package org.aprsdroid.app

import android.Manifest
import android.os.Build
import java.io.InputStream
import java.io.OutputStream
import java.net.URLDecoder
import java.nio.charset.Charset
import java.util.regex.Pattern
import org.aprsdroid.app.settings.R

object AprsBackend {
    const val DEFAULT_CONNTYPE = ConnectionTypes.DEFAULT_CONNECTION
    const val PASSCODE_NONE = 0
    const val PASSCODE_OPTIONAL = 1
    const val PASSCODE_REQUIRED = 2

    class BackendInfo(
        val name: String,
        val preferenceResource: Int,
        @JvmField val needPasscode: Int = PASSCODE_NONE,
        val permissions: Set<String> = emptySet()
    )

    private val bluetoothPermission = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S)
        Manifest.permission.BLUETOOTH_CONNECT else Manifest.permission.BLUETOOTH_ADMIN
    private val audio = setOf(Manifest.permission.RECORD_AUDIO)
    private val bluetooth = setOf(bluetoothPermission)
    private val backends = listOf(
        BackendInfo("udp", R.xml.backend_udp, PASSCODE_REQUIRED),
        BackendInfo("http", R.xml.backend_http, PASSCODE_REQUIRED),
        BackendInfo("afsk300", 0, permissions = audio),
        BackendInfo("varahf", 0, permissions = audio),
        BackendInfo("afsk300.trusdx", 0),
        BackendInfo("afsk300.ic7100", 0, permissions = audio),
        BackendInfo("varahf.cm108", R.xml.backend_cm108, permissions = audio),
        BackendInfo("varahf.ic7100", 0, permissions = audio),
        BackendInfo("varahf.trusdx", 0),
        BackendInfo("afsk300.digirig", R.xml.backend_digirig, permissions = audio),
        BackendInfo("varahf.digirig", R.xml.backend_digirig, permissions = audio),
        BackendInfo("vox", 0, permissions = audio),
        BackendInfo("ic7100", 0, permissions = audio),
        BackendInfo("tcp", R.xml.backend_tcp, PASSCODE_OPTIONAL),
        BackendInfo("bluetooth", R.xml.backend_bluetooth, permissions = bluetooth),
        BackendInfo("ble", R.xml.backend_ble, permissions = bluetooth),
        BackendInfo("tcpip", R.xml.backend_tcptnc),
        BackendInfo("usb", R.xml.backend_usb),
        BackendInfo("digirig", R.xml.backend_digirig, permissions = audio)
    ).associateBy { it.name }

    private val legacyConnections = mapOf(
        "tcp" to "aprsis-tcpip-tcp",
        "udp" to "aprsis-tcpip-udp",
        "http" to "aprsis-tcpip-http",
        "afsk" to "afsk-bluetooth-tcp",
        "bluetooth" to "kiss-bluetooth-tcp",
        "kenwood" to "kenwood-bluetooth-tcp",
        "tcptnc" to "kiss-tcpip-tcp",
        "usb" to "kiss-usb-tcp"
    )

    @JvmStatic
    fun upgradeBackend(name: String?): String = legacyConnections[name] ?: legacyConnections.getValue("tcp")

    @JvmStatic
    fun defaultBackendInfo(prefs: PrefsWrapper): BackendInfo {
        val protocol = prefs.getProto()
        val key = ConnectionTypes.linkPreference(protocol)
        val name = when (key) {
            "afsk300.ptt", "varahf.ptt" -> when (prefs.getString(key, "vox")) {
                "trusdx" -> "$protocol.trusdx"
                "ic7100" -> "$protocol.ic7100"
                "digirig" -> "$protocol.digirig"
                "cm108" -> if (protocol == "varahf") "varahf.cm108" else protocol
                else -> protocol
            }
            else -> prefs.getString(key, ConnectionTypes.DEFAULT_LINK)
        }
        return backends[name] ?: backends.getValue(DEFAULT_CONNTYPE)
    }

    @JvmStatic
    fun defaultBackendPermissions(prefs: PrefsWrapper): Set<String> = defaultBackendInfo(prefs).permissions
        .toMutableSet().apply {
            if (prefs.getProto() == "kenwood" && prefs.getBoolean("kenwood.gps", false)) {
                add(Manifest.permission.ACCESS_FINE_LOCATION)
                add(Manifest.permission.ACCESS_COARSE_LOCATION)
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) add(Manifest.permission.POST_NOTIFICATIONS)
        }

    @JvmStatic
    fun createUploader(host: PacketServiceHost, prefs: PrefsWrapper): PacketBackend =
        when (val name = defaultBackendInfo(prefs).name) {
            "udp" -> UdpUploader(prefs)
            "http" -> HttpPostUploader(prefs)
            "tcp", "tcpip" -> TcpUploader(host, prefs)
            else -> host.createRadioBackend(name, prefs)
        }

    @JvmStatic
    fun createProtocol(host: PacketServiceHost, input: InputStream, output: OutputStream): TncProto =
        when (host.prefs.getProto()) {
            "afsk", "afsk300", "varahf" -> AfskProto(output)
            "kiss" -> kissProtocol(host, input, output)
            "tnc2" -> Tnc2Proto(input, output)
            "kenwood" -> KenwoodProto(host, input, output)
            else -> Tnc2Proto(input, output).also {
                val login = host.prefs.getLoginString() + host.prefs.getFilterString(host.service)
                host.postAddPost(StorageDatabase.Post.TYPE_TX, R.string.p_conn_aprsis, login)
                it.writer.println(login)
            }
        }

    private val newline = Pattern.compile("\n")

    private fun kissProtocol(host: PacketServiceHost, input: InputStream, output: OutputStream): TncProto {
        val protocol = KissProto(input, output)
        val prefs = host.prefs
        val commands = URLDecoder.decode(prefs.getString("kiss.init", ""), "UTF-8")
        val delay = prefs.getStringInt("kiss.delay", 300)
        if (commands.isNotEmpty()) for (command in newline.split(commands)) {
            host.postAddPost(StorageDatabase.Post.TYPE_TX, R.string.p_tnc_init, command)
            output.write(command.toByteArray(Charset.defaultCharset()))
            output.write('\r'.toInt())
            output.write('\n'.toInt())
            Thread.sleep(delay.toLong())
        }
        if (prefs.getBoolean("freq_control", false) && prefs.getBackendName().contains("Bluetooth")) {
            protocol.writeFrequency(prefs.getStringFloat("frequency_control_value", 144.390f))
        }
        require(prefs.getCallsign().length <= 6) { host.service.getString(R.string.e_toolong_callsign) }
        return protocol
    }

    fun protocolPreferenceResource(prefs: PrefsWrapper): Int = when (prefs.getProto()) {
        "afsk" -> R.xml.proto_afsk
        "afsk300" -> R.xml.proto_afsk300
        "varahf" -> R.xml.proto_varahf
        "kiss" -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) R.xml.proto_kiss_ble else R.xml.proto_kiss
        "tnc2" -> R.xml.proto_tnc2
        "kenwood" -> R.xml.proto_kenwood
        else -> R.xml.proto_aprsis
    }
}
