package com.blockrealm.studio

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File

@InvokeArg
class PickDirArgs {
    var title: String? = null
}

@InvokeArg
class PickFileArgs {
    var title: String? = null
    var multiple: Boolean = false
    var extensionsCsv: String? = null
}

/**
 * M18：Android 分区存储/SAF 桥接。
 * - 选目录：SAF 目录选择器（ACTION_OPEN_DOCUMENT_TREE），持久化授权并返回可映射的本机路径；
 * - 选文件：SAF 文件选择器，将 content:// 内容复制到应用私有 cache 后返回真实路径，交由核心层读取。
 */
@TauriPlugin
class SafPlugin(private val activity: Activity) : Plugin(activity) {

    @Command
    fun pickDirectory(invoke: Invoke) {
        try {
            invoke.parseArgs(PickDirArgs::class.java)
            val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
                addFlags(
                    Intent.FLAG_GRANT_READ_URI_PERMISSION or
                        Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                        Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
                )
            }
            startActivityForResult(invoke, intent, "pickDirectoryResult")
        } catch (e: Exception) {
            invoke.reject(e.message ?: "无法打开目录选择器")
        }
    }

    @ActivityCallback
    fun pickDirectoryResult(invoke: Invoke, result: ActivityResult) {
        val data = result.data
        if (result.resultCode != Activity.RESULT_OK || data?.data == null) {
            invoke.reject("CANCELLED")
            return
        }
        try {
            val uri = data.data!!
            try {
                activity.contentResolver.takePersistableUriPermission(
                    uri,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                )
            } catch (_: Exception) {
                // 某些 DocumentProvider 不支持持久授权，忽略但继续返回路径
            }
            val out = JSObject()
            out.put("uri", uri.toString())
            out.put("displayName", treeDisplayName(uri))
            val path = treeUriToPath(uri)
            if (path != null) out.put("path", path)
            out.put("allFilesAccess", Environment.isExternalStorageManager())
            invoke.resolve(out)
        } catch (e: Exception) {
            invoke.reject(e.message ?: "读取所选目录失败")
        }
    }

    @Command
    fun pickFile(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(PickFileArgs::class.java)
            val exts = args.extensionsCsv
                ?.split(",")
                ?.map { it.trim().lowercase() }
                ?.filter { it.isNotEmpty() }
                ?: emptyList()
            val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = "*/*"
                putExtra(Intent.EXTRA_ALLOW_MULTIPLE, args.multiple)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                val mimes = mimeTypesFor(exts)
                if (mimes != null && mimes.isNotEmpty()) {
                    putExtra(Intent.EXTRA_MIME_TYPES, mimes)
                }
            }
            startActivityForResult(invoke, intent, "pickFileResult")
        } catch (e: Exception) {
            invoke.reject(e.message ?: "无法打开文件选择器")
        }
    }

    @ActivityCallback
    fun pickFileResult(invoke: Invoke, result: ActivityResult) {
        val data = result.data
        if (result.resultCode != Activity.RESULT_OK || data == null) {
            invoke.reject("CANCELLED")
            return
        }
        val uris = mutableListOf<Uri>()
        val clip = data.clipData
        if (clip != null) {
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i).uri?.let { uris.add(it) }
            }
        } else if (data.data != null) {
            uris.add(data.data!!)
        }
        if (uris.isEmpty()) {
            invoke.reject("CANCELLED")
            return
        }
        try {
            val files = JSArray()
            for (uri in uris) {
                val name = displayName(uri) ?: "picked-${System.currentTimeMillis()}"
                val file = copyUriToCache(uri, name)
                if (file == null) {
                    invoke.reject("读取所选文件失败：无法打开 $uri")
                    return
                }
                val item = JSObject()
                item.put("path", file.absolutePath)
                item.put("name", name)
                item.put("sizeBytes", file.length())
                files.put(item)
            }
            val out = JSObject()
            out.put("files", files)
            invoke.resolve(out)
        } catch (e: Exception) {
            invoke.reject(e.message ?: "读取所选文件失败")
        }
    }

    private fun treeDisplayName(uri: Uri): String {
        return try {
            val docId = DocumentsContract.getTreeDocumentId(uri)
            docId.substringAfter(':', docId).ifEmpty { docId }
        } catch (_: Exception) {
            uri.lastPathSegment ?: uri.toString()
        }
    }

    /** 将 SAF 的 tree URI 映射为 /storage/... 本机路径（仅支持可映射的本地卷）。 */
    private fun treeUriToPath(uri: Uri): String? {
        return try {
            if (!DocumentsContract.isDocumentUri(activity, uri)) return null
            val docId = DocumentsContract.getTreeDocumentId(uri)
            val parts = docId.split(":", limit = 2)
            val volume = parts[0]
            val rel = if (parts.size > 1) parts[1] else ""
            val base = if (volume.equals("primary", ignoreCase = true)) {
                Environment.getExternalStorageDirectory().absolutePath
            } else {
                "/storage/$volume"
            }
            if (rel.isEmpty()) base else "$base/$rel"
        } catch (_: Exception) {
            null
        }
    }

    private fun displayName(uri: Uri): String? {
        return try {
            activity.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            }
        } catch (_: Exception) {
            null
        } ?: uri.lastPathSegment?.substringAfterLast('/')
    }

    private fun copyUriToCache(uri: Uri, name: String): File? {
        return try {
            val dir = File(activity.cacheDir, "saf-import").apply { mkdirs() }
            val safe = name.replace(Regex("[\\\\/:*?\"<>|\\u0000]"), "_").ifBlank { "picked.bin" }
            val target = File(dir, "${System.currentTimeMillis()}-$safe")
            val input = activity.contentResolver.openInputStream(uri) ?: return null
            input.use { ins -> target.outputStream().use { outs -> ins.copyTo(outs) } }
            target
        } catch (_: Exception) {
            null
        }
    }

    private fun mimeTypesFor(exts: List<String>): Array<String>? {
        if (exts.isEmpty()) return null
        val out = LinkedHashSet<String>()
        for (ext in exts) {
            val mapped = when (ext) {
                "jar" -> "application/java-archive"
                "zip", "mrpack", "mczip" -> "application/zip"
                "json" -> "application/json"
                else -> MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)
            }
            if (mapped == null) return null
            out.add(mapped)
        }
        out.add("application/octet-stream")
        return out.toTypedArray()
    }
}
