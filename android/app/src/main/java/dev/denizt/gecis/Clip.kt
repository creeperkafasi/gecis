package dev.denizt.gecis

import android.content.ClipData
import android.content.ClipDescription
import android.net.Uri
import android.os.Binder
import android.os.IBinder
import android.os.Parcel
import org.json.JSONArray
import org.json.JSONObject
import kotlin.system.exitProcess

/**
 * The shared clipboard, phone side. Not part of the app: the laptop runs it from our APK as the shell user
 * (`adb shell CLASSPATH=<apk> app_process / dev.denizt.gecis.Clip`), because an app in the background can't read the
 * clipboard and the shell can. JSON lines: in, `{"t":"set","text":…}` is the laptop's clipboard, put here; out,
 * `{"t":"clip","text":…}` each time the phone's changes. Files and images go as their URIs, `{"t":"files","items":
 * [{"uri":…,"mime":…}]}` both ways: the laptop reads the phone's with `content read` (reading the clip granted us
 * them), and writes its own into [ClipFiles] first. Android says "Shell pasted from your clipboard" once for each
 * clip read here, unless the laptop set it.
 *
 * The clipboard service is reached through hidden API (IClipboard), whose calls gained arguments over the versions; the
 * ones we don't care about are filled in by type.
 */
object Clip {
    private const val PKG = "com.android.shell"
    private val lock = Object()
    private var last: String? = null // the last text (or URIs) sent or set, not to be sent back

    @JvmStatic
    fun main(args: Array<String>) {
        val binder = Class.forName("android.os.ServiceManager").getMethod("getService", String::class.java).invoke(null, "clipboard")
        val board = Class.forName("android.content.IClipboard\$Stub").getMethod("asInterface", IBinder::class.java).invoke(null, binder)!!

        /** [name] on the clipboard service: [given] first, then the calling package, nulls for the other strings
         *  (attribution tag), 0 for the ints (user, device). */
        fun call(name: String, vararg given: Any): Any? {
            val m = board.javaClass.methods.first { it.name == name }
            var pkg = true
            val all = m.parameterTypes.mapIndexed { i, t ->
                when {
                    i < given.size -> given[i]
                    t == String::class.java -> if (pkg) PKG.also { pkg = false } else null
                    else -> 0
                }
            }
            return m.invoke(board, *all.toTypedArray())
        }

        // IOnPrimaryClipChangedListener has one (oneway) call: a bare binder answers it
        val listener = object : Binder() {
            override fun onTransact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean {
                if (code != FIRST_CALL_TRANSACTION) return super.onTransact(code, data, reply, flags)
                val clip = call("getPrimaryClip") as ClipData? ?: return true
                if (clip.itemCount == 0) return true
                val uris = (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
                val msg: JSONObject
                val key: String
                if (uris.isNotEmpty()) {
                    val d = clip.description
                    val items = JSONArray()
                    uris.forEachIndexed { i, u ->
                        // one type per item if it lists that many, else its first for all
                        val mime = d.getMimeType(if (d.mimeTypeCount == uris.size) i else 0)
                        items.put(JSONObject().put("uri", u.toString()).put("mime", mime))
                    }
                    msg = JSONObject().put("t", "files").put("items", items)
                    key = uris.joinToString("\n")
                } else {
                    val text = clip.getItemAt(0).text?.toString()
                    if (text.isNullOrEmpty()) return true
                    msg = JSONObject().put("t", "clip").put("text", text)
                    key = text
                }
                synchronized(lock) {
                    if (key == last) return true
                    last = key
                    println(msg)
                    System.out.flush()
                }
                return true
            }
        }
        val proxy = Class.forName("android.content.IOnPrimaryClipChangedListener\$Stub")
            .getMethod("asInterface", IBinder::class.java).invoke(null, listener)!!
        call("addPrimaryClipChangedListener", proxy)

        System.`in`.bufferedReader().forEachLine { line ->
            val m = try { JSONObject(line) } catch (_: Exception) { return@forEachLine }
            when (m.optString("t")) {
                "set" -> {
                    val text = m.optString("text")
                    synchronized(lock) { last = text }
                    call("setPrimaryClip", ClipData.newPlainText("gecis", text))
                }
                "files" -> {
                    val a = m.optJSONArray("items") ?: return@forEachLine
                    val items = (0 until a.length()).map { a.getJSONObject(it) }
                    if (items.isEmpty()) return@forEachLine
                    val uris = items.map { Uri.parse(it.getString("uri")) }
                    val mimes = items.map { it.optString("mime", "application/octet-stream") }.distinct()
                    val clip = ClipData(ClipDescription("gecis", mimes.toTypedArray()), ClipData.Item(uris[0]))
                    uris.drop(1).forEach { clip.addItem(ClipData.Item(it)) }
                    synchronized(lock) { last = uris.joinToString("\n") }
                    call("setPrimaryClip", clip)
                }
            }
        }
        exitProcess(0) // the laptop went: the binder threads would keep us
    }
}
