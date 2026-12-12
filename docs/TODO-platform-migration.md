# 平台迁移 TODO（#475 Phase 1）

> 状态：Phase 1 进行中。已完成项在下方打勾；未完成项按「动作 / 位置 / 完成后怎么验」记录，
> 避免遗漏。关联 ADR：`docs/ADR-001-platform-abstraction.md`。

## 已完成

- [x] `PlatformError` / `Paths` / `JvmHost` / `JvmHandle` / `JavaEnvironment` / `NetworkHost` 契约
- [x] 桌面 `Paths`：`QOMICEX_HOME`、`.qomicex-bootstrap`、XDG/HOME、临时目录
- [x] 桌面 `JvmHost`：子进程、stdout/stderr lossy 分行、等待、进程树结束、`CREATE_NO_WINDOW`
- [x] core 数据/临时/游戏目录迁到 `Paths`
- [x] core 游戏启动迁到 `JvmHost`（日志缓冲、退出广播、kill 走句柄）
- [x] Forge/NeoForge processor 与 OptiFine Patcher 迁到 `JvmHost`
- [x] JNI 模块按 `cfg(android/test)` 门控；15 个导出统一 `catch_unwind`
- [x] core LAN 发现：系统 DNS 走 `NetworkHost`，发现前获取 `MulticastLock`
      （桌面返回 None；DNS 枚举含 Windows 注册表/ipconfig 与 Unix resolv.conf）
- [x] core Java 候选：环境变量/注册表/高优先级目录/macOS `java_home`/PATH 由
      `JavaEnvironment::candidates()` 提供；Android 禁用全盘深扫
- [x] `select_params` / `combine_split` / `join_classpath` 改为仅测试编译，
      release 只保留 `select_params_split`
- [x] Android 骨架：`src/android/jni_bridge.rs`（JNI 导出 + Kotlin 调用）与
      `android/` Gradle module（`PlatformBridge` 目录/MulticastLock/libjli 占位）

## 未完成

### A. core 迁移

- [x] **未注册 pid 的 kill 回退**：保留。插件 shell 超时会用
      `core.launch().kill_blocking(pid)` 结束非 core 启动的进程，回退到
      taskkill / ps + kill 是必要的；不删除。
- [ ] **`JavaProvider::get_packages` 平台枚举**：`models/java.rs` 的
      `JavaPlatform` 只有 Windows/Linux/MacOS；Phase 3/4 增加 Android 前先确认
      下载包选择逻辑（core→platform 的 `JrePlatform` 已就绪）。

### B. Android（Phase 4）

- [ ] `PlatformBridge.init(context)` 与 `Platform::current()` 初始化时序；
      未初始化必须返回 `NotInitialized`，不得回退桌面目录。
- [ ] Android `Paths`：用 Kotlin `filesDir` / `cacheDir` 替换 `mark_initialized` 的占位。
- [ ] Android `JvmHost`：`dlopen libjli.so` → `JLI_Launch`，独立线程；fd 1/2 重定向后
      按行回调 `log_sink`；`request_stop` 走 JNI 协作退出。
- [ ] Android `JavaEnvironment`：返回打包/下载 JRE 根（`data_dir()/jre`），
      `jre_platform = Android + arm64/arm32`。
- [ ] Android `NetworkHost`：`MulticastLock` 引用计数与 Drop 释放；
      `system_dns` 取 `ConnectivityManager.activeNetwork`；`tun = false`（VpnService 后续）。
- [ ] JNI 新增 launch / stop / 状态轮询 / 日志拉取签名（Phase 4 冻结）。
- [ ] Kotlin 统一解析 `__error__` 字段（JNI panic / 参数错误），映射为 BridgeException。

### C. 构建与发布

- [ ] `qomicex-platform` 打 tag；core/connector/downloader 用固定 tag 或 rev。
      当前 core 用 `rev` 固定，升级时先改 platform、再 bump 三个模块。
- [ ] Android / FreeBSD / loongarch64 交叉编译在 CI 验证（Phase 6）：
      `cargo check --target aarch64-linux-android`、`x86_64-unknown-freebsd`、
      `loongarch64-unknown-linux-gnu`。本机无 NDK/FREEBSD sysroot，禁止伪造通过。
- [ ] 确认桌面 release 产物不含 `Java_com_qomicex_*` 符号（`dumpbin /exports` /
      `nm -D`），作为 JNI 门控的运行时验收。
- [ ] `panic=abort` 若启用，`catch_unwind` 失效；CI 或 release 配置需保持 unwind。

### D. connector / downloader

- [ ] connector：`is_elevated` 仅 Windows，非 Windows 恒 no-tun；若要启用 TUN，
      先补 uid/权限判定并写文档。
- [ ] connector/downloader 的路径与临时目录是否也需要接 `Platform`；当前无阻断，
      等实际需求再改，避免为改而改。

## 维护提示

- core 侧依赖固定 `qomicex-platform` 的 git rev；改平台契约后必须同步 bump
  core/connector/downloader 与主仓子模块 pin。
- 平台实现的任何行为变化都要先加 characterization 测试（启动参数、日志、路径），
  再改实现；本仓库单测不依赖真机。
