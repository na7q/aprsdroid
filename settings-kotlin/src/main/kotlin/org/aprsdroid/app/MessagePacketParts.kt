package org.aprsdroid.app

internal object MessagePacketParts {
    @JvmStatic
    fun split(text: String, limit: Int): List<String> {
        if (text.toByteArray(Charsets.UTF_8).size <= limit) return listOf(text)

        return requireNotNull(splitNumbered(text, limit, ""))
    }

    @JvmStatic
    fun splitFor(destination: String, text: String, limit: Int, repeatSmsRoute: Boolean): List<String>? {
        if (!repeatSmsRoute || !destination.equals("SMS", ignoreCase = true)) return split(text, limit)
        if (text.toByteArray(Charsets.UTF_8).size <= limit) return listOf(text)
        val separator = text.indexOf(' ')
        if (separator < 2 || !text.startsWith('@')) return null
        val route = text.substring(0, separator)
        if (route.any { it.isWhitespace() }) return null
        val body = text.substring(separator + 1)
        if (body.isBlank()) return null
        return splitNumbered(body, limit, "$route ")
    }

    @JvmStatic
    fun joinOutgoing(parts: List<String>): String {
        val route = parts.first().takeIf { it.startsWith('@') }?.substringBefore(' ')?.plus(" ").orEmpty()
        return route + parts.joinToString("") { it.removePrefix(route).substringAfter(' ') }
    }

    private fun splitNumbered(text: String, limit: Int, prefix: String): List<String>? {
        val prefixBytes = prefix.toByteArray(Charsets.UTF_8).size
        var digits = 1
        while (true) {
            val capacity = limit - prefixBytes - (2 * digits + 2)
            if (capacity < 4) return null
            val chunks = splitBody(text, capacity)
            val total = chunks.size
            if (total.toString().length <= digits) {
                return chunks.mapIndexed { index, chunk -> "$prefix${index + 1}/$total $chunk" }
            }
            digits = total.toString().length
        }
    }

    private fun splitBody(text: String, capacity: Int): List<String> {
        require(capacity >= 4)
        val chunks = mutableListOf<String>()
        var start = 0
        while (start < text.length) {
            var end = start
            var bytes = 0
            var wordEnd = start
            while (end < text.length) {
                val point = text.codePointAt(end)
                val width = when {
                    point <= 0x7f -> 1
                    point <= 0x7ff -> 2
                    point <= 0xffff -> 3
                    else -> 4
                }
                if (bytes + width > capacity) break
                bytes += width
                end += Character.charCount(point)
                if (bytes >= capacity / 2 && Character.isWhitespace(point)) wordEnd = end
            }
            if (end < text.length && wordEnd > start) end = wordEnd
            chunks.add(text.substring(start, end))
            start = end
        }
        return chunks
    }
}
