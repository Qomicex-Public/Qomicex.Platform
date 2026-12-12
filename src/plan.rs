// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! JVM 启动计划与日志模型。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LogStream {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLine {
    pub stream: LogStream,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LaunchTarget {
    MainClass {
        main_class: String,
        classpath: Vec<PathBuf>,
        program_args: Vec<String>,
    },
    /// `classpath` 为空 = `java -jar`；非空 = `-cp <classpath> -jar <path>`。
    Jar {
        path: PathBuf,
        classpath: Vec<PathBuf>,
        program_args: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JvmLaunchPlan {
    pub java_home: PathBuf,
    pub target: LaunchTarget,
    pub jvm_args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Android 实现忽略：进程工作目录固定，chdir 会影响全局。
    pub cwd: Option<PathBuf>,
    /// Android v0 恒为 None；Phase 3 接入渲染器后填。
    pub renderer_library: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessExit {
    /// 正常退出为进程 exit code；崩溃或无法获取时为 -1。
    pub code: i32,
    /// `code == 0`。
    pub success: bool,
}
