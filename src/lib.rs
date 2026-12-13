// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! 平台抽象层：core / connector / downloader 共用的平台能力。
//!
//! 契约见 `docs/ADR-001-platform-abstraction.md`。业务代码只依赖这里的
//! trait；`#[cfg]` 只出现在 `Platform::current()` 与 `desktop` / `android`
//! 模块内部。

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

mod error;
mod plan;

#[cfg(any(target_os = "android", feature = "android-check"))]
mod android;
#[cfg(not(target_os = "android"))]
mod desktop;

pub use error::PlatformError;
pub use plan::{JvmLaunchPlan, LaunchTarget, LogLine, LogStream, ProcessExit};

/// 文件与目录能力。
pub trait Paths: Send + Sync {
    fn data_dir(&self) -> PathBuf;
    fn cache_dir(&self) -> PathBuf;
    fn temp_dir(&self) -> PathBuf;
    /// 默认游戏目录；Android 返回 `None`，调用方不得 `unwrap`。
    fn default_game_dir(&self) -> Option<PathBuf>;
    /// 外部存储可访问目录（Android 为 `getExternalFilesDir(null)`），桌面无此概念。
    fn external_dir(&self) -> Option<PathBuf> {
        None
    }
}

/// JVM 启动能力。
pub trait JvmHost: Send + Sync {
    /// 调用方必须先问这里，再调用 `launch`。
    fn supported(&self) -> bool;
    fn launch(
        &self,
        plan: JvmLaunchPlan,
        log_sink: Arc<dyn Fn(LogLine) + Send + Sync>,
    ) -> Result<Box<dyn JvmHandle>, PlatformError>;
}

/// 一次 JVM 运行。
pub trait JvmHandle: Send + Sync {
    /// 独立进程返回 pid；Android 进程内 JVM 返回 `None`。
    fn pid(&self) -> Option<u32>;
    /// 阻塞等待终态，可重复调用并返回同一结果。
    fn wait(&self) -> Result<ProcessExit, PlatformError>;
    /// 幂等：多次调用只发送一次停止请求。
    fn request_stop(&self);
}

/// Java 候选运行时候选（含来源，供 core 映射 `DiscoveredBy`）。
pub struct JavaCandidate {
    pub java_path: PathBuf,
    pub source: JavaCandidateSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JavaCandidateSource {
    /// 环境变量（JAVA_HOME / JDK_HOME / JRE_HOME）。
    Env(String),
    /// Windows 注册表键路径。
    Registry(String),
    /// 高优先级基目录。
    HighPriority(String),
    /// macOS `/usr/libexec/java_home -V`。
    JavaHome,
    /// PATH 中的 java 可执行文件。
    Path,
    /// 打包/下载的自带 JRE（Android）。
    Bundled,
}

/// Java 运行时候选与目标平台。
pub trait JavaEnvironment: Send + Sync {
    /// 已解析到 `bin/java` 的候选；调用方负责校验与去重。
    fn candidates(&self) -> Vec<JavaCandidate>;
    fn jre_platform(&self) -> Option<JrePlatform>;
}

/// 网络能力（多播锁、系统 DNS、TUN/raw socket 探测）。
pub trait NetworkHost: Send + Sync {
    /// Android 为引用计数；无 WiFi 时返回 `None`。Drop 必须 release。
    fn acquire_multicast_lock(&self) -> Option<Box<dyn MulticastGuard>>;
    /// 失败返回空数组；调用方降级到内置公共 DNS。
    fn system_dns(&self) -> Vec<std::net::IpAddr>;
    fn capabilities(&self) -> NetworkCapabilities;
}

/// 多播锁持有凭证，析构时释放。
pub trait MulticastGuard: Send + Sync {}

/// 文件/目录选择选项。与前端 `pick_dialog` 的参数一一对应。
#[derive(Debug, Clone, Default)]
pub struct DialogOptions {
    pub title: Option<String>,
    pub directory: bool,
    pub default_path: Option<PathBuf>,
    pub filters: Vec<FileFilter>,
}

#[derive(Debug, Clone)]
pub struct FileFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

/// 原生对话框的父窗口。Tauri 的 `Window`/`WebviewWindow` 已实现两个 raw handle trait，
/// 可强转成 `&dyn DialogParent`；平台层不依赖 tauri 类型。
pub trait DialogParent:
    raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle
{
}

impl<T: raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle + ?Sized>
    DialogParent for T
{
}

/// 原生文件/目录选择。取消返回 `Ok(None)`；平台无法提供时返回 `Unsupported`，
/// 不要用空结果冒充“用户取消”。
pub trait DialogHost: Send + Sync {
    fn pick(
        &self,
        options: &DialogOptions,
        parent: Option<&dyn DialogParent>,
    ) -> Result<Option<PathBuf>, PlatformError>;
}

pub use raw_window_handle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JrePlatform {
    pub os: JreOs,
    pub arch: JreArch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JreOs {
    Windows,
    Linux,
    MacOS,
    Android,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JreArch {
    X64,
    Arm64,
    Arm32,
    LoongArch64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkCapabilities {
    /// Android v0 恒为 false（需要 VpnService + 用户授权）。
    pub tun: bool,
    pub raw_socket: bool,
}

/// 平台能力集合。
pub struct Platform {
    pub paths: Arc<dyn Paths>,
    pub jvm: Arc<dyn JvmHost>,
    pub java: Arc<dyn JavaEnvironment>,
    pub network: Arc<dyn NetworkHost>,
    pub dialogs: Arc<dyn DialogHost>,
}

static CURRENT: OnceLock<Platform> = OnceLock::new();

impl Platform {
    /// 当前平台。Android 在 `PlatformBridge.init` 之前返回 `NotInitialized`。
    pub fn current() -> Result<&'static Platform, PlatformError> {
        #[cfg(test)]
        if let Some(platform) = TEST_PLATFORM.get() {
            return Ok(*platform);
        }
        #[cfg(target_os = "android")]
        if !android::initialized() {
            return Err(PlatformError::NotInitialized);
        }
        Ok(CURRENT.get_or_init(build))
    }

    /// 测试注入：`Box::leak` 出 `'static` 的平台实现。
    #[cfg(test)]
    pub fn install_for_test(platform: &'static Platform) {
        let _ = TEST_PLATFORM.set(platform);
    }
}

#[cfg(test)]
static TEST_PLATFORM: OnceLock<&'static Platform> = OnceLock::new();

#[cfg(not(target_os = "android"))]
fn build() -> Platform {
    desktop::build()
}

#[cfg(target_os = "android")]
fn build() -> Platform {
    android::build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct FakePaths;
    impl Paths for FakePaths {
        fn data_dir(&self) -> PathBuf {
            PathBuf::from("/fake/data")
        }
        fn cache_dir(&self) -> PathBuf {
            PathBuf::from("/fake/cache")
        }
        fn temp_dir(&self) -> PathBuf {
            PathBuf::from("/fake/temp")
        }
        fn default_game_dir(&self) -> Option<PathBuf> {
            None
        }
    }

    struct FakeJvm;
    impl JvmHost for FakeJvm {
        fn supported(&self) -> bool {
            false
        }
        fn launch(
            &self,
            _plan: JvmLaunchPlan,
            _log_sink: Arc<dyn Fn(LogLine) + Send + Sync>,
        ) -> Result<Box<dyn JvmHandle>, PlatformError> {
            Err(PlatformError::Unsupported("fake"))
        }
    }

    struct FakeJava;
    impl JavaEnvironment for FakeJava {
        fn candidates(&self) -> Vec<JavaCandidate> {
            Vec::new()
        }
        fn jre_platform(&self) -> Option<JrePlatform> {
            None
        }
    }

    struct FakeNetwork;
    impl NetworkHost for FakeNetwork {
        fn acquire_multicast_lock(&self) -> Option<Box<dyn MulticastGuard>> {
            None
        }
        fn system_dns(&self) -> Vec<std::net::IpAddr> {
            Vec::new()
        }
        fn capabilities(&self) -> NetworkCapabilities {
            NetworkCapabilities {
                tun: false,
                raw_socket: false,
            }
        }
    }

    struct FakeDialogs;
    impl DialogHost for FakeDialogs {
        fn pick(
            &self,
            _options: &DialogOptions,
            _parent: Option<&dyn crate::DialogParent>,
        ) -> Result<Option<PathBuf>, PlatformError> {
            Ok(None)
        }
    }

    fn fake_platform() -> &'static Platform {
        Box::leak(Box::new(Platform {
            paths: Arc::new(FakePaths),
            jvm: Arc::new(FakeJvm),
            java: Arc::new(FakeJava),
            network: Arc::new(FakeNetwork),
            dialogs: Arc::new(FakeDialogs),
        }))
    }

    #[test]
    fn current_returns_injected_platform() {
        Platform::install_for_test(fake_platform());
        let platform = Platform::current().expect("injected platform");
        assert_eq!(platform.paths.data_dir(), PathBuf::from("/fake/data"));
        assert!(!platform.jvm.supported());
    }

    #[test]
    fn launch_plan_serializes_with_type_tag() {
        let jar = JvmLaunchPlan {
            java_home: PathBuf::from("/jre"),
            target: LaunchTarget::Jar {
                path: PathBuf::from("/installer.jar"),
                classpath: vec![PathBuf::from("/lib/a.jar")],
                program_args: vec!["--installClient".into()],
            },
            jvm_args: vec!["-Xmx1G".into()],
            env: Vec::new(),
            cwd: None,
            renderer_library: None,
        };
        let value = serde_json::to_value(&jar).expect("plan json");
        assert_eq!(value["target"]["type"], "jar");
        assert_eq!(value["target"]["programArgs"][0], "--installClient");
        assert_eq!(value["jvmArgs"][0], "-Xmx1G");
        assert_eq!(value["javaHome"], "/jre");
    }

    #[test]
    fn not_initialized_is_displayed() {
        assert_eq!(
            PlatformError::NotInitialized.to_string(),
            "platform not initialized"
        );
        assert_eq!(
            PlatformError::Unsupported("tun").to_string(),
            "unsupported: tun"
        );
    }
}
