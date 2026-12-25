// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! JNI 绑定：Rust ↔ Kotlin `com.qomicex.platform.PlatformBridge`。
//!
//! Kotlin 侧只负责平台绑定（Context 目录、DNS、MulticastLock、JVM 引导），
//! 不感知业务。类名是全限定契约，重命名视为 breaking change。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

#[cfg(target_os = "android")]
use jni::objects::JObject;
use jni::objects::{JClass, JString, JValue};
use jni::sys::{jint, jlong};
use jni::{JNIEnv, JavaVM};

use crate::{JvmLaunchPlan, LogLine, LogStream, PlatformError, ProcessExit};

const BRIDGE_CLASS: &str = "com/qomicex/platform/PlatformBridge";

static VM: OnceLock<JavaVM> = OnceLock::new();
static CLASS: OnceLock<jni::objects::GlobalRef> = OnceLock::new();

pub fn initialized() -> bool {
    VM.get().is_some()
}

fn vm() -> Result<&'static JavaVM, PlatformError> {
    VM.get().ok_or(PlatformError::NotInitialized)
}

fn clear_exception(env: &mut JNIEnv) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

fn map_jni_error(context: &str, error: impl std::fmt::Display) -> PlatformError {
    PlatformError::Failed(format!("{context}: {error}"))
}

fn with_env<T>(
    f: impl FnOnce(&mut JNIEnv) -> Result<T, PlatformError>,
) -> Result<T, PlatformError> {
    let vm = vm()?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|error| map_jni_error("attach JVM thread", error))?;
    match f(&mut env) {
        Ok(value) => Ok(value),
        Err(error) => {
            clear_exception(&mut env);
            Err(error)
        }
    }
}

fn bridge_class<'local>(env: &mut JNIEnv<'local>) -> Result<JClass<'local>, PlatformError> {
    let global = CLASS.get().ok_or(PlatformError::NotInitialized)?;
    let local = env
        .new_local_ref(global.as_obj())
        .map_err(|error| map_jni_error("bridge class ref", error))?;
    Ok(JClass::from(local))
}

fn platform_string(name: &str) -> Result<String, PlatformError> {
    with_env(|env| {
        let class = bridge_class(env)?;
        let value = env
            .call_static_method(class, name, "()Ljava/lang/String;", &[])
            .map_err(|error| map_jni_error(name, error))?;
        let object = value.l().map_err(|error| map_jni_error(name, error))?;
        let text = JString::from(object);
        let text = env
            .get_string(&text)
            .map_err(|error| map_jni_error(name, error))?;
        Ok(String::from(text))
    })
}

fn call_static_long(name: &str, signature: &str, args: &[JValue]) -> Result<i64, PlatformError> {
    with_env(|env| {
        let class = bridge_class(env)?;
        let value = env
            .call_static_method(class, name, signature, args)
            .map_err(|error| map_jni_error(name, error))?;
        value.j().map_err(|error| map_jni_error(name, error))
    })
}

fn call_static_void(name: &str, signature: &str, args: &[JValue]) -> Result<(), PlatformError> {
    with_env(|env| {
        let class = bridge_class(env)?;
        env.call_static_method(class, name, signature, args)
            .map(|_| ())
            .map_err(|error| map_jni_error(name, error))
    })
}

pub fn data_dir() -> Result<PathBuf, PlatformError> {
    platform_string("dataDir").map(PathBuf::from)
}

pub fn cache_dir() -> Result<PathBuf, PlatformError> {
    platform_string("cacheDir").map(PathBuf::from)
}

pub fn temp_dir() -> Result<PathBuf, PlatformError> {
    platform_string("tempDir").map(PathBuf::from)
}

pub fn external_dir() -> Result<PathBuf, PlatformError> {
    platform_string("externalDir").map(PathBuf::from)
}

pub fn jre_platform() -> Result<String, PlatformError> {
    platform_string("jrePlatform")
}

pub fn system_dns() -> Result<Vec<std::net::IpAddr>, PlatformError> {
    let json = platform_string("systemDns")?;
    let values: Vec<String> = serde_json::from_str(&json).unwrap_or_default();
    Ok(values
        .into_iter()
        .filter_map(|value| value.parse().ok())
        .collect())
}

pub fn acquire_multicast_lock() -> Option<Box<dyn crate::MulticastGuard>> {
    let count = call_static_long("acquireMulticastLock", "()J", &[]).ok()?;
    (count > 0).then(|| Box::new(AndroidMulticastGuard) as Box<dyn crate::MulticastGuard>)
}

struct AndroidMulticastGuard;

impl crate::MulticastGuard for AndroidMulticastGuard {}

impl Drop for AndroidMulticastGuard {
    fn drop(&mut self) {
        let _ = call_static_long("releaseMulticastLock", "()J", &[]);
    }
}

/// 按 handle 关联一次 JVM 运行：日志 sink、终态与等待条件变量。
pub(crate) type LogSink = Arc<dyn Fn(LogLine) + Send + Sync>;

pub(crate) struct WaitState {
    exit: Mutex<Option<ProcessExit>>,
    ready: Condvar,
    sink: Mutex<Option<LogSink>>,
}

static HANDLES: OnceLock<Mutex<HashMap<i64, Arc<WaitState>>>> = OnceLock::new();

fn handles() -> &'static Mutex<HashMap<i64, Arc<WaitState>>> {
    HANDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Kotlin 侧可能在 `startJvm` 返回前就送出终态（例如 `bindService` 失败时同步回调），
/// 此时 handle 尚未登记，直接丢弃会让 `wait()` 永久阻塞。先缓存，登记时补偿。
static EARLY_EXITS: OnceLock<Mutex<HashMap<i64, i32>>> = OnceLock::new();

fn early_exits() -> &'static Mutex<HashMap<i64, i32>> {
    EARLY_EXITS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 把终态写入等待状态并唤醒等待方；调用方需保证 handle 已从注册表移除。
fn settle(state: &WaitState, code: i32) {
    let exit = ProcessExit {
        code,
        success: code == 0,
    };
    *state
        .exit
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(exit);
    state.ready.notify_all();
}

/// 登记等待状态；若终态在登记前已到达，立即结算。
/// `handles` 与 `early_logs` 始终按同一顺序一起加锁，避免回调在登记间隙写回已清空的缓冲。
fn register(handle: i64, state: Arc<WaitState>) {
    let buffered = {
        let mut map = handles()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        map.insert(handle, state.clone());
        early_logs()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&handle)
            .unwrap_or_default()
    };
    for line in buffered {
        send_to_sink(&state, line);
    }
    let early = early_exits()
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&handle));
    if let Some(code) = early {
        if let Ok(mut map) = handles().lock() {
            map.remove(&handle);
        }
        settle(&state, code);
    }
}

/// Kotlin 回传的日志可能早于 `launch()` 注册 handle（bind 失败/服务秒断），先缓冲。
static EARLY_LOGS: OnceLock<Mutex<HashMap<i64, Vec<LogLine>>>> = OnceLock::new();

fn early_logs() -> &'static Mutex<HashMap<i64, Vec<LogLine>>> {
    EARLY_LOGS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn send_to_sink(state: &WaitState, line: LogLine) {
    let sink = state.sink.lock().ok().and_then(|sink| sink.clone());
    if let Some(sink) = sink {
        sink(line);
    }
}

pub(crate) fn launch(
    plan_json: &str,
    log_sink: LogSink,
) -> Result<(i64, Arc<WaitState>), PlatformError> {
    let handle = with_env(|env| {
        let class = bridge_class(env)?;
        let payload = env
            .new_string(plan_json)
            .map_err(|error| map_jni_error("startJvm payload", error))?;
        let value = env
            .call_static_method(
                class,
                "startJvm",
                "(Ljava/lang/String;)J",
                &[JValue::Object(&payload)],
            )
            .map_err(|error| map_jni_error("startJvm", error))?;
        value.j().map_err(|error| map_jni_error("startJvm", error))
    })?;

    let state = Arc::new(WaitState {
        exit: Mutex::new(None),
        ready: Condvar::new(),
        sink: Mutex::new(Some(log_sink)),
    });
    register(handle, state.clone());
    Ok((handle, state))
}

pub(crate) fn wait(state: &WaitState) -> Result<ProcessExit, PlatformError> {
    let mut exit = state.exit.lock().unwrap_or_else(|p| p.into_inner());
    loop {
        if let Some(exit) = exit.as_ref() {
            return Ok(exit.clone());
        }
        exit = state.ready.wait(exit).unwrap_or_else(|p| p.into_inner());
    }
}

pub(crate) fn request_stop(handle: i64) {
    let _ = call_static_void("stopJvm", "(J)V", &[JValue::Long(handle)]);
}

/// Kotlin `PlatformBridge.init(context)` 的 JNI 入口：保存 VM/类引用与目录。
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_qomicex_platform_PlatformBridge_nativeInitialize(
    mut env: JNIEnv,
    _class: JClass,
    data: JString,
    cache: JString,
    temp: JString,
) {
    let outcome =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(), String> {
            let vm = env
                .get_java_vm()
                .map_err(|error| format!("get JavaVM: {error}"))?;
            if VM.set(vm).is_err() && VM.get().is_none() {
                return Err("JavaVM 已被其它实现占用".to_string());
            }
            let class = env
                .find_class(BRIDGE_CLASS)
                .map_err(|error| format!("find {BRIDGE_CLASS}: {error}"))?;
            let global = env
                .new_global_ref(class)
                .map_err(|error| format!("global ref {BRIDGE_CLASS}: {error}"))?;
            let _ = CLASS.set(global);

            let read = |env: &mut JNIEnv, value: &JString, name: &str| -> Result<String, String> {
                env.get_string(value)
                    .map(String::from)
                    .map_err(|error| format!("read {name}: {error}"))
            };
            let data = read(&mut env, &data, "dataDir")?;
            let cache = read(&mut env, &cache, "cacheDir")?;
            let temp = read(&mut env, &temp, "tempDir")?;
            if data.trim().is_empty() || cache.trim().is_empty() || temp.trim().is_empty() {
                return Err("Kotlin 传入的平台目录为空".to_string());
            }
            super::mark_initialized(
                PathBuf::from(data),
                PathBuf::from(cache),
                PathBuf::from(temp),
            );
            Ok(())
        }));
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(error)) => log::error!("[platform] nativeInitialize failed: {error}"),
        Err(_) => log::error!("[platform] nativeInitialize panicked"),
    }
}

/// Kotlin 日志回调：`linesJson` 为字符串数组，`stream` 0=stdout / 1=stderr。
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_qomicex_platform_PlatformBridge_nativeOnJvmLog(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    stream: jint,
    lines: JString,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let payload = env.get_string(&lines).map(String::from).unwrap_or_default();
        let lines: Vec<String> = serde_json::from_str(&payload).unwrap_or_default();
        let stream = if stream == 0 {
            LogStream::Stdout
        } else {
            LogStream::Stderr
        };
        let state = {
            let map = handles()
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if let Some(state) = map.get(&handle).cloned() {
                Some(state)
            } else {
                let mut early = early_logs()
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                let entry = early.entry(handle).or_default();
                for text in &lines {
                    entry.push(LogLine {
                        stream,
                        text: text.clone(),
                    });
                }
                None
            }
        };
        if let Some(state) = state {
            for text in lines {
                send_to_sink(&state, LogLine { stream, text });
            }
        }
    }))
    .unwrap_or_else(|_| log::error!("[platform] nativeOnJvmLog panicked"));
}

/// Kotlin 终态回调：只应触发一次；handle 从注册表移除，等待方仍持有 Arc。
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_qomicex_platform_PlatformBridge_nativeOnJvmExit(
    mut _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    code: jint,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let state = handles()
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&handle));
        match state {
            Some(state) => settle(&state, code),
            // 终态早于登记：缓存，等 launch 登记时补偿。
            None => {
                if let Ok(mut map) = early_exits().lock() {
                    map.insert(handle, code);
                }
            }
        }
    }))
    .unwrap_or_else(|_| log::error!("[platform] nativeOnJvmExit panicked"));
}

// ── 窗口层（EGL 桥）─────────────────────────────────

/// Kotlin `PlatformBridge.setupBridgeWindow(surface)`：把 Surface 交给 EGL 桥。
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_qomicex_platform_PlatformBridge_nativeSetupBridgeWindow(
    mut env: JNIEnv,
    _class: JClass,
    surface: JObject,
) -> jni::sys::jboolean {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        super::egl_bridge::setup_bridge_window(&mut env, &surface)
    }));
    match outcome {
        Ok(Ok(())) => 1,
        Ok(Err(error)) => {
            log::error!("[platform] nativeSetupBridgeWindow failed: {error}");
            0
        }
        Err(_) => {
            log::error!("[platform] nativeSetupBridgeWindow panicked");
            0
        }
    }
}

/// Kotlin `PlatformBridge.onSurfaceChanged(width, height)`：重建窗口表面。
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_qomicex_platform_PlatformBridge_nativeOnSurfaceChanged(
    mut _env: JNIEnv,
    _class: JClass,
    width: jint,
    height: jint,
) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        super::egl_bridge::surface_changed(width, height)
    }));
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(error)) => log::error!("[platform] nativeOnSurfaceChanged failed: {error}"),
        Err(_) => log::error!("[platform] nativeOnSurfaceChanged panicked"),
    }
}

/// Kotlin `PlatformBridge.onSurfaceDestroyed()`：解绑并释放窗口表面。
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_qomicex_platform_PlatformBridge_nativeOnSurfaceDestroyed(
    mut _env: JNIEnv,
    _class: JClass,
) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        super::egl_bridge::surface_destroyed()
    }));
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(error)) => log::error!("[platform] nativeOnSurfaceDestroyed failed: {error}"),
        Err(_) => log::error!("[platform] nativeOnSurfaceDestroyed panicked"),
    }
}

// ── 文件/目录选择 ─────────────────────────────────────

type PendingDialog = std::sync::mpsc::Sender<Result<Option<String>, String>>;

static DIALOGS: Mutex<Option<HashMap<i64, PendingDialog>>> = Mutex::new(None);
static NEXT_DIALOG_ID: AtomicI64 = AtomicI64::new(1);

/// 阻塞等待 Kotlin 侧的原生选择器结果。取消返回 `Ok(None)`，失败返回带原因的错误。
pub fn pick_dialog(options_json: &str) -> Result<Option<PathBuf>, PlatformError> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let request = NEXT_DIALOG_ID.fetch_add(1, Ordering::Relaxed);
    {
        let mut registry = DIALOGS
            .lock()
            .map_err(|_| PlatformError::Failed("dialog registry poisoned".to_string()))?;
        registry
            .get_or_insert_with(HashMap::new)
            .insert(request, sender);
    }

    let dispatched = with_env(|env| {
        let class = bridge_class(env)?;
        let payload = env
            .new_string(options_json)
            .map_err(|error| map_jni_error("dialog options", error))?;
        env.call_static_method(
            class,
            "pick",
            "(JLjava/lang/String;)V",
            &[JValue::Long(request), JValue::Object(&payload)],
        )
        .map_err(|error| map_jni_error("bridge pick", error))?;
        Ok(())
    });
    if let Err(error) = dispatched {
        take_pending(request);
        return Err(error);
    }

    match receiver.recv_timeout(std::time::Duration::from_secs(600)) {
        Ok(Ok(Some(path))) if !path.trim().is_empty() => Ok(Some(PathBuf::from(path))),
        Ok(Ok(_)) => Ok(None),
        Ok(Err(message)) => Err(PlatformError::Failed(message)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            take_pending(request);
            Err(PlatformError::Timeout)
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err(PlatformError::Failed("dialog result channel closed".into()))
        }
    }
}

fn take_pending(request: i64) -> Option<PendingDialog> {
    DIALOGS.lock().ok().and_then(|mut registry| {
        registry
            .as_mut()
            .and_then(|pending| pending.remove(&request))
    })
}

/// Kotlin 选择器回调：`{"path": "..."}` 成功、`{"error": "..."}` 失败、`{}` 取消。
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_qomicex_platform_PlatformBridge_nativeOnDialogResult(
    mut env: JNIEnv,
    _class: JClass,
    request: jlong,
    result: JString,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[derive(serde::Deserialize)]
        struct DialogResult {
            path: Option<String>,
            error: Option<String>,
        }

        let payload = match env.get_string(&result) {
            Ok(value) => String::from(value),
            Err(error) => {
                log::error!("[platform] dialog result decode failed: {error}");
                String::new()
            }
        };
        let parsed: DialogResult = match serde_json::from_str(&payload) {
            Ok(value) => value,
            Err(error) => {
                log::error!("[platform] dialog result json invalid: {error}");
                DialogResult {
                    path: None,
                    error: Some("invalid dialog result".to_string()),
                }
            }
        };
        let outcome = match (parsed.path, parsed.error) {
            (Some(path), _) => Ok(Some(path)),
            (None, Some(error)) => Err(error),
            (None, None) => Ok(None),
        };
        if let Some(sender) = take_pending(request) {
            let _ = sender.send(outcome);
        }
    }))
    .unwrap_or_else(|_| log::error!("[platform] nativeOnDialogResult panicked"));
}

/// `:game` 进程入口：Kotlin `GameService` 在后台线程调用，阻塞到 JVM 结束。
/// 日志通过 Kotlin `PlatformBridge.onJvmServiceLog` 转发给服务，再由 AIDL 回到主进程。
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_qomicex_platform_PlatformBridge_nativeRunJvm(
    mut env: JNIEnv,
    _class: JClass,
    plan: JString,
) -> jint {
    let sink: LogSink = Arc::new(|line: LogLine| {
        let stream = if matches!(line.stream, LogStream::Stdout) {
            0
        } else {
            1
        };
        let _ = with_env(|env| {
            let class = bridge_class(env)?;
            let text = env
                .new_string(&line.text)
                .map_err(|error| map_jni_error("service log", error))?;
            env.call_static_method(
                class,
                "onJvmServiceLog",
                "(ILjava/lang/String;)V",
                &[JValue::Int(stream), JValue::Object(&text)],
            )
            .map_err(|error| map_jni_error("onJvmServiceLog", error))?;
            Ok(())
        });
    });
    let run_sink = sink.clone();
    let panic_sink = sink.clone();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> jint {
        let payload = match env.get_string(&plan) {
            Ok(value) => String::from(value),
            Err(error) => {
                let text = format!("[platform] nativeRunJvm plan decode: {error}");
                log::error!("{text}");
                run_sink(LogLine {
                    stream: LogStream::Stderr,
                    text,
                });
                return -1;
            }
        };
        let plan: JvmLaunchPlan = match serde_json::from_str(&payload) {
            Ok(plan) => plan,
            Err(error) => {
                let text = format!("[platform] nativeRunJvm plan json: {error}");
                log::error!("{text}");
                run_sink(LogLine {
                    stream: LogStream::Stderr,
                    text,
                });
                return -1;
            }
        };
        let target = match &plan.target {
            crate::LaunchTarget::MainClass { main_class, .. } => main_class.clone(),
            crate::LaunchTarget::Jar { path, .. } => path.display().to_string(),
        };
        run_sink(LogLine {
            stream: LogStream::Stderr,
            text: format!(
                "[platform] nativeRunJvm java_home={} target={} jvm_args={} cwd={}",
                plan.java_home.display(),
                target,
                plan.jvm_args.len(),
                plan.cwd
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "<unset>".to_string())
            ),
        });
        crate::android::jvm_launch::run_blocking(plan, run_sink)
    }));
    match outcome {
        Ok(code) => code,
        Err(payload) => {
            let message = if let Some(text) = payload.downcast_ref::<&str>() {
                (*text).to_string()
            } else if let Some(text) = payload.downcast_ref::<String>() {
                text.clone()
            } else {
                "unknown panic".to_string()
            };
            log::error!("[platform] nativeRunJvm panicked: {message}");
            panic_sink(LogLine {
                stream: LogStream::Stderr,
                text: format!("[platform] nativeRunJvm panicked: {message}"),
            });
            -1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_exit_settles_state_registered_later() {
        let handle = i64::MIN + 7;
        early_exits().lock().unwrap().insert(handle, 7);
        let state = Arc::new(WaitState {
            exit: Mutex::new(None),
            ready: Condvar::new(),
            sink: Mutex::new(None),
        });
        register(handle, state.clone());
        let exit = state
            .exit
            .lock()
            .unwrap()
            .clone()
            .expect("early exit should be applied on register");
        assert_eq!(exit.code, 7);
        assert!(!exit.success);
        assert!(!handles().lock().unwrap().contains_key(&handle));
    }

    #[test]
    fn early_logs_are_flushed_on_register() {
        let handle = i64::MIN + 8;
        early_logs()
            .lock()
            .unwrap()
            .entry(handle)
            .or_default()
            .push(LogLine {
                stream: LogStream::Stderr,
                text: "[android-client] early".to_string(),
            });
        let received = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink_received = received.clone();
        let state = Arc::new(WaitState {
            exit: Mutex::new(None),
            ready: Condvar::new(),
            sink: Mutex::new(Some(Arc::new(move |line: LogLine| {
                sink_received.lock().unwrap().push(line.text);
            }))),
        });
        register(handle, state.clone());
        assert_eq!(
            received.lock().unwrap().as_slice(),
            ["[android-client] early"]
        );
        if let Ok(mut map) = handles().lock() {
            map.remove(&handle);
        }
    }
}
