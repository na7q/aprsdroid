package org.aprsdroid.app

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.ImageDecoder
import android.graphics.drawable.Icon
import android.media.ThumbnailUtils
import android.net.Uri
import android.os.Build
import android.provider.ContactsContract.Contacts
import android.util.AtomicFile
import android.util.LruCache
import android.view.ViewOutlineProvider
import android.widget.ImageView
import java.io.File
import java.io.IOException
import java.util.Locale
import org.aprsdroid.app.settings.R

internal object MessageAvatars {
    private const val MAX_PHOTO_SIZE = 256
    private val photos = LruCache<String, Bitmap>(32)
    private val fallbackColors = intArrayOf(
        0xFF365367.toInt(), 0xFF345951.toInt(), 0xFF4D593D.toInt(), 0xFF6A5139.toInt(),
        0xFF684353.toInt(), 0xFF514869.toInt(), 0xFF4A506C.toInt(), 0xFF65493F.toInt()
    )

    private fun key(call: String) = Uri.encode(call.toUpperCase(Locale.ROOT))

    private fun fallbackColor(call: String): Int =
        fallbackColors[(key(call).hashCode() and Int.MAX_VALUE) % fallbackColors.size]

    @android.annotation.TargetApi(Build.VERSION_CODES.O)
    fun bubbleIcon(context: Context, call: String): Icon {
        photo(context, call)?.let { return Icon.createWithAdaptiveBitmap(it) }
        val size = 108
        val bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
        bitmap.eraseColor(fallbackColor(call))
        // Android masks the adaptive icon. Center the same glyph used by the conversation list.
        val glyph = requireNotNull(context.getDrawable(R.drawable.message_avatar_person))
        val inset = 34
        glyph.setBounds(inset, inset, size - inset, size - inset)
        glyph.draw(Canvas(bitmap))
        return Icon.createWithAdaptiveBitmap(bitmap)
    }

    private fun file(context: Context, call: String) =
        AtomicFile(File(File(context.filesDir, "message-avatars"), key(call) + ".png"))

    fun photo(context: Context, call: String): Bitmap? {
        val key = key(call)
        photos.get(key)?.let { return it }
        return try {
            file(context, call).openRead().use { BitmapFactory.decodeStream(it) }?.also { photos.put(key, it) }
        } catch (_: IOException) {
            null
        }
    }

    fun bind(view: ImageView, call: String) {
        val bitmap = photo(view.context, call)
        view.outlineProvider = ViewOutlineProvider.BACKGROUND
        view.clipToOutline = true
        if (bitmap == null) {
            view.backgroundTintList = ColorStateList.valueOf(fallbackColor(call))
            view.scaleType = ImageView.ScaleType.CENTER
            view.setImageResource(R.drawable.message_avatar_person)
        } else {
            view.backgroundTintList = null
            view.scaleType = ImageView.ScaleType.CENTER_CROP
            view.setImageBitmap(bitmap)
        }
    }

    fun saveContactPhoto(context: Context, call: String, contact: Uri): Boolean {
        val bitmap = Contacts.openContactPhotoInputStream(context.contentResolver, contact, false)
            ?.use { BitmapFactory.decodeStream(it) } ?: return false
        return savePhoto(context, call, bitmap)
    }

    fun saveGalleryPhoto(context: Context, call: String, image: Uri): Boolean {
        val resolver = context.contentResolver
        val bitmap = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            ImageDecoder.decodeBitmap(ImageDecoder.createSource(resolver, image)) { decoder, info, _ ->
                val size = info.size
                val longest = maxOf(size.width, size.height)
                if (longest > MAX_PHOTO_SIZE) {
                    val scale = MAX_PHOTO_SIZE.toDouble() / longest
                    decoder.setTargetSize(maxOf(1, (size.width * scale).toInt()),
                        maxOf(1, (size.height * scale).toInt()))
                }
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            }
        } else {
            val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            resolver.openInputStream(image)?.use { BitmapFactory.decodeStream(it, null, options) }
            val longest = maxOf(options.outWidth, options.outHeight)
            if (longest <= 0) return false
            options.inJustDecodeBounds = false
            options.inSampleSize = 1
            while (longest / options.inSampleSize > MAX_PHOTO_SIZE * 2) options.inSampleSize *= 2
            resolver.openInputStream(image)?.use { BitmapFactory.decodeStream(it, null, options) }
        } ?: return false
        return savePhoto(context, call, bitmap)
    }

    fun savePhoto(context: Context, call: String, bitmap: Bitmap): Boolean {
        val size = minOf(MAX_PHOTO_SIZE, bitmap.width, bitmap.height)
        val thumbnail = ThumbnailUtils.extractThumbnail(bitmap, size, size)
        val target = file(context, call)
        val output = target.startWrite()
        try {
            if (!thumbnail.compress(Bitmap.CompressFormat.PNG, 100, output))
                throw IOException("Unable to save avatar thumbnail")
            target.finishWrite(output)
        } catch (error: Exception) {
            target.failWrite(output)
            throw error
        }
        photos.put(key(call), thumbnail)
        return true
    }

    fun clear(context: Context, call: String) {
        file(context, call).delete()
        photos.remove(key(call))
    }
}
