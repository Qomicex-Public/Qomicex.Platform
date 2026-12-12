# ADR-001 平台抽象层（Qomicex.Platform）

| 属性 | 内容 |
|---|---|
| 状态 | 草案 |
| 日期 | 2026-12-12 |
| 关联 | Qomicex.Tauri #473 / #475（Phase 1） |
| 决策 | 待定 |

## 背景

`qomicex-core-rust`、`qomicex-connector-rust`、`qomicex-downloader-rust` 各自直接调用桌面接口：`std::process`、`taskkill`/`ps`/`kill`、`cmd.exe`/`bash`、注册表、`/usr/lib/jvm`、`/usr/libexec/java_home`、`LOCALAPPDATA`/`XDG`/`HOME`、`env::temp_dir`、`/etc/resolv.conf`。Android 上这些接口要么不存在，要么行为不同（W^X 禁止 exec 私有目录二进制、无注册表、无 shell、多播需要 `MulticastLock`、应用目录由 `Context` 提供）。

#475 的目标是把这些平台差异收敛到一层，而不是在业务代码里散布 `#[cfg]`。新增独立仓库 `Qomicex.Platform`，三个子模块共用。

## 目标

- 平台能力由 `qomicex-platform` 统一提供，业务代码只依赖 trait
- `#[cfg]` 只出现在 `Platform::current()` 与 `src/desktop` / `src/android` 内部
- 桌面行为与现状逐字不变；Android 通过 JNI 调用 Kotlin 实现
- 平台差异用 `supported()` 显式暴露，不用错误分支当能力探测

## 非目标

- 不含版本解析、认证、资源站、安装编排、JVM 参数组装等业务逻辑
- **安装器/整合包的下载、清单解析、processor 编排与文件落盘仍在 core**；
  平台只按 `JvmLaunchPlan` 执行 JVM（桌面子进程 / Android 进程内）
- 不在本 ADR 内实现 Android JVM（Phase 4）
- 不处理 TUN/VpnService（v0 Android `tun = false`）

## 依赖方向

```
qomicex-core-rust ─┐
qomicex-downloader-rust ─┼─> qomicex-platform
qomicex-connector-rust ─┘
```

`qomicex-platform` 不依赖上述任何一个 crate。三个模块共用同一份能力定义与错误类型。

## 能力清单

| 能力 | 桌面 | Android |
|---|---|---|
| 数据/缓存/临时目录 | `QOMICEX_HOME` → LocalAppData/XDG | Kotlin `filesDir` / `cacheDir` / `cacheDir` |
| 默认游戏目录 | APPDATA/HOME/XDG → `.minecraft` | `None`，由调用方回退到 `data_dir()` 下的目录 |
| JVM 启动 | `java` 子进程 | Kotlin 进程内 `libjli` |
| JVM 日志 | 子进程 stdout/stderr 按行读取 | Kotlin 按行缓冲后回调 |
| Java 候选目录 | 注册表 / 已知目录 / PATH / `java_home` | 打包或下载的 JRE 根 |
| JRE 目标平台 | Windows/Linux/macOS + x64/arm64 | Android + arm64/arm32 |
| 多播锁 | 无需处理 | Kotlin `WifiManager.MulticastLock`（引用计数） |
| 系统 DNS | Windows 注册表/ipconfig；Linux resolv.conf | `ConnectivityManager.activeNetwork` |
| 网络能力 | 按平台 | `tun = false`（v0） |

`ProcessHost`、`ProcessRequest`、`ProcessHandle` **不纳入 v0**：installer 是 Java 程序，走 JVM 启动；其余文件操作由 Rust 库完成。未来需要执行非 Java 系统工具时以 minor 版本加回。

## Rust 契约

```rust
pub enum PlatformError {
    NotInitialized,
    Unsupported(&'static str),
    Io(std::io::Error),
    Failed(String),
    Timeout,
    Cancelled,
}
// impl Display + std::error::Error

pub trait Paths: Send + Sync {
    fn data_dir(&self) -> PathBuf;
    fn cache_dir(&self) -> PathBuf;
    fn temp_dir(&self) -> PathBuf;
    /// 默认游戏目录；Android 返回 None，调用方不得 unwrap。
    fn default_game_dir(&self) -> Option<PathBuf>;
}

pub enum LogStream { Stdout, Stderr }

pub struct LogLine {
    pub stream: LogStream,
    pub text: String,
}

pub enum LaunchTarget {
    MainClass {
        main_class: String,
        classpath: Vec<PathBuf>,
        program_args: Vec<String>,
    },
    /// classpath 为空 = `java -jar`；非空 = `-cp <classpath> -jar <path>`。
    Jar {
        path: PathBuf,
        classpath: Vec<PathBuf>,
        program_args: Vec<String>,
    },
}

pub struct JvmLaunchPlan {
    pub java_home: PathBuf,
    pub target: LaunchTarget,
    pub jvm_args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
    pub renderer_library: Option<PathBuf>,
}

pub trait JvmHost: Send + Sync {
    fn supported(&self) -> bool;
    fn launch(
        &self,
        plan: JvmLaunchPlan,
        log_sink: Arc<dyn Fn(LogLine) + Send + Sync>,
    ) -> Result<Box<dyn JvmHandle>, PlatformError>;
}

pub trait JvmHandle: Send + Sync {
    /// 独立进程返回 pid；Android 进程内 JVM 返回 None。
    fn pid(&self) -> Option<u32>;
    /// 唯一终态路径：返回与 `nativeOnJvmExit` 相同的终态，可重复调用。
    fn wait(&self) -> Result<ProcessExit, PlatformError>;
    /// 幂等：多次调用只发送一次停止请求。
    fn request_stop(&self);
}

pub struct ProcessExit {
    /// 正常退出为进程 exit code；无法获取时为 -1。
    pub code: i32,
    /// code == 0。
    pub success: bool,
}

pub struct JavaCandidate {
    pub java_path: PathBuf,
    pub source: JavaCandidateSource,
}

pub enum JavaCandidateSource {
    Env(String),
    Registry(String),
    HighPriority(String),
    JavaHome,
    Path,
    Bundled,
}

pub trait JavaEnvironment: Send + Sync {
    /// 已解析到 `bin/java` 的候选；core 负责校验与 `DiscoveredBy` 映射。
    fn candidates(&self) -> Vec<JavaCandidate>;
    fn jre_platform(&self) -> Option<JrePlatform>;
}

pub struct JrePlatform {
    pub os: JreOs,
    pub arch: JreArch,
}

pub enum JreOs { Windows, Linux, MacOS, Android }
pub enum JreArch { X64, Arm64, Arm32, LoongArch64 }

pub trait NetworkHost: Send + Sync {
    /// Android：引用计数；无 WiFi 时返回 None。Drop 必须 release。
    fn acquire_multicast_lock(&self) -> Option<Box<dyn MulticastGuard>>;
    /// 失败返回空数组；调用方降级到内置公共 DNS。
    fn system_dns(&self) -> Vec<std::net::IpAddr>;
    fn capabilities(&self) -> NetworkCapabilities;
}

pub trait MulticastGuard: Send + Sync {}

pub struct NetworkCapabilities {
    pub tun: bool,
    pub raw_socket: bool,
}

/// 原生文件/目录选择。
pub trait DialogHost: Send + Sync {
    /// 取消返回 Ok(None)；平台不支持返回 Unsupported，不用空结果冒充取消。
    /// parent 是 raw-window-handle 的父窗口（桌面用于模态），Android 忽略。
    fn pick(
        &self,
        options: &DialogOptions,
        parent: Option<&dyn DialogParent>,
    ) -> Result<Option<PathBuf>, PlatformError>;
}

pub struct Platform {
    pub paths: Arc<dyn Paths>,
    pub jvm: Arc<dyn JvmHost>,
    pub java: Arc<dyn JavaEnvironment>,
    pub network: Arc<dyn NetworkHost>,
    pub dialogs: Arc<dyn DialogHost>,
}

impl Platform {
    pub fn current() -> Result<&'static Platform, PlatformError>;
    /// 测试注入：使用 `Box::leak` 或 `OnceLock<&'static Platform>`。
    #[cfg(test)]
    pub fn install_for_test(platform: &'static Platform);
}
```

规则：

1. 调用方先问 `supported()`，再调用。
2. `JvmHandle::wait` 可重复调用，返回同一终态；`request_stop` 幂等。
3. `JvmHandle::wait` 是阻塞接口，async 调用方需 `spawn_blocking`。
4. `ProcessExit` 不含日志；日志只走 `log_sink`。

## 日志链路

```rust
pub type LogSink = Arc<dyn Fn(LogLine) + Send + Sync>;
```

- `launch` 时传入，不挂在 `JvmHandle` 上，避免句柄与订阅者生命周期耦合
- 桌面实现：stdout/stderr 各起一个读线程，按行回调
- Android 实现：`nativeOnJvmLog` 解析 `linesJson`（`["line1","line2"]`）后回调；JNI 线程只投递，不做重活
- 平台内部维护 `handle → LogSink` 注册表，`nativeOnJvmExit` 时移除

## 终态契约

- `nativeOnJvmExit(handle, code)` 是唯一终态通知，只触发一次
- Kotlin 保证在 `startJvm` 返回 handle 之后才调用；若 JVM 在 handle 返回前退出，Kotlin 缓存结果，handle 创建后补发一次
- Rust 侧 `wait()` 用 `oneshot`/`Condvar` 等待该通知，不轮询
- `pollJvm` 只供诊断，不进入 Rust 契约；Rust 不使用轮询
- code：正常退出为实际 exit code；崩溃/无法获取时为 `-1`，`success = code == 0`

## Kotlin 契约

包名冻结为 `com.qomicex.platform.PlatformBridge`，重命名视为 breaking change。

```kotlin
object PlatformBridge {
    @JvmStatic fun init(context: Context)      // Application.onCreate，早于 Rust 初始化
    @JvmStatic fun dataDir(): String
    @JvmStatic fun cacheDir(): String
    @JvmStatic fun tempDir(): String
    @JvmStatic fun jrePlatform(): String       // "android-arm64"
    @JvmStatic fun systemDns(): String         // JSON array；失败 "[]"
    @JvmStatic fun acquireMulticastLock(): Long   // 返回计数；失败 0
    @JvmStatic fun releaseMulticastLock(): Long   // 计数为 0 时幂等返回 0
    @JvmStatic fun startJvm(planJson: String): Long
    @JvmStatic fun stopJvm(handle: Long)
    @JvmStatic fun pollJvm(handle: Long): String  // 仅诊断

    @JvmStatic external fun nativeOnJvmLog(handle: Long, stream: Int, linesJson: String)
    @JvmStatic external fun nativeOnJvmExit(handle: Long, code: Int)
}
```

- 初始化顺序：`Application.onCreate` → `PlatformBridge.init(context)` → Rust/Tauri 初始化 → 允许 `Platform::current()`
- 未初始化调用：Kotlin 抛异常，Rust 映射 `PlatformError::NotInitialized`
- `startJvm` 失败抛异常；Rust 调用后 `exception_check` 并转换为 `Failed`
- 所有 Rust 侧 JNI 导出包裹 `catch_unwind`
- `planJson` 与 `JvmLaunchPlan` 一一对应（camelCase），`LaunchTarget` 使用 `#[serde(tag = "type")]`：
  `{"type":"mainClass",...}` / `{"type":"jar",...}`

## Android 语义

| 字段 | 语义 |
|---|---|
| `cwd` | 忽略（进程工作目录固定，chdir 影响全局） |
| `env` | 可忽略或转 `-D`，实现需在代码注释说明 |
| `renderer_library` | v0 恒 `None`；Phase 3 接入渲染器后填 |
| `pid()` | 独立 `:game` 进程返回该 pid；进程内 JVM 返回 `None` |
| `request_stop` | 进程内通过 JNI 请求 JVM 退出；独立进程杀进程 |
| `tun` | v0 恒 `false` |
| 多播 | 无 WiFi 时 acquire 返回 `None`；release 幂等 |

## 迁移映射

| 现有位置 | 迁移到 |
|---|---|
| `core/services/launch/process.rs:306` 启动游戏 | `JvmHost` + `LaunchTarget::MainClass` |
| `core/services/installers/installer.rs:440`、`optifine/install.rs:439` installer jar | `JvmHost` + `LaunchTarget::Jar` |
| `core/services/launch/process.rs:171` kill/ps/taskkill | `JvmHandle::request_stop` |
| `core/services/launch/process.rs:651` 游戏日志 | `log_sink` |
| `core/services/launch/process.rs:707,733`、`util/platform.rs:106` | `Paths` |
| `provider_forge.rs:868`、`provider.rs:1272`、`jarmod.rs:308`、`file_helper.rs:250` | `Paths::temp_dir` |
| `core/services/java/scanner.rs` 注册表/路径/PATH/java_home | `JavaEnvironment::candidates` |
| `core/models/java.rs:54` 平台枚举 | `JrePlatform` |
| `core/services/server/lan_discovery.rs:225,359,437` | `NetworkHost` |
| `core/services/java/scanner.rs:1110` java `-version` 探测 | 删除，改读 JRE `release` 文件 |

`default_game_dir()` 为 `None` 时：调用方回退到 `paths.data_dir()/game`，不得 `unwrap`。

## 发布顺序

1. `Qomicex.Platform` 先合、打 tag
2. core / downloader / connector bump 依赖并合并
3. 主仓 bump 三个子模块 pin

trait 破坏性变更升 minor，三个模块同步升级。

## 测试

- 桌面实现：路径映射（Windows/macOS/Linux）、`LaunchTarget::Jar` 参数拼装、`wait` 重复调用、日志按行回调
- 契约层：`Platform::install_for_test` 注入 fake，覆盖 `supported()` 分支与 `NotInitialized`
- 序列化：`JvmLaunchPlan` 的 `type` tag 快照
- Android：仅真机验；PC 上不模拟 JNI

## 验收（#475）

- 三个模块的业务代码不再直接调用 `std::process` / 桌面目录 / 系统 DNS
- 桌面行为与迁移前一致（现有测试全通过）
- Android 骨架可编译，未支持项返回 `Unsupported` / `NotInitialized`
- JNI 契约文档与 Kotlin 侧一致

## 未决

1. `:game` 独立进程还是主进程内 JVM（不影响契约，只影响 Android 实现）
2. VPN 下多网络 DNS 合并（v0 按 `activeNetwork`）
3. TUN/VpnService（v0 不支持）

## 修订记录

| 日期 | 修改 |
|---|---|
| 2026-12-12 | v0.1：初版；吸收评审的 installers/Jar、Android JRE、JVM 终态、JNI panic 与日志契约 |
| 2026-12-12 | v0.2：实施进度与剩余项移入 `docs/TODO-platform-migration.md` |
| 2026-12-12 | v0.3：新增 Android JNI 桥与独立 Gradle module 骨架（`src/android/jni_bridge.rs`、`android/`） |

