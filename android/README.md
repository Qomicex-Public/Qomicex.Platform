# Android 绑定（Kotlin）

`qomicex-platform` 的 Android 侧由两部分组成：

- `src/android/`：Rust 实现 + JNI 导出（`nativeInitialize` / `nativeOnJvmLog` / `nativeOnJvmExit`）
- `android/`：本目录，独立的 Gradle library module，只暴露 `PlatformBridge`

两者通过冻结的包名/类名契约连接：`com.qomicex.platform.PlatformBridge`。重命名视为 breaking change。

## 宿主接入

```kotlin
// settings.gradle.kts
include(":qomicex-platform")
project(":qomicex-platform").projectDir = file("../Qomicex.Platform/android")

// app/build.gradle.kts
dependencies { implementation(project(":qomicex-platform")) }

// Application.onCreate：必须在 Rust/Tauri 初始化之前
PlatformBridge.init(this)
```

Rust 侧不调用 `System.loadLibrary`：符号由宿主 cdylib（Tauri 主库）提供。纯 Rust 测试工具可单独链接 `qomicex-platform` 的 staticlib。

## 当前状态（骨架）

- 目录、MulticastLock、`jrePlatform` 已可用
- `systemDns()` 返回 `[]`（Phase 4 接 `ConnectivityManager`）
- `startJvm` 抛 `UnsupportedOperationException`（Phase 4 接 libjli）
- `nativeOnJvmExit` 必须只触发一次，且在 `startJvm` 返回 handle 之后
