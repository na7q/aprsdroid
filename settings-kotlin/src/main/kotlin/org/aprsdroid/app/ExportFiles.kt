package org.aprsdroid.app

import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Environment
import androidx.core.content.FileProvider
import java.io.File

@Suppress("DEPRECATION")
object ExportFiles {
    @JvmStatic
    fun directory(): File {
        val parent = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.KITKAT)
            Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOCUMENTS)
        else Environment.getExternalStorageDirectory()
        return File(parent, "APRSdroid")
    }

    @JvmStatic
    fun share(context: Context, file: File, filename: String) {
        val intent = Intent(Intent.ACTION_SEND).setType("text/plain")
            .putExtra(Intent.EXTRA_STREAM, FileProvider.getUriForFile(context, "org.aprsdroid.fileprovider", file))
            .putExtra(Intent.EXTRA_SUBJECT, filename)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        context.startActivity(Intent.createChooser(intent, file.toString()))
    }
}
