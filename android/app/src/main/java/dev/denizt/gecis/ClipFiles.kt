package dev.denizt.gecis

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.Binder
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import java.io.File
import java.io.FileNotFoundException

/**
 * The files and images copied on the laptop, served to the phone's apps: `content://dev.denizt.gecis.clip/<id>/<name>`.
 * The laptop writes them (`content write`, as the shell user: no one else may), then [Clip] puts their URIs on the
 * clipboard; any app may read them, as it may the clipboard. A new batch replaces older ones (the last two kept, in
 * case one is still being read).
 */
class ClipFiles : ContentProvider() {
    override fun onCreate() = true

    private fun file(uri: Uri): File {
        val seg = uri.pathSegments
        if (seg.size != 2 || seg.any { it.isEmpty() || it == "." || it == ".." || '/' in it }) {
            throw FileNotFoundException(uri.toString())
        }
        return File(File(root(context!!), seg[0]), seg[1])
    }

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        val f = file(uri)
        if ('w' !in mode) {
            return ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_ONLY)
        }
        if (Binder.getCallingUid() != SHELL_UID) throw SecurityException("only the laptop (adb shell) writes here")
        val dir = f.parentFile!!
        if (!dir.exists()) made(context!!, dir)
        return ParcelFileDescriptor.open(
            f,
            ParcelFileDescriptor.MODE_WRITE_ONLY or ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_TRUNCATE,
        )
    }

    override fun getType(uri: Uri): String {
        val ext = uri.lastPathSegment?.substringAfterLast('.', "")?.lowercase().orEmpty()
        return MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
    }

    override fun query(uri: Uri, projection: Array<String>?, selection: String?, args: Array<String>?, sort: String?): Cursor {
        val f = file(uri)
        val cols = projection ?: arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        return MatrixCursor(cols, 1).apply {
            addRow(cols.map {
                when (it) {
                    OpenableColumns.DISPLAY_NAME -> f.name
                    OpenableColumns.SIZE -> f.length()
                    else -> null
                }
            })
        }
    }

    override fun insert(uri: Uri, values: ContentValues?) = null
    override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<String>?) = 0
    override fun delete(uri: Uri, selection: String?, args: Array<String>?) = 0

    companion object {
        const val AUTHORITY = "dev.denizt.gecis.clip"

        private fun root(ctx: Context) = File(ctx.cacheDir, "clip")

        /** Makes [dir] under the root, and clears out all but the newest other one. */
        private fun made(ctx: Context, dir: File) {
            dir.mkdirs()
            root(ctx).listFiles()?.filter { it != dir }?.sortedByDescending { it.lastModified() }?.drop(1)
                ?.forEach { it.deleteRecursively() }
        }

        private const val SHELL_UID = 2000
    }
}
