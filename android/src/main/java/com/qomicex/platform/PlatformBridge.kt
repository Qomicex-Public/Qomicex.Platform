// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

package com.qomicex.platform

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Build

/**
 * Rust `qomicex-platform` 的 Kotlin 绑定。
 *
 * - 只做平台绑定（Context 目录、DNS、MulticastLock、JVM 引导），不感知业务。
 * - 类名/包名是 JNI 符号契约：`Java_com_qomicex_platform_PlatformBridge_*`，重命名视为 breaking change。
 * - 不调用 `System.loadLibrary`：宿主（Tauri cdylib）负责加载包含本 crate 的 native 库。
 */
object PlatformBridge {
    private lateinit var appContext: Context
    private var multicastLock: WifiManager.MulticastLock? = null
    private var multicastCount = 0

    /** 必须在 `Application.onCreate` 中、Rust/Tauri 初始化之前调用。 */
    @JvmStatic
    fun init(context: Context) {
        appContext = context.applicationContext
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

    /**
     * 系统 DNS：契约要求返回 JSON 字符串数组；失败返回 `"[]"`。
     *
     * TODO(Phase 4): 从 `ConnectivityManager.activeNetwork` + `LinkProperties.dnsServers` 读取。
     */
    @JvmStatic
    fun systemDns(): String = "[]"

    /** 引用计数；无 WiFi 或获取失败返回 0。 */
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

    /** 计数为 0 时幂等返回 0。 */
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
     * 进程内 JVM 启动；Phase 4 接入 libjli 前抛异常，Rust 侧映射为 `PlatformError::Failed`。
     *
     * 契约：handle 必须在 `nativeOnJvmExit` 之前返回；若 JVM 在返回前退出，
     * 先缓存，handle 创建后补发一次。
     */
    @JvmStatic
    fun startJvm(planJson: String): Long {
        throw UnsupportedOperationException("Android JVM launch is implemented in Phase 4")
    }

    @JvmStatic
    fun stopJvm(handle: Long) {
        // Phase 4：通过 JNI 请求进程内 JVM 退出。
    }

    /** 仅供诊断；Rust 不以轮询作为终态来源。 */
    @JvmStatic
    fun pollJvm(handle: Long): String = "{}"

    private fun primaryAbi(): String = when (Build.SUPPORTED_ABIS.firstOrNull()) {
        "arm64-v8a" -> "arm64"
        "armeabi-v7a", "armeabi" -> "arm32"
        "x86_64" -> "x64"
        else -> "arm64"
    }

    @JvmStatic
    private external fun nativeInitialize(data: String, cache: String, temp: String)

    @JvmStatic
    private external fun nativeOnJvmLog(handle: Long, stream: Int, linesJson: String)

    @JvmStatic
    private external fun nativeOnJvmExit(handle: Long, code: Int)
}
