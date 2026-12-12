// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! 桌面原生文件/目录选择：rfd 只在 Windows / macOS / Linux 有后端。
//! 其余桌面平台返回 `Unsupported`，由调用方提示，不用空结果冒充取消。

use std::path::PathBuf;

use crate::{DialogHost, DialogOptions, PlatformError};

pub struct DesktopDialogHost;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
impl DialogHost for DesktopDialogHost {
    fn pick(
        &self,
        options: &DialogOptions,
        parent: Option<&dyn crate::DialogParent>,
    ) -> Result<Option<PathBuf>, PlatformError> {
        let mut dialog = rfd::FileDialog::new();
        if let Some(parent) = parent {
            dialog = dialog.set_parent(parent);
        }
        if let Some(title) = &options.title {
            dialog = dialog.set_title(title);
        }
        if let Some(path) = &options.default_path {
            dialog = dialog.set_directory(path);
        }
        for filter in &options.filters {
            let extensions: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
            dialog = dialog.add_filter(&filter.name, &extensions);
        }

        let picked = if options.directory {
            dialog.pick_folder()
        } else {
            dialog.pick_file()
        };
        Ok(picked)
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
impl DialogHost for DesktopDialogHost {
    fn pick(
        &self,
        _options: &DialogOptions,
        _parent: Option<&dyn crate::DialogParent>,
    ) -> Result<Option<PathBuf>, PlatformError> {
        Err(PlatformError::Unsupported("native file dialog"))
    }
}
