// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! 平台层错误。

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlatformError {
    /// Android `PlatformBridge.init` 之前调用平台能力。
    #[error("platform not initialized")]
    NotInitialized,
    /// 当前平台不提供该能力；调用方应先检查 `supported()`。
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Failed(String),
    #[error("timeout")]
    Timeout,
    #[error("cancelled")]
    Cancelled,
}
