// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Android 实现：Rust 侧通过 JNI 调用 Kotlin
//! `com.qomicex.platform.PlatformBridge`。
//!
//! 初始化时序：`Application.onCreate` → Kotlin `PlatformBridge.init(context)`
//! → `nativeInitialize` 保存 VM/目录 → `Platform::current()` 可用。
//! JVM 引导（libjli）由 Kotlin 侧负责，真实现留 Phase 4。

#![allow(dead_code)]

mod jni_bridge;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use crate::{
    DialogHost, DialogOptions, JavaCandidate, JavaCandidateSource, JavaEnvironment, JreArch, JreOs,
    JrePlatform, JvmHandle, JvmHost, JvmLaunchPlan, LogLine, MulticastGuard, NetworkCapabilities,
    NetworkHost, Paths, Platform, PlatformError,
};

static INITIALIZED: AtomicBool = AtomicBool::new(false);
static DIRS: OnceLock<Directories> = OnceLock::new();

struct Directories {
    data: PathBuf,
    cache: PathBuf,
    temp: PathBuf,
}

pub fn initialized() -> bool {
    INITIALIZED.load(Ordering::SeqCst)
}

/// 由 Kotlin `PlatformBridge.init(context)` 经 JNI 调用。
pub fn mark_initialized(data: PathBuf, cache: PathBuf, temp: PathBuf) {
    let _ = DIRS.set(Directories { data, cache, temp });
    INITIALIZED.store(true, Ordering::SeqCst);
}

pub fn build() -> Platform {
    Platform {
        paths: Arc::new(AndroidPaths),
        jvm: Arc::new(AndroidJvmHost),
        java: Arc::new(AndroidJavaEnvironment),
        network: Arc::new(AndroidNetworkHost),
        dialogs: Arc::new(AndroidDialogHost),
    }
}

struct AndroidPaths;

impl Paths for AndroidPaths {
    fn data_dir(&self) -> PathBuf {
        directory(|dirs| &dirs.data, "data_dir")
    }

    fn cache_dir(&self) -> PathBuf {
        directory(|dirs| &dirs.cache, "cache_dir")
    }

    fn temp_dir(&self) -> PathBuf {
        directory(|dirs| &dirs.temp, "temp_dir")
    }

    fn default_game_dir(&self) -> Option<PathBuf> {
        // Android 游戏目录由用户/安装器在 data_dir 下决定。
        None
    }
}

/// 未初始化时返回空路径并落日志：不 panic（路径接口无 Result），但绝不静默。
fn directory(select: impl Fn(&Directories) -> &PathBuf, name: &str) -> PathBuf {
    match dirs() {
        Some(dirs) => select(dirs).clone(),
        None => {
            log::error!("[platform] android {name} requested before PlatformBridge.init");
            PathBuf::new()
        }
    }
}

fn dirs() -> Option<&'static Directories> {
    DIRS.get()
}

struct AndroidJvmHost;

impl JvmHost for AndroidJvmHost {
    fn supported(&self) -> bool {
        // Kotlin 侧 libjli 引导尚未实现（`startJvm` 会抛 UnsupportedOperationException）。
        // 这里必须返回 false，调用方据此提示“当前平台不支持启动 JVM”，而不是等到启动时炸。
        false
    }

    fn launch(
        &self,
        _plan: JvmLaunchPlan,
        _log_sink: Arc<dyn Fn(LogLine) + Send + Sync>,
    ) -> Result<Box<dyn JvmHandle>, PlatformError> {
        Err(PlatformError::Unsupported(
            "android JVM launch (libjli) is not implemented",
        ))
    }
}

struct AndroidJvmHandle {
    handle: i64,
    state: Arc<jni_bridge::WaitState>,
}

impl JvmHandle for AndroidJvmHandle {
    fn pid(&self) -> Option<u32> {
        // 进程内 JVM 没有独立 pid；Phase 4 若改为 :game 进程再返回。
        None
    }

    fn wait(&self) -> Result<crate::ProcessExit, PlatformError> {
        jni_bridge::wait(&self.state)
    }

    fn request_stop(&self) {
        jni_bridge::request_stop(self.handle);
    }
}

struct AndroidJavaEnvironment;

impl JavaEnvironment for AndroidJavaEnvironment {
    fn candidates(&self) -> Vec<JavaCandidate> {
        let java = AndroidPaths.data_dir().join("jre").join("bin").join("java");
        if java.as_os_str().is_empty() {
            Vec::new()
        } else {
            vec![JavaCandidate {
                java_path: java,
                source: JavaCandidateSource::Bundled,
            }]
        }
    }

    fn jre_platform(&self) -> Option<JrePlatform> {
        let value = jni_bridge::jre_platform().ok()?;
        let (os, arch) = value.split_once('-')?;
        if os != "android" {
            return None;
        }
        let arch = match arch {
            "arm64" => JreArch::Arm64,
            "arm32" => JreArch::Arm32,
            "x64" => JreArch::X64,
            _ => return None,
        };
        Some(JrePlatform {
            os: JreOs::Android,
            arch,
        })
    }
}

struct AndroidNetworkHost;

impl NetworkHost for AndroidNetworkHost {
    fn acquire_multicast_lock(&self) -> Option<Box<dyn MulticastGuard>> {
        jni_bridge::acquire_multicast_lock()
    }

    fn system_dns(&self) -> Vec<std::net::IpAddr> {
        match jni_bridge::system_dns() {
            Ok(values) => values,
            Err(error) => {
                log::warn!("[platform] android system_dns unavailable: {error}");
                Vec::new()
            }
        }
    }

    fn capabilities(&self) -> NetworkCapabilities {
        NetworkCapabilities {
            // VpnService 属后续扩展。
            tun: false,
            raw_socket: false,
        }
    }
}

struct AndroidDialogHost;

impl DialogHost for AndroidDialogHost {
    fn pick(
        &self,
        options: &DialogOptions,
        _parent: Option<&dyn crate::DialogParent>,
    ) -> Result<Option<PathBuf>, PlatformError> {
        // Android 选择器由 Activity 承载，没有“父窗口”概念。
        let filters: Vec<serde_json::Value> = options
            .filters
            .iter()
            .map(|filter| {
                serde_json::json!({
                    "name": filter.name,
                    "extensions": filter.extensions,
                })
            })
            .collect();
        let payload = serde_json::json!({
            "title": options.title,
            "directory": options.directory,
            "defaultPath": options.default_path,
            "filters": filters,
        });
        let json = serde_json::to_string(&payload)
            .map_err(|error| PlatformError::Failed(format!("dialog options: {error}")))?;
        jni_bridge::pick_dialog(&json)
    }
}
