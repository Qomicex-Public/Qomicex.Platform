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
    JavaCandidate, JavaCandidateSource, JavaEnvironment, JreArch, JreOs, JrePlatform, JvmHandle,
    JvmHost, JvmLaunchPlan, LogLine, MulticastGuard, NetworkCapabilities, NetworkHost, Paths,
    Platform, PlatformError,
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
    }
}

struct AndroidPaths;

impl Paths for AndroidPaths {
    fn data_dir(&self) -> PathBuf {
        dirs().map(|dirs| dirs.data.clone()).unwrap_or_default()
    }

    fn cache_dir(&self) -> PathBuf {
        dirs().map(|dirs| dirs.cache.clone()).unwrap_or_default()
    }

    fn temp_dir(&self) -> PathBuf {
        dirs().map(|dirs| dirs.temp.clone()).unwrap_or_default()
    }

    fn default_game_dir(&self) -> Option<PathBuf> {
        // Android 游戏目录由用户/安装器在 data_dir 下决定。
        None
    }
}

fn dirs() -> Option<&'static Directories> {
    DIRS.get()
}

struct AndroidJvmHost;

impl JvmHost for AndroidJvmHost {
    fn supported(&self) -> bool {
        // Kotlin 侧在 Phase 4 接入 libjli；当前调用会抛 UnsupportedOperationException，
        // 由 `launch` 映射为 Failed。
        true
    }

    fn launch(
        &self,
        plan: JvmLaunchPlan,
        log_sink: Arc<dyn Fn(LogLine) + Send + Sync>,
    ) -> Result<Box<dyn JvmHandle>, PlatformError> {
        let payload = serde_json::to_string(&plan)
            .map_err(|error| PlatformError::Failed(format!("launch plan: {error}")))?;
        let (handle, state) = jni_bridge::launch(&payload, log_sink)?;
        Ok(Box::new(AndroidJvmHandle { handle, state }))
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
        jni_bridge::system_dns().unwrap_or_default()
    }

    fn capabilities(&self) -> NetworkCapabilities {
        NetworkCapabilities {
            // VpnService 属后续扩展。
            tun: false,
            raw_socket: false,
        }
    }
}
