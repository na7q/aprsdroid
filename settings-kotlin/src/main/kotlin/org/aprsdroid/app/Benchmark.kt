package org.aprsdroid.app

import android.util.Log

object Benchmark {
    @JvmStatic
    fun measure(tag: String, block: Runnable) {
        val start = System.currentTimeMillis()
        try {
            block.run()
        } finally {
            val elapsedSeconds = (System.currentTimeMillis() - start) / 1000.0
            Log.d(tag, String.format(java.util.Locale.ROOT, "execution time: %.3f s", elapsedSeconds))
        }
    }
}
