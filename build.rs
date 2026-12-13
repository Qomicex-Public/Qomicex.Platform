// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

fn main() {
    // exit 截获只在 Android 内嵌 JVM 时需要；桌面平台不编译该 C 文件。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        cc::Build::new()
            .file("src/android/exit_shim.c")
            .compile("qomicex_exit_shim");
    }
}
