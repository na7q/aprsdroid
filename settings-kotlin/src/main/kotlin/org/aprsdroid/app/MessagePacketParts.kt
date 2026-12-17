package org.aprsdroid.app

internal object MessagePacketParts {
    @JvmStatic
    fun split(text: String, limit: Int): List<String> {
        if (text.toByteArray(Charsets.UTF_8).size <= limit) return listOf(text)

        var digits = 1
        while (true) {
            val chunks = splitBody(text, limit - (2 * digits + 2))
            val total = chunks.size
            if (total.toString().length <= digits) {
                return chunks.mapIndexed { index, chunk -> "${index + 1}/$total $chunk" }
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
