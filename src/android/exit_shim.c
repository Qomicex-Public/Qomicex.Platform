// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

// JLI_Launch 正常结束时调用 libc exit()，会把宿主进程（Tauri/WebView）一起退出。
// 这里把 exit 截获为 longjmp，只在 qomicex_jli_launch 的调用帧内生效；其余 exit
// 仍走 libc 的 _exit。与 PojavLauncher/FCL 的 in-process 启动方式一致。

#include <setjmp.h>
#include <stddef.h>
#include <unistd.h>

typedef int (*qomicex_jli_fn)(int, char **, int, const char **, int, const char **,
                              const char *, const char *, const char *, const char *,
                              unsigned char, unsigned char, unsigned char, int);

static _Thread_local jmp_buf qomicex_exit_env;
static _Thread_local int qomicex_exit_active;
static _Thread_local int qomicex_exit_code;

// 注意：不在这里定义 exit。rustc 的 cdylib 只会导出 crate 内 #[no_mangle] 的 Rust 符号，
// C 静态库符号会被 --exclude-libs 本地化；由 Rust 侧导出 exit 并转发到本函数。
void qomicex_exit_impl(int code) {
    if (qomicex_exit_active) {
        qomicex_exit_active = 0;
        qomicex_exit_code = code;
        longjmp(qomicex_exit_env, 1);
    }
    _exit(code);
}

int qomicex_jli_launch(void *symbol, int argc, char **argv) {
    qomicex_exit_active = 1;
    if (setjmp(qomicex_exit_env) != 0) {
        qomicex_exit_active = 0;
        return qomicex_exit_code;
    }
    qomicex_exit_code = ((qomicex_jli_fn)symbol)(argc, argv, 0, NULL, 0, NULL, "", "",
                                                   "java", "java", 0, 1, 0, 0);
    qomicex_exit_active = 0;
    return qomicex_exit_code;
}
