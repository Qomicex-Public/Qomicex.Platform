// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

package com.qomicex.platform

import android.app.Activity
import android.app.Application
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.view.Surface
import android.webkit.MimeTypeMap
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.lang.ref.WeakReference

/**
 * Rust `qomicex-platform` 的 Kotlin 绑定。
 *
 * - 只做平台绑定：Context 目录、DNS、MulticastLock、JVM 引导、原生选择器，不含业务规则。
 * - 与 Rust 的 JNI 契约（`Java_com_qomicex_platform_PlatformBridge_*`）是 breaking change 边界。
 * - 不调用 `System.loadLibrary`：符号由宿主（Tauri cdylib）提供。
 */
object PlatformBridge {
    private lateinit var appContext: Context
    private var multicastLock: WifiManager.MulticastLock? = null
    private var multicastCount = 0

    private var activityRef: WeakReference<Activity>? = null
    private val pendingPickers = HashMap<Int, Long>()
    private var nextRequestCode = 0x5100
    private val mainHandler = Handler(Looper.getMainLooper())

    /** 必须在 `Application.onCreate` 中、Rust/Tauri 初始化之前调用。 */
    @JvmStatic
    fun init(context: Context) {
        appContext = context.applicationContext
        (appContext as? Application)?.registerActivityLifecycleCallbacks(
            object : Application.ActivityLifecycleCallbacks {
                override fun onActivityResumed(activity: Activity) {
                    activityRef = WeakReference(activity)
                }

                override fun onActivityDestroyed(activity: Activity) {
                    if (activityRef?.get() === activity) activityRef = null
                }

                override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) {}
                override fun onActivityStarted(activity: Activity) {}
                override fun onActivityPaused(activity: Activity) {}
                override fun onActivityStopped(activity: Activity) {}
                override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) {}
            },
        )
        nativeInitialize(
            appContext.filesDir.path,
            appContext.cacheDir.path,
            appContext.cacheDir.path,
        )
    }

    @JvmStatic
    fun dataDir(): String = appContext.filesDir.path

    @JvmStatic
    fun cacheDir(): String = appContext.cacheDir.path

    @JvmStatic
    fun tempDir(): String = appContext.cacheDir.path

    /** 返回 `"android-arm64"` / `"android-arm32"` / `"android-x64"`。 */
    @JvmStatic
    fun jrePlatform(): String = "android-" + primaryAbi()

    /** 外部可访问目录；存储不可用时返回空串（调用方按不可用处理）。 */
    @JvmStatic
    fun externalDir(): String = appContext.getExternalFilesDir(null)?.path ?: ""

    /**
     * 系统 DNS。约定返回 JSON 字符串数组；取不到时回 `[]`，不抛异常。
     */
    @JvmStatic
    fun systemDns(): String {
        val manager = appContext.getSystemService(ConnectivityManager::class.java) ?: return "[]"
        val properties = manager.getLinkProperties(manager.activeNetwork) ?: return "[]"
        val array = JSONArray()
        for (address in properties.dnsServers) {
            array.put(address.hostAddress ?: continue)
        }
        return array.toString()
    }

    /** 启用基址锁；WiFi 不可用或失败返回 0。 */
    @JvmStatic
    fun acquireMulticastLock(): Long {
        synchronized(this) {
            if (multicastLock == null) {
                val wifi = appContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
                    ?: return 0
                val lock = wifi.createMulticastLock("qomicex-platform")
                lock.setReferenceCounted(false)
                lock.acquire()
                multicastLock = lock
            }
            multicastCount += 1
            return multicastCount.toLong()
        }
    }

    /** 计数为 0 时释放。 */
    @JvmStatic
    fun releaseMulticastLock(): Long {
        synchronized(this) {
            if (multicastCount > 0) {
                multicastCount -= 1
            }
            if (multicastCount == 0) {
                multicastLock?.release()
                multicastLock = null
            }
            return multicastCount.toLong()
        }
    }

    /**
     * 原生文件/目录选择。`requestId` 由 Rust 分配，结果经 `nativeOnDialogResult` 回传。
     *
     * 目录用 SAF 树选择器（`ACTION_OPEN_DOCUMENT_TREE`），文件用 `ACTION_OPEN_DOCUMENT`；
     * 两者都要求本机存储，解析成后端可用的绝对路径。
     */
    @JvmStatic
    fun pick(requestId: Long, optionsJson: String) {
        mainHandler.post {
            val activity = activityRef?.get()
            if (activity == null) {
                nativeOnDialogResult(requestId, errorJson("没有可用的 Activity"))
                return@post
            }
            val options = try {
                JSONObject(optionsJson)
            } catch (error: Exception) {
                nativeOnDialogResult(requestId, errorJson("参数解析失败：${error.message}"))
                return@post
            }
            val directory = options.optBoolean("directory", false)
            val intent = if (directory) {
                Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
                    addFlags(
                        Intent.FLAG_GRANT_READ_URI_PERMISSION or
                            Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
                    )
                }
            } else {
                Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = "*/*"
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    val mimeTypes = collectMimeTypes(options)
                    if (mimeTypes != null && mimeTypes.isNotEmpty()) {
                        putExtra(Intent.EXTRA_MIME_TYPES, mimeTypes)
                    }
                }
            }
            options.optString("title").takeIf { it.isNotEmpty() }?.let {
                intent.putExtra(Intent.EXTRA_TITLE, it)
            }

            val requestCode = nextRequestCode++
            if (nextRequestCode > 0x51FF) nextRequestCode = 0x5100
            pendingPickers[requestCode] = requestId
            try {
                activity.startActivityForResult(intent, requestCode)
            } catch (error: Exception) {
                pendingPickers.remove(requestCode)
                nativeOnDialogResult(requestId, errorJson("无法打开选择器：${error.message}"))
            }
        }
    }

    /**
     * 由 `MainActivity.onActivityResult` 转发。返回 true 表示该结果属于平台选择器。
     */
    @JvmStatic
    fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?): Boolean {
        val requestId = pendingPickers.remove(requestCode) ?: return false
        if (resultCode != Activity.RESULT_OK) {
            nativeOnDialogResult(requestId, "{}")
            return true
        }
        val uri = data?.data
        if (uri == null) {
            nativeOnDialogResult(requestId, errorJson("选择器没有返回位置"))
            return true
        }
        try {
            appContext.contentResolver.takePersistableUriPermission(
                uri,
                Intent.FLAG_GRANT_READ_URI_PERMISSION,
            )
        } catch (_: Exception) {
            // 非 document provider 或未授权持久访问时不阻断本次选择。
        }

        // 目录树只做路径还原；文件可能来自媒体/云 provider，复制不能占主线程。
        if (runCatching { DocumentsContract.isTreeUri(uri) }.getOrDefault(false)) {
            respond(requestId, resolvePath(uri))
            return true
        }
        Thread {
            respond(requestId, importDocument(requestId, uri))
        }.start()
        return true
    }

    private fun respond(requestId: Long, path: String?) {
        if (path == null) {
            nativeOnDialogResult(requestId, errorJson("无法读取所选位置（非本机存储且无法导入）"))
            return
        }
        nativeOnDialogResult(requestId, JSONObject().put("path", path).toString())
    }

    /** 把 SAF 文档/树 URI 还原成本机绝对路径；其它 provider 返回 null。 */
    private fun resolvePath(uri: Uri): String? {
        val documentId = try {
            if (DocumentsContract.isTreeUri(uri)) {
                DocumentsContract.getTreeDocumentId(uri)
            } else {
                DocumentsContract.getDocumentId(uri)
            }
        } catch (_: Exception) {
            return null
        }
        val parts = documentId.split(":", limit = 2)
        if (parts.size != 2) return null
        val file = when (parts[0]) {
            "primary", "home" -> File(Environment.getExternalStorageDirectory(), parts[1])
            else -> File("/storage/${parts[0]}", parts[1])
        }
        return if (file.exists()) file.absolutePath else null
    }

    /**
     * 媒体/下载等 provider 的 document id（如 `image:123`）不是卷路径，无法还原成
     * 文件系统路径。文件选择时复制到应用私有目录再返回路径；目录树不做复制，直接失败。
     * 每次选择用独立子目录，避免同名文件互相覆盖。
     */
    private fun importDocument(requestId: Long, uri: Uri): String? {
        if (DocumentsContract.isTreeUri(uri)) return null
        val displayName = queryDisplayName(uri) ?: "picked-${System.currentTimeMillis()}"
        val safeName = displayName.replace('/', '_').replace('\\', '_')
        val dir = File(appContext.filesDir, "imported/$requestId").apply { mkdirs() }
        val target = File(dir, safeName)
        return try {
            appContext.contentResolver.openInputStream(uri)?.use { input ->
                target.outputStream().use { output -> input.copyTo(output) }
            } ?: return null
            target.absolutePath
        } catch (_: Exception) {
            target.delete()
            null
        }
    }

    private fun queryDisplayName(uri: Uri): String? = try {
        appContext.contentResolver
            .query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { cursor -> if (cursor.moveToFirst()) cursor.getString(0) else null }
    } catch (_: Exception) {
        null
    }

    /**
     * 扩展名 → MIME。任一扩展名无法映射时返回 null，调用方不设置 EXTRA_MIME_TYPES
     * （选择器显示全部文件），避免 `application/octet-stream` 过滤掉 zip 等实际类型。
     */
    private fun collectMimeTypes(options: JSONObject): Array<String>? {
        val filters = options.optJSONArray("filters") ?: return emptyArray()
        val mimeTypes = linkedSetOf<String>()
        for (index in 0 until filters.length()) {
            val extensions = filters.optJSONObject(index)?.optJSONArray("extensions") ?: continue
            for (extIndex in 0 until extensions.length()) {
                val extension = extensions.optString(extIndex).lowercase()
                if (extension.isEmpty()) continue
                val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension) ?: return null
                mimeTypes.add(mime)
            }
        }
        return mimeTypes.toTypedArray()
    }

    private fun errorJson(message: String): String = JSONObject().put("error", message).toString()

    private fun primaryAbi(): String = when (Build.SUPPORTED_ABIS.firstOrNull()) {
        "arm64-v8a" -> "arm64"
        "armeabi-v7a", "armeabi" -> "arm32"
        "x86_64" -> "x64"
        else -> "arm64"
    }

    /** 主进程：由应用安装的 JVM 服务启动器（GameServiceClient）。 */
    var jvmServiceLauncher: ((String) -> Long)? = null
    var jvmServiceStopper: ((Long) -> Unit)? = null

    /** :game 进程：GameService 调用 nativeRunJvm，Rust 通过 onJvmServiceLog 回传日志。 */
    private var serviceLogSink: ((Int, String) -> Unit)? = null

    /**
     * 主进程入口：把 plan 交给 :game 服务进程执行 JLI。
     * 真实启动由应用安装的 [jvmServiceLauncher] 完成（见 GameServiceClient）。
     */
    @JvmStatic
    fun startJvm(planJson: String): Long {
        val launcher = jvmServiceLauncher
            ?: throw IllegalStateException("JVM 服务启动器未安装")
        return launcher.invoke(planJson)
    }

    @JvmStatic
    fun stopJvm(handle: Long) {
        jvmServiceStopper?.invoke(handle)
    }

    /** :game 进程内阻塞执行；返回退出码（若 JLI 直接退出进程则不返回）。 */
    @JvmStatic
    fun runJvmInService(planJson: String, onLog: (Int, String) -> Unit): Int {
        serviceLogSink = onLog
        return try {
            nativeRunJvm(planJson)
        } finally {
            serviceLogSink = null
        }
    }

    /** Rust 在 :game 进程内的日志回调。 */
    @JvmStatic
    fun onJvmServiceLog(stream: Int, line: String) {
        serviceLogSink?.invoke(stream, line)
    }

    /**
     * 主进程收到 AIDL 回调后回填 Rust 等待状态。
     * `nativeOnJvmLog` 收的是 JSON 字符串数组，单条也必须包成数组。
     */
    @JvmStatic
    fun deliverJvmLog(handle: Long, stream: Int, line: String) {
        nativeOnJvmLog(handle, stream, "[" + JSONObject.quote(line) + "]")
    }

    /** 主进程收到 AIDL 退出回调后唤醒 Rust 侧等待方。 */
    @JvmStatic
    fun deliverJvmExit(handle: Long, code: Int) {
        nativeOnJvmExit(handle, code)
    }

    /** 运行状态（Rust 侧按需轮询，当前为静态占位）。 */
    @JvmStatic
    fun pollJvm(handle: Long): String = "{}"

    /**
     * 把 Activity 的 Surface 交给 native EGL 桥；失败返回 false（native 侧已落日志）。
     * 已初始化时幂等，换新 Surface 前必须先 [onSurfaceDestroyed]。
     */
    @JvmStatic
    fun setupBridgeWindow(surface: Surface): Boolean = nativeSetupBridgeWindow(surface)

    /** Surface 尺寸变化：更新窗口尺寸并重建 EGL 窗口表面。 */
    @JvmStatic
    fun onSurfaceChanged(width: Int, height: Int) {
        nativeOnSurfaceChanged(width, height)
    }

    /** Surface 销毁：解绑并释放 EGL 窗口表面。 */
    @JvmStatic
    fun onSurfaceDestroyed() {
        nativeOnSurfaceDestroyed()
    }

    @JvmStatic
    private external fun nativeInitialize(data: String, cache: String, temp: String)

    @JvmStatic
    private external fun nativeRunJvm(planJson: String): Int

    @JvmStatic
    private external fun nativeOnJvmLog(handle: Long, stream: Int, linesJson: String)

    @JvmStatic
    private external fun nativeOnJvmExit(handle: Long, code: Int)

    @JvmStatic
    private external fun nativeOnDialogResult(requestId: Long, resultJson: String)

    @JvmStatic
    private external fun nativeSetupBridgeWindow(surface: Surface): Boolean

    @JvmStatic
    private external fun nativeOnSurfaceChanged(width: Int, height: Int)

    @JvmStatic
    private external fun nativeOnSurfaceDestroyed()
}
