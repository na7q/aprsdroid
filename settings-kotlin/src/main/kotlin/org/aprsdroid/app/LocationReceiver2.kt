package org.aprsdroid.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.AsyncTask

@Suppress("DEPRECATION")
class LocationReceiver2<Result>(private val loader: Loader<Result>) : BroadcastReceiver() {
    interface Loader<Result> {
        fun load(intent: Intent?): Result
        fun finish(result: Result)
        fun cancel(result: Result)
    }

    private var pending = 0

    fun startTask(intent: Intent?) {
        pending++
        if (pending == 1) LoadTask(intent).execute()
    }

    override fun onReceive(context: Context, intent: Intent) {
        startTask(intent)
    }

    private inner class LoadTask(private val intent: Intent?) : AsyncTask<Void, Void, Result>() {
        override fun doInBackground(vararg args: Void?): Result {
            val result = loader.load(intent)
            if (isCancelled) loader.cancel(result)
            return result
        }

        override fun onPostExecute(result: Result) {
            loader.finish(result)
            val reload = pending > 1
            pending = 0
            if (reload) startTask(intent)
        }
    }
}
