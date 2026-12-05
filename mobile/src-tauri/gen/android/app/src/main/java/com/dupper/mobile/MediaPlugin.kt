package com.dupper.mobile

import android.app.Activity
import android.content.ContentValues
import android.content.Intent
import android.provider.MediaStore
import androidx.core.content.FileProvider
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File

@InvokeArg
class FileArgs {
    /** A file in the app's cache. */
    lateinit var path: String
    lateinit var name: String
    lateinit var mime: String
}

/**
 * Android's side of Dupper: saving a photo or video from the NAS to the phone's
 * gallery (Pictures/Dupper, Movies/Dupper) and sharing it with another app.
 */
@TauriPlugin
class MediaPlugin(private val activity: Activity) : Plugin(activity) {
    @Command
    fun saveToGallery(invoke: Invoke) {
        val args = invoke.parseArgs(FileArgs::class.java)
        try {
            val video = args.mime.startsWith("video/")
            val values = ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, args.name)
                put(MediaStore.MediaColumns.MIME_TYPE, args.mime)
                put(MediaStore.MediaColumns.RELATIVE_PATH, (if (video) "Movies" else "Pictures") + "/Dupper")
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            }
            val collection = if (video) {
                MediaStore.Video.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
            } else {
                MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
            }
            val resolver = activity.contentResolver
            val uri = resolver.insert(collection, values) ?: throw Exception("No se pudo crear el archivo en la galería")
            resolver.openOutputStream(uri)!!.use { out ->
                File(args.path).inputStream().use { it.copyTo(out) }
            }
            values.clear()
            values.put(MediaStore.MediaColumns.IS_PENDING, 0)
            resolver.update(uri, values, null, null)
            File(args.path).delete()
            val ret = JSObject()
            ret.put("uri", uri.toString())
            invoke.resolve(ret)
        } catch (e: Exception) {
            invoke.reject(e.message ?: "No se pudo guardar")
        }
    }

    @Command
    fun share(invoke: Invoke) {
        val args = invoke.parseArgs(FileArgs::class.java)
        try {
            val uri = FileProvider.getUriForFile(activity, activity.packageName + ".fileprovider", File(args.path))
            val send = Intent(Intent.ACTION_SEND).apply {
                type = args.mime
                putExtra(Intent.EXTRA_STREAM, uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            activity.startActivity(Intent.createChooser(send, args.name))
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject(e.message ?: "No se pudo compartir")
        }
    }
}
