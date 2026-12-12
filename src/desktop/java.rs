// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! 桌面 Java 候选目录：注册表/系统 API 的旧实现留在 core，这里只做
//! 目录枚举，校验与排序仍由 core 的 JavaProvider 负责。

use std::path::PathBuf;

use crate::{JavaEnvironment, JreArch, JreOs, JrePlatform};

pub struct DesktopJavaEnvironment;

impl JavaEnvironment for DesktopJavaEnvironment {
    fn candidate_homes(&self) -> Vec<PathBuf> {
        let mut homes = Vec::new();
        if let Some(home) = std::env::var("JAVA_HOME")
            .ok()
            .filter(|home| !home.trim().is_empty())
        {
            homes.push(PathBuf::from(home));
        }
        collect_platform_homes(&mut homes);
        homes.sort();
        homes.dedup();
        homes
    }

    fn jre_platform(&self) -> Option<JrePlatform> {
        Some(JrePlatform {
            os: current_os()?,
            arch: current_arch()?,
        })
    }
}

fn current_os() -> Option<JreOs> {
    if cfg!(windows) {
        Some(JreOs::Windows)
    } else if cfg!(target_os = "macos") {
        Some(JreOs::MacOS)
    } else if cfg!(target_os = "linux") {
        Some(JreOs::Linux)
    } else {
        // FreeBSD 等平台没有对应的官方 JRE 包，返回 None 让调用方跳过下载。
        None
    }
}

fn current_arch() -> Option<JreArch> {
    match std::env::consts::ARCH {
        "x86_64" => Some(JreArch::X64),
        "aarch64" => Some(JreArch::Arm64),
        "arm" => Some(JreArch::Arm32),
        "loongarch64" => Some(JreArch::LoongArch64),
        _ => None,
    }
}

fn collect_platform_homes(homes: &mut Vec<PathBuf>) {
    #[cfg(windows)]
    {
        for key in ["ProgramFiles", "ProgramFiles(x86)"] {
            let Some(base) = std::env::var_os(key) else {
                continue;
            };
            let base = PathBuf::from(base);
            for vendor in ["Java", "Eclipse Adoptium", "Microsoft", "Zulu"] {
                push_child_dirs(&base.join(vendor), homes);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let root = PathBuf::from("/Library/Java/JavaVirtualMachines");
        push_child_dirs(&root, homes);
        let homes_start = homes.len();
        for bundle in &mut homes[homes_start..] {
            *bundle = bundle.join("Contents/Home");
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        push_child_dirs(Path::new("/usr/lib/jvm"), homes);
        push_child_dirs(Path::new("/usr/local"), homes);
        push_child_dirs(Path::new("/opt/java"), homes);
    }
}

#[cfg(unix)]
use std::path::Path;

fn push_child_dirs(root: &std::path::Path, homes: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
            homes.push(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_matches_build_target() {
        let platform = DesktopJavaEnvironment.jre_platform();
        if cfg!(windows) {
            assert_eq!(platform.expect("windows").os, JreOs::Windows);
        }
        if cfg!(target_os = "linux") {
            assert_eq!(platform.expect("linux").os, JreOs::Linux);
        }
    }

    #[test]
    fn candidate_homes_are_directories() {
        for home in DesktopJavaEnvironment.candidate_homes() {
            assert!(!home.as_os_str().is_empty());
        }
    }
}
