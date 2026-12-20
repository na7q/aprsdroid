package org.aprsdroid.app

import android.os.Handler
import android.os.Looper
import androidx.annotation.MainThread
import java.util.concurrent.atomic.AtomicBoolean

/** Refreshes database-backed screens after packet or display preference changes. */
internal object PacketUpdates {
    private val main = Handler(Looper.getMainLooper())
    private val listeners = mutableSetOf<LocationReceiver2<*>>()
    private val queued = AtomicBoolean()

    @MainThread
    fun subscribe(loader: LocationReceiver2<*>) {
        listeners.add(loader)
    }

    @MainThread
    fun unsubscribe(loader: LocationReceiver2<*>) {
        listeners.remove(loader)
    }

    fun notifyChanged() {
        if (!queued.compareAndSet(false, true)) return
        main.post {
            queued.set(false)
            listeners.toList().forEach { it.startTask(null) }
        }
    }
}
