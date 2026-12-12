// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! 桌面 Java 候选来源：环境变量、注册表（Windows）、高优先级目录、
//! macOS `java_home`、PATH。校验与排序仍由 core 的 JavaProvider 负责。

use std::path::{Path, PathBuf};

use crate::{JavaCandidate, JavaCandidateSource, JavaEnvironment, JreArch, JreOs, JrePlatform};

pub struct DesktopJavaEnvironment;

impl JavaEnvironment for DesktopJavaEnvironment {
    fn candidates(&self) -> Vec<JavaCandidate> {
        let mut out = Vec::new();
        env_candidates(&mut out);
        #[cfg(windows)]
        registry_candidates(&mut out);
        high_priority_candidates(&mut out);
        #[cfg(target_os = "macos")]
        macos_java_home_candidates(&mut out);
        path_candidates(&mut out);
        out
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

fn java_binary_in_home(home: &Path) -> Option<PathBuf> {
    let bin = home.join("bin");
    if !bin.is_dir() {
        return None;
    }
    let name = if cfg!(windows) { "java.exe" } else { "java" };
    let java = bin.join(name);
    java.is_file().then_some(java)
}

fn push_home(out: &mut Vec<JavaCandidate>, home: &Path, source: JavaCandidateSource) {
    if let Some(java_path) = java_binary_in_home(home) {
        out.push(JavaCandidate { java_path, source });
    }
}

fn env_candidates(out: &mut Vec<JavaCandidate>) {
    for name in ["JAVA_HOME", "JDK_HOME", "JRE_HOME"] {
        let Ok(value) = std::env::var(name) else {
            continue;
        };
        let path = value.trim();
        if !path.is_empty() {
            push_home(
                out,
                Path::new(path),
                JavaCandidateSource::Env(name.to_string()),
            );
        }
    }
}

#[cfg(windows)]
fn env_dir(name: &str) -> String {
    std::env::var_os(name)
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

#[cfg(windows)]
fn env_user_profile() -> String {
    env_dir("USERPROFILE")
}

#[cfg(not(windows))]
fn env_user_profile() -> String {
    std::env::var_os("HOME")
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

#[cfg(windows)]
fn system_drive_root() -> String {
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let text = system_root.to_string_lossy();
    if text.len() >= 2 && text.as_bytes()[1] == b':' {
        format!("{}\\", &text[..2])
    } else {
        "C:\\".to_string()
    }
}

fn join_path(base: &str, sub: &str) -> String {
    Path::new(base).join(sub).to_string_lossy().into_owned()
}

#[cfg(windows)]
fn high_priority_bases() -> Vec<String> {
    let pf = env_dir("ProgramFiles");
    let pf86 = env_dir("ProgramFiles(x86)");
    let local_app_data = env_dir("LOCALAPPDATA");
    let app_data = env_dir("APPDATA");
    let user_profile = env_user_profile();
    let common_app_data = env_dir("ProgramData");
    let system_drive = system_drive_root();
    vec![
        join_path(&pf, "Java"),
        join_path(&pf, "Eclipse Adoptium"),
        join_path(&pf, "Eclipse Foundation"),
        join_path(&pf, "Amazon Corretto"),
        join_path(&join_path(&pf, "Microsoft"), "jdk"),
        join_path(&pf, "BellSoft"),
        join_path(&pf, "Semeru"),
        join_path(&pf, "Zulu"),
        join_path(&pf, "SapMachine"),
        join_path(&pf, "RedHat"),
        join_path(&pf, "ojdkbuild"),
        join_path(&pf, "GraalVM"),
        join_path(&pf, "Liberica"),
        join_path(&pf, "Temurin"),
        join_path(&pf86, "Java"),
        join_path(&pf86, "Eclipse Adoptium"),
        join_path(&local_app_data, "JetBrains"),
        join_path(&pf, "JetBrains"),
        join_path(&pf, "Android"),
        join_path(&system_drive, "Android"),
        join_path(&user_profile, ".jdks"),
        join_path(&join_path(&local_app_data, "Programs"), "Java"),
        join_path(&join_path(&user_profile, "scoop"), "apps"),
        join_path(&join_path(&system_drive, "tools"), "java"),
        join_path(&join_path(&common_app_data, "chocolatey"), "lib"),
        join_path(&app_data, ".minecraft/runtime"),
    ]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn high_priority_bases() -> Vec<String> {
    let home = env_user_profile();
    vec![
        "/usr/lib/jvm".to_string(),
        "/usr/java".to_string(),
        "/opt/java".to_string(),
        "/usr/local/java".to_string(),
        "/snap".to_string(),
        "/var/snap".to_string(),
        join_path(&home, ".sdkman/candidates/java"),
        join_path(&home, ".jabba/jdk"),
        join_path(&home, ".asdf/installs/java"),
        join_path(&home, ".jenv/versions"),
        "/usr/lib64/jvm".to_string(),
        "/usr/local/lib/jvm".to_string(),
        "/opt/jdk".to_string(),
        "/opt/jre".to_string(),
        "/usr/local/jdk".to_string(),
        "/usr/local/jre".to_string(),
    ]
}

#[cfg(target_os = "macos")]
fn high_priority_bases() -> Vec<String> {
    let home = env_user_profile();
    vec![
        "/Library/Java/JavaVirtualMachines".to_string(),
        join_path(&home, "Library/Java/JavaVirtualMachines"),
        "/System/Library/Java/JavaVirtualMachines".to_string(),
        "/opt/homebrew/opt".to_string(),
        "/usr/local/opt".to_string(),
        join_path(&home, ".sdkman/candidates/java"),
        join_path(&home, ".jabba/jdk"),
        join_path(&home, ".asdf/installs/java"),
        join_path(&home, ".jenv/versions"),
        "/usr/local/Cellar/openjdk".to_string(),
        "/opt/local/Library/Java".to_string(),
        "/usr/libexec/java_home".to_string(),
    ]
}

fn high_priority_candidates(out: &mut Vec<JavaCandidate>) {
    for base in high_priority_bases() {
        if !Path::new(&base).is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            push_home(
                out,
                &entry.path(),
                JavaCandidateSource::HighPriority(base.clone()),
            );
        }
    }
}

#[cfg(windows)]
fn registry_candidates(out: &mut Vec<JavaCandidate>) {
    const REGISTRY_KEYS: &[&str] = &[
        r"SOFTWARE\JavaSoft\Java Runtime Environment",
        r"SOFTWARE\JavaSoft\Java Development Kit",
        r"SOFTWARE\JavaSoft\JDK",
        r"SOFTWARE\WOW6432Node\JavaSoft\Java Runtime Environment",
        r"SOFTWARE\WOW6432Node\JavaSoft\Java Development Kit",
        r"SOFTWARE\WOW6432Node\JavaSoft\JDK",
        r"SOFTWARE\Eclipse Adoptium\JDK",
        r"SOFTWARE\Eclipse Adoptium\JRE",
        r"SOFTWARE\Microsoft\JDK",
        r"SOFTWARE\Amazon\Corretto",
        r"SOFTWARE\BellSoft\Liberica",
        r"SOFTWARE\Azul Systems\Zulu",
        r"SOFTWARE\AdoptOpenJDK\JDK",
        r"SOFTWARE\AdoptOpenJDK\JRE",
        r"SOFTWARE\Semeru\JDK",
        r"SOFTWARE\Semeru\JRE",
    ];

    for key_path in REGISTRY_KEYS {
        let Some(sub_keys) = reg_query_subkeys(key_path) else {
            continue;
        };
        for sub_key in sub_keys {
            let Some(java_home) = reg_query_value(key_path, &sub_key, "JavaHome") else {
                continue;
            };
            if !java_home.is_empty() {
                push_home(
                    out,
                    Path::new(&java_home),
                    JavaCandidateSource::Registry((*key_path).to_string()),
                );
            }
        }
    }
}

#[cfg(windows)]
fn reg_query_subkeys(key_path: &str) -> Option<Vec<String>> {
    let full_key = format!(r"HKLM\{key_path}");
    let output = std::process::Command::new("reg")
        .arg("query")
        .arg(&full_key)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut subkeys = Vec::new();
    for line in text.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('(') {
            continue;
        }
        if trimmed.contains("REG_SZ")
            || trimmed.contains("REG_EXPAND_SZ")
            || trimmed.contains("REG_DWORD")
            || trimmed.contains("REG_QWORD")
            || trimmed.contains("REG_BINARY")
            || trimmed.contains("REG_MULTI_SZ")
            || trimmed.contains("REG_NONE")
        {
            continue;
        }
        subkeys.push(trimmed.to_string());
    }
    Some(subkeys)
}

#[cfg(windows)]
fn reg_query_value(key_path: &str, sub_key: &str, value_name: &str) -> Option<String> {
    let full_key = format!(r"HKLM\{key_path}\{sub_key}");
    let output = std::process::Command::new("reg")
        .arg("query")
        .arg(&full_key)
        .arg("/v")
        .arg(value_name)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else {
            continue;
        };
        if !name.eq_ignore_ascii_case(value_name) {
            continue;
        }
        let Some(r#type) = parts.next() else {
            continue;
        };
        if !r#type.starts_with("REG_") {
            continue;
        }
        let data = parts.collect::<Vec<_>>().join(" ");
        if data.is_empty() {
            continue;
        }
        return Some(data.trim_matches('"').to_string());
    }
    None
}

#[cfg(target_os = "macos")]
fn macos_java_home_candidates(out: &mut Vec<JavaCandidate>) {
    let Ok(output) = std::process::Command::new("/usr/libexec/java_home")
        .arg("-V")
        .output()
    else {
        return;
    };
    let text = String::from_utf8_lossy(&output.stderr);
    for line in text.lines() {
        let Some(path) = line.rsplit(' ').next() else {
            continue;
        };
        if path.starts_with('/') {
            push_home(out, Path::new(path), JavaCandidateSource::JavaHome);
        }
    }
}

fn path_candidates(out: &mut Vec<JavaCandidate>) {
    let Some(path_var) = std::env::var_os("PATH") else {
        return;
    };
    let path_var = path_var.to_string_lossy();
    if path_var.is_empty() {
        return;
    }
    let separator = if cfg!(windows) { ';' } else { ':' };
    let java_name = if cfg!(windows) { "java.exe" } else { "java" };

    for entry in path_var.split(separator) {
        let entry = entry.trim();
        if entry.is_empty() || !Path::new(entry).is_dir() {
            continue;
        }
        let java_path = Path::new(entry).join(java_name);
        if java_path.is_file() {
            out.push(JavaCandidate {
                java_path,
                source: JavaCandidateSource::Path,
            });
        } else if entry.to_lowercase().ends_with("bin") {
            // 与迁移前逐字一致：`EndsWith("bin")` 分支仍检查当前目录下的 java。
            let java_path = Path::new(entry).join(java_name);
            if java_path.is_file() {
                out.push(JavaCandidate {
                    java_path,
                    source: JavaCandidateSource::Path,
                });
            }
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
    fn java_binary_requires_bin_java() {
        let root = std::env::temp_dir().join(format!("qmx-platform-java-{}", std::process::id()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        assert!(java_binary_in_home(&root).is_none());
        let name = if cfg!(windows) { "java.exe" } else { "java" };
        std::fs::write(bin.join(name), b"").unwrap();
        assert_eq!(java_binary_in_home(&root), Some(bin.join(name)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
