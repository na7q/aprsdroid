package org.aprsdroid.app

import android.util.Log
import net.ab0oo.aprs.parser.Parser

class DigipeaterService(private val prefs: PrefsWrapper, private val tag: String, private val sender: Sender) {
    interface Sender {
        fun send(packet: String)
    }

    private val recentDigipeats = mutableMapOf<String, Long>()

    fun processIncomingPost(post: String) {
        val backend = prefs.getBackendName()
        if (!backend.contains("KISS") && !backend.contains("AFSK")) return

        val packet = try {
            Parser.parse(post)
        } catch (error: Exception) {
            Log.e(tag, "Failed to parse packet: $post", error)
            return
        }

        if (!prefs.isDigipeaterEnabled()) {
            if (prefs.isRegenerateEnabled()) sender.send(packet.toString())
            return
        }

        val now = System.currentTimeMillis()
        val expiry = prefs.getStringInt("p.dedupe", 30) * 1000L
        val myCall = prefs.getCallSsid()
        try {
            val source = packet.sourceCall
            val destination = packet.destinationCall
            val payload = packet.aprsInformation.toString()
            val key = "$source>$destination:$payload"
            synchronized(recentDigipeats) {
                val iterator = recentDigipeats.entries.iterator()
                while (iterator.hasNext()) {
                    if (now - iterator.next().value >= expiry) iterator.remove()
                }
                if (myCall == source || key in recentDigipeats) return
                val path = updatedPath(packet.digiString, myCall,
                    prefs.getString("digipeater_path", "WIDE1,WIDE2") ?: "",
                    prefs.getBoolean("p.directonly", false)) ?: return
                sender.send("$source>$destination,$path:$payload")
                recentDigipeats[key] = System.currentTimeMillis()
            }
        } catch (error: Exception) {
            Log.e(tag, "Failed to digipeat packet: $post", error)
        }
    }

    companion object {
        private val HOPS = Regex(".*-(\\d+)\$")

        @JvmStatic
        fun updatedPath(path: String, myCall: String, aliases: String, directOnly: Boolean): String? {
            if (path.trim { it <= ' ' }.isEmpty()) return null
            val original = path.removePrefix(",")
            val components = original.split(',').filter { it.isNotEmpty() }
            if (components.any { it == "$myCall*" || (directOnly && '*' in it) }) return null
            val configured = aliases.split(',').filter { it.isNotEmpty() }.toSet()
            val result = mutableListOf<String>()
            var repeated = false
            for (component in components) {
                val firstUnused = result.isEmpty() || result.last().endsWith('*')
                val matches = component.substringBefore('-') in configured ||
                    component in configured || component == myCall
                val hops = if (!repeated && firstUnused && matches) HOPS.matchEntire(component) else null
                if (hops == null) {
                    result.add(component)
                    continue
                }
                val count = hops.groupValues[1].toInt()
                result.add("$myCall*")
                if (count != 1 && component != myCall) {
                    result.add(component.removeSuffix("-$count") + "-${count - 1}")
                }
                repeated = true
            }
            val updated = result.joinToString(",")
            return if (updated == original) null else updated
        }
    }
}
