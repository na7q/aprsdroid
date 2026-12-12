package org.aprsdroid.app

import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import org.aprsdroid.app.settings.R

object PermissionRequests {
    @JvmStatic
    fun request(activity: Activity, permissions: Array<String>, action: Int): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M ||
            permissions.all { activity.checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }) {
            return true
        }
        activity.requestPermissions(permissions, action)
        return false
    }

    @JvmStatic
    fun denied(permissions: Array<String>, results: IntArray): Set<String> =
        permissions.filterIndexed { index, _ ->
            results.getOrNull(index) != PackageManager.PERMISSION_GRANTED
        }.toSet()

    @JvmStatic
    fun showFailure(activity: Activity, title: Int, permissions: Iterable<String>, onCancel: Runnable) {
        val message = buildString {
            append(activity.getString(R.string.no_perm_text))
            append("\n\n")
            for (permission in permissions) {
                append("- ")
                append(label(activity.packageManager, permission))
                append('\n')
            }
        }
        AlertDialog.Builder(activity)
            .setIcon(android.R.drawable.ic_dialog_alert)
            .setTitle(title)
            .setMessage(message)
            .setPositiveButton(R.string.preferences) { _, _ ->
                activity.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS)
                    .setData(Uri.fromParts("package", activity.packageName, null)))
            }
            .setNegativeButton(android.R.string.cancel) { _, _ -> onCancel.run() }
            .show()
    }

    private fun label(manager: PackageManager, permission: String): String = try {
        manager.getPermissionInfo(permission, 0).loadLabel(manager).toString()
    } catch (error: PackageManager.NameNotFoundException) {
        permission.substringAfterLast('.')
    }
}
