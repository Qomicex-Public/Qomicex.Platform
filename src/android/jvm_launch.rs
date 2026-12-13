// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Android JVM 启动：Android 禁止 exec 应用目录里的二进制，`bin/java` 不能用；
//! 改为 dlopen `lib/libjli.so` 并调用 `JLI_Launch`，与 Pojav/FCL 的做法一致。
//!
//! 日志：JLI 写进程级 fd 1/2，启动前 `dup2` 到管道，读线程按行回传 `log_sink`；
//! JVM 退出后恢复原 fd。运行期间宿主进程自身的 stdout/stderr 也会进同一管道。

use std::ffi::CString;
use std::io::{BufRead, BufReader};
use std::os::fd::FromRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use crate::{JvmLaunchPlan, LaunchTarget, LogLine, LogStream, PlatformError, ProcessExit};

type LogSink = Arc<dyn Fn(LogLine) + Send + Sync>;

unsafe extern "C" {
    fn qomicex_exit_impl(code: i32);
}

/// JLI_Launch 结束时调用 libc `exit`。rustc 的 cdylib 只导出 `#[unsafe(no_mangle)]`
/// 的 Rust 符号，因此这里导出 `exit` 并转发给 C 实现：启动帧内 longjmp 回
/// `qomicex_jli_launch`，其余情况 `_exit`。
#[unsafe(no_mangle)]
pub extern "C" fn exit(code: i32) {
    // SAFETY: qomicex_exit_impl 只在两种情况下返回：未激活时 _exit 不返回；
    // 激活时 longjmp，同样不返回。
    unsafe { qomicex_exit_impl(code) };
}

/// `jint JLI_Launch(int argc, char **argv, int jargc, const char** jargv,
///                  int appclassc, const char** appclassv,
///                  const char* fullversion, const char* dotversion,
///                  const char* pname, const char* lname,
///                  jboolean javaargs, jboolean cpwildcard, jboolean javaw, jint ergo)`
type JliLaunch = unsafe extern "C" fn(
    i32,
    *mut *mut libc::c_char,
    i32,
    *mut *const libc::c_char,
    i32,
    *mut *const libc::c_char,
    *const libc::c_char,
    *const libc::c_char,
    *const libc::c_char,
    *const libc::c_char,
    u8,
    u8,
    u8,
    i32,
) -> i32;

pub(crate) struct JvmState {
    exit: Mutex<Option<ProcessExit>>,
    ready: Condvar,
}

pub(crate) struct AndroidJvmHandle {
    state: Arc<JvmState>,
    stop_requested: Arc<AtomicBool>,
    libjvm: PathBuf,
}

impl AndroidJvmHandle {
    pub(crate) fn spawn(plan: JvmLaunchPlan, sink: LogSink) -> Result<Self, PlatformError> {
        let libjvm = plan.java_home.join("lib/server/libjvm.so");
        let state = Arc::new(JvmState {
            exit: Mutex::new(None),
            ready: Condvar::new(),
        });
        let thread_state = state.clone();
        let thread_sink = sink.clone();
        std::thread::Builder::new()
            .name("qomicex-jvm".into())
            .spawn(move || {
                let code = run(plan, &thread_sink).unwrap_or_else(|error| {
                    thread_sink(LogLine {
                        stream: LogStream::Stderr,
                        text: format!("[platform] JVM launch failed: {error}"),
                    });
                    -1
                });
                let exit = ProcessExit {
                    code,
                    success: code == 0,
                };
                *thread_state
                    .exit
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner()) = Some(exit);
                thread_state.ready.notify_all();
            })
            .map_err(|error| PlatformError::Failed(format!("spawn JVM thread: {error}")))?;
        Ok(Self {
            state,
            stop_requested: Arc::new(AtomicBool::new(false)),
            libjvm,
        })
    }
}

impl crate::JvmHandle for AndroidJvmHandle {
    fn pid(&self) -> Option<u32> {
        None
    }

    fn wait(&self) -> Result<ProcessExit, PlatformError> {
        let mut exit = self
            .state
            .exit
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        loop {
            if let Some(value) = exit.as_ref() {
                return Ok(value.clone());
            }
            exit = self
                .state
                .ready
                .wait(exit)
                .unwrap_or_else(|poison| poison.into_inner());
        }
    }

    fn request_stop(&self) {
        // 尽力而为：DestroyJavaVM 让 JVM 走 shutdown hooks。Minecraft 不一定响应，
        // 强制停游戏需要前台服务/进程重启，留给后续。
        self.stop_requested.store(true, Ordering::SeqCst);
        destroy_java_vm(&self.libjvm);
    }
}

/// `:game` 进程内的阻塞入口：JLI 正常退出时返回退出码；进程被 exit 终止则不会返回。
pub(crate) fn run_blocking(plan: JvmLaunchPlan, sink: LogSink) -> i32 {
    run(plan, &sink).unwrap_or_else(|error| {
        sink(LogLine {
            stream: LogStream::Stderr,
            text: format!("[platform] JVM launch failed: {error}"),
        });
        -1
    })
}

fn run(plan: JvmLaunchPlan, sink: &LogSink) -> Result<i32, String> {
    let argv = build_argv(&plan);
    // Android 链接器不会在 libjli 所在目录里找传递依赖（如 libnio -> libnet），
    // 必须显式把 JRE 的 lib 目录放进 LD_LIBRARY_PATH。
    let mut env = plan.env.clone();
    let java_home = plan.java_home.to_string_lossy();
    // lib/server 必须排第一：JLI 的 RequiresSetenv() 检查 LD_LIBRARY_PATH 是否以
    // <jre>/lib/server 开头，否则会 exec 自身一次；Android 禁止 exec 应用私有目录
    // 的二进制，execv 失败后 JLI 直接 exit（java_md.c 的 JRE_ERROR4 路径）。
    let lib_path = format!("{java_home}/lib/server:{java_home}/lib");
    let lib_path = match std::env::var("LD_LIBRARY_PATH") {
        Ok(existing) if !existing.is_empty() => format!("{lib_path}:{existing}"),
        _ => lib_path,
    };
    env.push(("LD_LIBRARY_PATH".into(), lib_path.clone()));
    let env_restore = apply_env(&env)?;
    // bionic 的 linker 在进程启动后不再读 LD_LIBRARY_PATH，setenv 只能满足 JLI 自己的
    // 前缀检查；JVM 的 classloader namespace 需要显式刷新，否则 libnio.so 依赖的
    // libnet.so 会解析失败（UnsatisfiedLinkError: ... in namespace classloader-namespace）。
    update_linker_library_path(&lib_path);

    let jli_path = plan.java_home.join("lib/libjli.so");
    if !jli_path.exists() {
        restore_env(&env_restore);
        return Err(format!("missing {}", jli_path.display()));
    }

    // 必须在 JLI 之前：soname 注册后 libnio -> libnet 这类 DT_NEEDED 才有得可解析。
    preload_jre_libraries(&plan.java_home);

    let redirect = Redirect::install(sink)?;
    let result = launch_jli(&jli_path, &argv);
    redirect.restore();
    restore_env(&env_restore);
    result
}

fn build_argv(plan: &JvmLaunchPlan) -> Vec<CString> {
    let mut args: Vec<String> = Vec::new();
    args.push(
        plan.java_home
            .join("bin/java")
            .to_string_lossy()
            .into_owned(),
    );
    args.extend(plan.jvm_args.iter().cloned());
    match &plan.target {
        LaunchTarget::MainClass {
            main_class,
            classpath,
            program_args,
        } => {
            args.push("-cp".into());
            args.push(join_classpath(classpath));
            args.push(main_class.clone());
            args.extend(program_args.iter().cloned());
        }
        LaunchTarget::Jar {
            path,
            classpath,
            program_args,
        } => {
            if !classpath.is_empty() {
                args.push("-cp".into());
                args.push(join_classpath(classpath));
            }
            args.push("-jar".into());
            args.push(path.to_string_lossy().into_owned());
            args.extend(program_args.iter().cloned());
        }
    }
    args.into_iter()
        .filter_map(|arg| CString::new(arg).ok())
        .collect()
}

fn join_classpath(entries: &[PathBuf]) -> String {
    entries
        .iter()
        .map(|entry| entry.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(":")
}

fn apply_env(
    env: &[(String, String)],
) -> Result<Vec<(String, Option<std::ffi::OsString>)>, String> {
    let mut restore = Vec::with_capacity(env.len());
    for (key, value) in env {
        restore.push((key.clone(), std::env::var_os(key)));
        // SAFETY: 平台层在启动 JVM 前串行设置进程环境，JVM 线程尚未创建其他读者。
        unsafe { std::env::set_var(key, value) };
    }
    Ok(restore)
}

fn restore_env(restore: &[(String, Option<std::ffi::OsString>)]) {
    for (key, value) in restore.iter().rev() {
        match value {
            // SAFETY: 同 apply_env，启动失败/退出后恢复调用前的进程环境。
            Some(value) => unsafe { std::env::set_var(key, value) },
            None => unsafe { std::env::remove_var(key) },
        }
    }
}

fn launch_jli(jli_path: &Path, argv: &[CString]) -> Result<i32, String> {
    // SAFETY: 只加载本机 JRE 自带的 libjli；argv 指针在调用期间有效，库不卸载。
    unsafe {
        promote_self_to_global();
        let path = CString::new(jli_path.to_string_lossy().as_bytes())
            .map_err(|_| format!("invalid jli path: {}", jli_path.display()))?;
        let handle = libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL);
        if handle.is_null() {
            return Err(format!(
                "dlopen {}: {}",
                jli_path.display(),
                last_dl_error()
            ));
        }
        let symbol = libc::dlsym(handle, c"JLI_Launch".as_ptr());
        if symbol.is_null() {
            return Err(format!("dlsym JLI_Launch: {}", last_dl_error()));
        }

        let mut pointers: Vec<*mut libc::c_char> = argv
            .iter()
            .map(|arg| arg.as_ptr() as *mut libc::c_char)
            .collect();
        // 由 C 侧 setjmp 包住调用并截获 JLI 结束时的 exit()，避免退出宿主进程。
        unsafe extern "C" {
            fn qomicex_jli_launch(
                symbol: *mut libc::c_void,
                argc: i32,
                argv: *mut *mut libc::c_char,
            ) -> i32;
        }
        let code = qomicex_jli_launch(symbol, pointers.len() as i32, pointers.as_mut_ptr());
        Ok(code)
    }
}

/// JNI 库默认以 RTLD_LOCAL 加载；先用 dladdr 找到自身并提升为 RTLD_GLOBAL，
/// 之后 libjli 的 `exit` 才会解析到我们导出的符号。
fn promote_self_to_global() {
    // SAFETY: dladdr 对已加载符号总是安全；失败时保持 RTLD_LOCAL 并继续。
    unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        let address = exit as *const () as *const libc::c_void;
        if libc::dladdr(address, &mut info) != 0 && !info.dli_fname.is_null() {
            libc::dlopen(info.dli_fname, libc::RTLD_NOW | libc::RTLD_GLOBAL);
        }
    }
}

/// bionic 的 linker 在进程启动后不再读 `LD_LIBRARY_PATH`；JVM 的 classloader
/// namespace 需要显式刷新库搜索路径，否则 `libnio.so` 依赖的 `libnet.so` 解析失败。
/// 与 PojavLauncher 同做法：优先 `android_update_LD_LIBRARY_PATH`，回退带前缀的变体。
fn update_linker_library_path(path: &str) {
    let Ok(path) = CString::new(path) else {
        return;
    };
    // SAFETY: 只解析系统 libdl 的符号；path 在调用期间有效且未被释放。
    unsafe {
        let handle = libc::dlopen(c"libdl.so".as_ptr(), libc::RTLD_NOW);
        if handle.is_null() {
            return;
        }
        let mut update = std::ptr::null_mut();
        for name in [
            c"android_update_LD_LIBRARY_PATH",
            c"__loader_android_update_LD_LIBRARY_PATH",
        ] {
            let symbol = libc::dlsym(handle, name.as_ptr());
            if !symbol.is_null() {
                update = symbol;
                break;
            }
        }
        // 两个符号都缺失时保持 setenv 的原有行为，不中断启动。
        if update.is_null() {
            return;
        }
        let call: unsafe extern "C" fn(*const libc::c_char) = std::mem::transmute(update);
        call(path.as_ptr());
    }
}

/// 按绝对路径预加载 JRE 的 `.so`。bionic 的 `LD_LIBRARY_PATH` 与
/// `android_update_LD_LIBRARY_PATH` 只影响默认 namespace，管不到 ART 的
/// classloader namespace；先把库装进来，`DT_NEEDED`（libnio.so 依赖 libnet.so）
/// 才会命中已加载的 soname，而不是去 namespace 里搜。与 PojavLauncher 一致。
fn preload_jre_libraries(java_home: &Path) {
    let mut libraries: Vec<PathBuf> = Vec::new();
    for dir in [java_home.join("lib"), java_home.join("lib").join("server")] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|extension| extension == "so") {
                libraries.push(path);
            }
        }
    }
    // 两轮：库之间互相依赖时第一轮可能失败，第二轮补齐；单个失败忽略，
    // 真正缺库仍会在 JVM 使用时报错。
    for _ in 0..2 {
        for library in &libraries {
            let Ok(path) = CString::new(library.to_string_lossy().as_bytes()) else {
                continue;
            };
            // SAFETY: 只加载本机 JRE 目录内的 .so，句柄保持存活不卸载。
            unsafe {
                libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL);
            }
        }
    }
}

fn last_dl_error() -> String {
    // SAFETY: dlerror 返回线程内静态字符串或 null。
    unsafe {
        let error = libc::dlerror();
        if error.is_null() {
            "unknown dl error".to_string()
        } else {
            std::ffi::CStr::from_ptr(error)
                .to_string_lossy()
                .into_owned()
        }
    }
}

struct Redirect {
    saved_out: i32,
    saved_err: i32,
    write_out: i32,
    write_err: i32,
}

impl Redirect {
    fn install(sink: &LogSink) -> Result<Self, String> {
        let (out_read, out_write) = pipe()?;
        let (err_read, err_write) = pipe()?;
        // SAFETY: 标准 fd 的 dup/dup2 只在启动 JVM 前调用；失败时返回错误。
        let saved_out = unsafe { libc::dup(libc::STDOUT_FILENO) };
        let saved_err = unsafe { libc::dup(libc::STDERR_FILENO) };
        if saved_out < 0 || saved_err < 0 {
            return Err("dup stdio 失败".to_string());
        }
        unsafe {
            libc::dup2(out_write, libc::STDOUT_FILENO);
            libc::dup2(err_write, libc::STDERR_FILENO);
            libc::close(out_write);
            libc::close(err_write);
        }
        spawn_reader(out_read, LogStream::Stdout, sink.clone());
        spawn_reader(err_read, LogStream::Stderr, sink.clone());
        Ok(Self {
            saved_out,
            saved_err,
            write_out: out_write,
            write_err: err_write,
        })
    }

    fn restore(&self) {
        // SAFETY: 恢复 JVM 启动前的 fd；write 端已在 install 关闭，这里只恢复标准 fd。
        unsafe {
            libc::dup2(self.saved_out, libc::STDOUT_FILENO);
            libc::dup2(self.saved_err, libc::STDERR_FILENO);
            libc::close(self.saved_out);
            libc::close(self.saved_err);
        }
        let _ = (self.write_out, self.write_err);
    }
}

fn pipe() -> Result<(i32, i32), String> {
    let mut fds = [0i32; 2];
    // SAFETY: 标准 pipe(2)；fds 长度固定为 2。
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(format!("pipe 失败: {}", std::io::Error::last_os_error()));
    }
    Ok((fds[0], fds[1]))
}

fn spawn_reader(fd: i32, stream: LogStream, sink: LogSink) {
    std::thread::spawn(move || {
        // SAFETY: fd 由 pipe 创建且只在这里接管所有权。
        let file = unsafe { std::fs::File::from_raw_fd(fd) };
        let reader = BufReader::new(file);
        for line in reader.lines() {
            match line {
                Ok(text) => sink(LogLine { stream, text }),
                Err(_) => break,
            }
        }
    });
}

#[repr(C)]
struct JniInvokeInterface {
    reserved0: *const libc::c_void,
    reserved1: *const libc::c_void,
    reserved2: *const libc::c_void,
    destroy_java_vm: unsafe extern "C" fn(*const JniInvokeInterface) -> i32,
    attach_current_thread: *const libc::c_void,
    detach_current_thread: *const libc::c_void,
    get_env: *const libc::c_void,
    attach_current_thread_as_daemon: *const libc::c_void,
}

fn destroy_java_vm(libjvm_path: &Path) {
    type GetCreatedJavaVms =
        unsafe extern "C" fn(*mut *const JniInvokeInterface, i32, *mut i32) -> i32;
    // SAFETY: 仅当 JVM 已由本进程启动时才会取到 vm；符号缺失时静默跳过。
    unsafe {
        let Ok(library) = libloading::Library::new(libjvm_path) else {
            return;
        };
        let Ok(get_vms) = library.get::<GetCreatedJavaVms>(b"JNI_GetCreatedJavaVMs\0") else {
            return;
        };
        let mut vm: *const JniInvokeInterface = std::ptr::null();
        let mut count = 0;
        if get_vms(&mut vm as *mut _, 1, &mut count) == 0 && count > 0 && !vm.is_null() {
            let destroy = (*vm).destroy_java_vm;
            let _ = destroy(vm);
        }
    }
}
