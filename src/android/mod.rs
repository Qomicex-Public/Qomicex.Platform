// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Android 骨架：Phase 4 通过 JNI 调用 Kotlin
//! `com.qomicex.platform.PlatformBridge`。
//!
//! `Platform::current()` 在 `mark_initialized` 之前返回 `NotInitialized`；
//! 当前没有 JNI 入口，因此 Android 上平台能力尚不可用。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use crate::{
    JavaEnvironment, JrePlatform, JvmHandle, JvmHost, JvmLaunchPlan, LogLine, MulticastGuard,
    NetworkCapabilities, NetworkHost, Paths, Platform, PlatformError,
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

/// 由 Kotlin `PlatformBridge.init(context)` 对应的 JNI 入口调用。
#[allow(dead_code)]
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
        // Phase 4 接入 libjli 后改为 true。
        false
    }

    fn launch(
        &self,
        _plan: JvmLaunchPlan,
        _log_sink: Arc<dyn Fn(LogLine) + Send + Sync>,
    ) -> Result<Box<dyn JvmHandle>, PlatformError> {
        Err(PlatformError::Unsupported(
            "Android JVM launch is implemented in Phase 4",
        ))
    }
}

struct AndroidJavaEnvironment;

impl JavaEnvironment for AndroidJavaEnvironment {
    fn candidates(&self) -> Vec<crate::JavaCandidate> {
        // Phase 4 由 Kotlin 提供 JRE 根；未初始化时 data_dir 为空，core 会校验后丢弃。
        let java = AndroidPaths.data_dir().join("jre").join("bin").join("java");
        if java.as_os_str().is_empty() {
            Vec::new()
        } else {
            vec![crate::JavaCandidate {
                java_path: java,
                source: crate::JavaCandidateSource::Bundled,
            }]
        }
    }

    fn jre_platform(&self) -> Option<JrePlatform> {
        None
    }
}

struct AndroidNetworkHost;

impl NetworkHost for AndroidNetworkHost {
    fn acquire_multicast_lock(&self) -> Option<Box<dyn MulticastGuard>> {
        None
    }

    fn system_dns(&self) -> Vec<std::net::IpAddr> {
        Vec::new()
    }

    fn capabilities(&self) -> NetworkCapabilities {
        NetworkCapabilities {
            // VpnService 属后续扩展。
            tun: false,
            raw_socket: false,
        }
    }
}
