// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! 桌面实现：Windows / macOS / Linux / FreeBSD。

mod dialogs;
mod java;
mod jvm;
mod network;
mod paths;

use std::sync::Arc;

use crate::Platform;

pub fn build() -> Platform {
    Platform {
        paths: Arc::new(paths::DesktopPaths),
        jvm: Arc::new(jvm::DesktopJvmHost),
        java: Arc::new(java::DesktopJavaEnvironment),
        network: Arc::new(network::DesktopNetworkHost),
        dialogs: Arc::new(dialogs::DesktopDialogHost),
    }
}
