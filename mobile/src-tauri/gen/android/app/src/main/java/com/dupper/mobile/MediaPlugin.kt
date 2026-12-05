package com.dupper.mobile

import android.Manifest
import android.app.Activity
import android.content.ContentUris
import android.content.ContentValues
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.util.Size
import androidx.activity.result.ActivityResult
import androidx.activity.result.IntentSenderRequest
import androidx.core.content.FileProvider
import app.tauri.PermissionState
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.security.MessageDigest

@InvokeArg
class MediaRef {
    var id: Long = 0
    var video: Boolean = false
}

@InvokeArg
class MediaRefs {
    var items: Array<MediaRef> = arrayOf()
}

@InvokeArg
class ThumbArgs {
    var id: Long = 0
    var video: Boolean = false
    var size: Int = 256
}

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
@TauriPlugin(
    permissions = [
        Permission(strings = [Manifest.permission.READ_MEDIA_IMAGES, Manifest.permission.READ_MEDIA_VIDEO], alias = "media"),
        Permission(strings = [Manifest.permission.READ_EXTERNAL_STORAGE], alias = "storage"),
    ],
)
class MediaPlugin(private val activity: Activity) : Plugin(activity) {
    private val alias get() = if (Build.VERSION.SDK_INT >= 33) "media" else "storage"

    private fun uriOf(ref: MediaRef): Uri = ContentUris.withAppendedId(
        if (ref.video) MediaStore.Video.Media.EXTERNAL_CONTENT_URI else MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
        ref.id,
    )

    /** Every photo and video on the phone, newest first (asks for access the first time). */
    @Command
    fun listMedia(invoke: Invoke) {
        if (getPermissionState(alias) != PermissionState.GRANTED) {
            requestPermissionForAlias(alias, invoke, "listMediaAfterPermission")
            return
        }
        listMediaNow(invoke)
    }

    @PermissionCallback
    private fun listMediaAfterPermission(invoke: Invoke) {
        if (getPermissionState(alias) == PermissionState.GRANTED) {
            listMediaNow(invoke)
        } else {
            invoke.reject("Sin permiso para ver las fotos del teléfono")
        }
    }

    private fun listMediaNow(invoke: Invoke) {
        Thread {
            try {
                val out = JSArray()
                for (video in listOf(false, true)) {
                    val collection = if (video) MediaStore.Video.Media.EXTERNAL_CONTENT_URI else MediaStore.Images.Media.EXTERNAL_CONTENT_URI
                    val projection = arrayOf(
                        MediaStore.MediaColumns._ID,
                        MediaStore.MediaColumns.DISPLAY_NAME,
                        MediaStore.MediaColumns.SIZE,
                        MediaStore.MediaColumns.DATE_TAKEN,
                        MediaStore.MediaColumns.DATE_MODIFIED,
                        MediaStore.MediaColumns.WIDTH,
                        MediaStore.MediaColumns.HEIGHT,
                        MediaStore.MediaColumns.BUCKET_DISPLAY_NAME,
                        MediaStore.MediaColumns.MIME_TYPE,
                    )
                    activity.contentResolver.query(collection, projection, null, null, null)?.use { c ->
                        while (c.moveToNext()) {
                            val item = JSObject()
                            item.put("id", c.getLong(0))
                            item.put("video", video)
                            item.put("name", c.getString(1) ?: "")
                            item.put("size", c.getLong(2))
                            val taken = c.getLong(3)
                            item.put("date", if (taken > 0) taken else c.getLong(4) * 1000)
                            item.put("width", c.getInt(5))
                            item.put("height", c.getInt(6))
                            item.put("album", c.getString(7) ?: "")
                            item.put("mime", c.getString(8) ?: "")
                            out.put(item)
                        }
                    }
                }
                val ret = JSObject()
                ret.put("items", out)
                invoke.resolve(ret)
            } catch (e: Exception) {
                invoke.reject(e.message ?: "No se pudieron leer las fotos")
            }
        }.start()
    }

    /** A JPEG preview in the app's cache; returns its path. */
    @Command
    fun thumbnail(invoke: Invoke) {
        val args = invoke.parseArgs(ThumbArgs::class.java)
        try {
            val dir = File(activity.cacheDir, "phone-thumbs").apply { mkdirs() }
            val file = File(dir, "${if (args.video) "v" else "i"}${args.id}_${args.size}.jpg")
            if (!file.exists()) {
                val ref = MediaRef().apply { id = args.id; video = args.video }
                val bitmap = activity.contentResolver.loadThumbnail(uriOf(ref), Size(args.size, args.size), null)
                file.outputStream().use { bitmap.compress(Bitmap.CompressFormat.JPEG, 82, it) }
            }
            val ret = JSObject()
            ret.put("path", file.absolutePath)
            invoke.resolve(ret)
        } catch (e: Exception) {
            invoke.reject(e.message ?: "Sin vista previa")
        }
    }

    /** SHA-256 of each file (for exact duplicates). */
    @Command
    fun hashFiles(invoke: Invoke) {
        val args = invoke.parseArgs(MediaRefs::class.java)
        Thread {
            val out = JSArray()
            val buf = ByteArray(1 shl 16)
            for (ref in args.items) {
                try {
                    val digest = MessageDigest.getInstance("SHA-256")
                    activity.contentResolver.openInputStream(uriOf(ref))!!.use { input ->
                        while (true) {
                            val n = input.read(buf)
                            if (n <= 0) break
                            digest.update(buf, 0, n)
                        }
                    }
                    out.put(digest.digest().joinToString("") { "%02x".format(it) })
                } catch (e: Exception) {
                    out.put("")
                }
            }
            val ret = JSObject()
            ret.put("hashes", out)
            invoke.resolve(ret)
        }.start()
    }

    /** A 64-bit difference hash of each photo (for similar ones), as 16 hex digits. */
    @Command
    fun imageHashes(invoke: Invoke) {
        val args = invoke.parseArgs(MediaRefs::class.java)
        Thread {
            val out = JSArray()
            for (ref in args.items) {
                try {
                    val small = activity.contentResolver.loadThumbnail(uriOf(ref), Size(96, 96), null)
                    val grid = Bitmap.createScaledBitmap(small, 9, 8, true)
                    var bits = 0L
                    for (y in 0 until 8) {
                        for (x in 0 until 8) {
                            val a = grid.getPixel(x, y)
                            val b = grid.getPixel(x + 1, y)
                            val la = (a shr 16 and 0xff) * 299 + (a shr 8 and 0xff) * 587 + (a and 0xff) * 114
                            val lb = (b shr 16 and 0xff) * 299 + (b shr 8 and 0xff) * 587 + (b and 0xff) * 114
                            bits = (bits shl 1) or (if (la > lb) 1L else 0L)
                        }
                    }
                    out.put(String.format("%016x", bits))
                } catch (e: Exception) {
                    out.put("")
                }
            }
            val ret = JSObject()
            ret.put("hashes", out)
            invoke.resolve(ret)
        }.start()
    }

    /** Moves files to Android's trash (kept 30 days) after the system asks. */
    @Command
    fun trash(invoke: Invoke) {
        val args = invoke.parseArgs(MediaRefs::class.java)
        try {
            val uris = args.items.map { uriOf(it) }
            val pending = if (Build.VERSION.SDK_INT >= 30) {
                MediaStore.createTrashRequest(activity.contentResolver, uris, true)
            } else {
                throw Exception("La papelera necesita Android 11 o posterior")
            }
            startIntentSenderForResult(invoke, IntentSenderRequest.Builder(pending.intentSender).build(), "trashResult")
        } catch (e: Exception) {
            invoke.reject(e.message ?: "No se pudo mover a la papelera")
        }
    }

    @ActivityCallback
    private fun trashResult(invoke: Invoke, result: ActivityResult) {
        val ret = JSObject()
        ret.put("done", result.resultCode == Activity.RESULT_OK)
        invoke.resolve(ret)
    }

    /** Opens a photo or video in the system's app. */
    @Command
    fun open(invoke: Invoke) {
        val ref = invoke.parseArgs(MediaRef::class.java)
        try {
            val view = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uriOf(ref), if (ref.video) "video/*" else "image/*")
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            activity.startActivity(view)
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject(e.message ?: "No se pudo abrir")
        }
    }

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
