package org.aprsdroid.app

import android.app.Activity
import android.app.Application
import android.os.Build
import android.os.Bundle

class APRSdroidApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        MapModes.applyGoogleMapsKey(this)
        ServiceNotifier.setupChannels(this)
        if (Build.VERSION.SDK_INT >= 35) {
            registerActivityLifecycleCallbacks(object : ActivityLifecycleCallbacks {
                override fun onActivityPostCreated(activity: Activity, savedInstanceState: Bundle?) {
                    WindowInsetsLayout.install(activity)
                }

                override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = Unit
                override fun onActivityStarted(activity: Activity) = Unit
                override fun onActivityResumed(activity: Activity) = Unit
                override fun onActivityPaused(activity: Activity) = Unit
                override fun onActivityStopped(activity: Activity) = Unit
                override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit
                override fun onActivityDestroyed(activity: Activity) = Unit
            })
        }
    }
}
