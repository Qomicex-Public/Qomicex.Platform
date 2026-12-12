// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! 桌面目录：与 qomicex-core 现有推导规则保持一致。

use std::path::PathBuf;

use crate::Paths;

pub struct DesktopPaths;

impl Paths for DesktopPaths {
    fn data_dir(&self) -> PathBuf {
        if let Some(dir) = non_empty_env("QOMICEX_HOME") {
            return PathBuf::from(dir);
        }
        // 与 core 的 get_data_dir 一致：默认目录下的 `.qomicex-bootstrap`
        // 可以重定向数据目录。
        let default_dir = local_app_data().join("qomicex-launcher");
        if let Ok(content) = std::fs::read_to_string(default_dir.join(".qomicex-bootstrap")) {
            let custom = content.trim();
            if !custom.is_empty() {
                return PathBuf::from(custom);
            }
        }
        default_dir
    }

    fn cache_dir(&self) -> PathBuf {
        self.data_dir().join("cache")
    }

    fn temp_dir(&self) -> PathBuf {
        if let Some(dir) = non_empty_env("QOMICEX_TMPDIR") {
            return PathBuf::from(dir);
        }
        std::env::temp_dir()
    }

    fn default_game_dir(&self) -> Option<PathBuf> {
        minecraft_dir()
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(windows)]
fn local_app_data() -> PathBuf {
    non_empty_env("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(target_os = "macos")]
fn local_app_data() -> PathBuf {
    non_empty_env("HOME")
        .map(|home| PathBuf::from(home).join("Library/Application Support"))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn local_app_data() -> PathBuf {
    non_empty_env("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| non_empty_env("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(windows)]
fn minecraft_dir() -> Option<PathBuf> {
    non_empty_env("APPDATA").map(|dir| PathBuf::from(dir).join(".minecraft"))
}

#[cfg(target_os = "macos")]
fn minecraft_dir() -> Option<PathBuf> {
    non_empty_env("HOME").map(|home| {
        PathBuf::from(home)
            .join("Library/Application Support")
            .join(".minecraft")
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
fn minecraft_dir() -> Option<PathBuf> {
    non_empty_env("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| non_empty_env("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|dir| dir.join(".minecraft"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_game_dir_matches_platform_layout() {
        let paths = DesktopPaths;
        let game = paths.default_game_dir();
        if let Some(game) = game {
            #[cfg(windows)]
            assert!(game.ends_with(".minecraft"));
            #[cfg(unix)]
            assert!(game.to_string_lossy().contains("minecraft"));
        }
        assert!(paths.cache_dir().starts_with(paths.data_dir()));
        assert!(!paths.temp_dir().as_os_str().is_empty());
    }
}
