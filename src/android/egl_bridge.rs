// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! EGL 桥：Surface 经 AIDL 交给 `:game` 进程，在进程内建 EGL 显示、
//! 上下文与窗口表面。只做窗口层；GLFW stub 与渲染器 `.so` 加载不在这里。
//!
//! 所有失败返回可读原因，由 JNI 入口落 `log::error`，不 panic。

use std::ffi::CStr;
use std::sync::{Mutex, MutexGuard, OnceLock};

use jni::JNIEnv;
use jni::objects::JObject;

type Pointer = *mut libc::c_void;
type EGLint = libc::c_int;
type EGLBoolean = libc::c_uint;
type EGLDisplay = Pointer;
type EGLConfig = Pointer;
type EGLContext = Pointer;
type EGLSurface = Pointer;
type ANativeWindow = libc::c_void;

const EGL_FALSE: EGLBoolean = 0;
const EGL_NO_POINTER: Pointer = std::ptr::null_mut();
const EGL_NONE: EGLint = 0x3038;
const EGL_SURFACE_TYPE: EGLint = 0x3033;
const EGL_WINDOW_BIT: EGLint = 0x0004;
const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
const EGL_OPENGL_ES2_BIT: EGLint = 0x0004;
const EGL_OPENGL_ES3_BIT: EGLint = 0x0040;
const EGL_CONTEXT_CLIENT_VERSION: EGLint = 0x3098;
const EGL_RED_SIZE: EGLint = 0x3024;
const EGL_GREEN_SIZE: EGLint = 0x3023;
const EGL_BLUE_SIZE: EGLint = 0x3022;
const EGL_ALPHA_SIZE: EGLint = 0x3021;
const EGL_DEPTH_SIZE: EGLint = 0x3025;
const EGL_STENCIL_SIZE: EGLint = 0x3026;

struct EglFunctions {
    get_display: unsafe extern "C" fn(Pointer) -> EGLDisplay,
    initialize: unsafe extern "C" fn(EGLDisplay, *mut EGLint, *mut EGLint) -> EGLBoolean,
    choose_config: unsafe extern "C" fn(
        EGLDisplay,
        *const EGLint,
        *mut EGLConfig,
        EGLint,
        *mut EGLint,
    ) -> EGLBoolean,
    create_context:
        unsafe extern "C" fn(EGLDisplay, EGLConfig, EGLContext, *const EGLint) -> EGLContext,
    create_window_surface:
        unsafe extern "C" fn(EGLDisplay, EGLConfig, Pointer, *const EGLint) -> EGLSurface,
    make_current:
        unsafe extern "C" fn(EGLDisplay, EGLSurface, EGLSurface, EGLContext) -> EGLBoolean,
    destroy_surface: unsafe extern "C" fn(EGLDisplay, EGLSurface) -> EGLBoolean,
    destroy_context: unsafe extern "C" fn(EGLDisplay, EGLContext) -> EGLBoolean,
    get_error: unsafe extern "C" fn() -> EGLint,
}

struct AndroidFunctions {
    from_surface:
        unsafe extern "C" fn(*mut jni::sys::JNIEnv, jni::sys::jobject) -> *mut ANativeWindow,
    release: unsafe extern "C" fn(*mut ANativeWindow),
    set_buffers_geometry: unsafe extern "C" fn(
        *mut ANativeWindow,
        libc::c_int,
        libc::c_int,
        libc::c_int,
    ) -> libc::c_int,
}

struct Libs {
    egl: EglFunctions,
    android: AndroidFunctions,
}

impl Libs {
    fn load() -> Result<Self, String> {
        // SAFETY: 只加载系统库；句柄不 dlclose，符号指针在进程内始终有效。
        unsafe {
            let egl = open(c"libEGL.so")?;
            let android = open(c"libandroid.so")?;
            Ok(Self {
                egl: EglFunctions {
                    get_display: symbol(egl, c"eglGetDisplay")?,
                    initialize: symbol(egl, c"eglInitialize")?,
                    choose_config: symbol(egl, c"eglChooseConfig")?,
                    create_context: symbol(egl, c"eglCreateContext")?,
                    create_window_surface: symbol(egl, c"eglCreateWindowSurface")?,
                    make_current: symbol(egl, c"eglMakeCurrent")?,
                    destroy_surface: symbol(egl, c"eglDestroySurface")?,
                    destroy_context: symbol(egl, c"eglDestroyContext")?,
                    get_error: symbol(egl, c"eglGetError")?,
                },
                android: AndroidFunctions {
                    from_surface: symbol(android, c"ANativeWindow_fromSurface")?,
                    release: symbol(android, c"ANativeWindow_release")?,
                    set_buffers_geometry: symbol(android, c"ANativeWindow_setBuffersGeometry")?,
                },
            })
        }
    }
}

fn open(name: &CStr) -> Result<Pointer, String> {
    // SAFETY: 系统库路径固定；句柄长期存活，调用方只取符号不卸载。
    unsafe {
        let handle = libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL);
        if handle.is_null() {
            Err(format!(
                "dlopen {}: {}",
                name.to_string_lossy(),
                last_dl_error()
            ))
        } else {
            Ok(handle)
        }
    }
}

unsafe fn symbol<T: Copy>(handle: Pointer, name: &CStr) -> Result<T, String> {
    // SAFETY: handle 来自 open，符号名来自静态 CStr；转成同尺寸函数指针。
    unsafe {
        let _ = libc::dlerror();
        let raw = libc::dlsym(handle, name.as_ptr());
        if raw.is_null() {
            return Err(format!(
                "dlsym {}: {}",
                name.to_string_lossy(),
                last_dl_error()
            ));
        }
        Ok(std::mem::transmute_copy(&raw))
    }
}

fn last_dl_error() -> String {
    // SAFETY: dlerror 返回线程内静态字符串或 null。
    unsafe {
        let error = libc::dlerror();
        if error.is_null() {
            "unknown dl error".to_string()
        } else {
            CStr::from_ptr(error).to_string_lossy().into_owned()
        }
    }
}

static LIBS: OnceLock<Result<Libs, String>> = OnceLock::new();

fn libs() -> Result<&'static Libs, String> {
    LIBS.get_or_init(Libs::load)
        .as_ref()
        .map_err(|error| error.clone())
}

struct Egl {
    display: EGLDisplay,
    config: EGLConfig,
    context: EGLContext,
    surface: EGLSurface,
    window: *mut ANativeWindow,
}

// SAFETY: 句柄只在 `STATE` 的锁内访问；AIDL 回调串行。
unsafe impl Send for Egl {}

static STATE: OnceLock<Mutex<Option<Egl>>> = OnceLock::new();

fn state() -> MutexGuard<'static, Option<Egl>> {
    STATE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
}

fn es3_requested() -> bool {
    std::env::var("LIBGL_ES")
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .is_some_and(|value| value >= 3)
}

fn error(libs: &Libs) -> String {
    // SAFETY: 只读当前线程的 EGL 错误码。
    let code = unsafe { (libs.egl.get_error)() };
    let name = match code {
        0x3000 => "EGL_SUCCESS",
        0x3001 => "EGL_NOT_INITIALIZED",
        0x3002 => "EGL_BAD_ACCESS",
        0x3003 => "EGL_BAD_ALLOC",
        0x3004 => "EGL_BAD_ATTRIBUTE",
        0x3005 => "EGL_BAD_CONFIG",
        0x3006 => "EGL_BAD_CONTEXT",
        0x3007 => "EGL_BAD_CURRENT_SURFACE",
        0x3008 => "EGL_BAD_DISPLAY",
        0x3009 => "EGL_BAD_MATCH",
        0x300A => "EGL_BAD_NATIVE_PIXMAP",
        0x300B => "EGL_BAD_NATIVE_WINDOW",
        0x300C => "EGL_BAD_PARAMETER",
        0x300D => "EGL_BAD_SURFACE",
        _ => "EGL_UNKNOWN",
    };
    format!("{name} (0x{code:04X})")
}

/// Kotlin `PlatformBridge.setupBridgeWindow(surface)` 的实现。
/// 已初始化时幂等；换新 Surface 前必须先 `surface_destroyed`。
pub(crate) fn setup_bridge_window(env: &mut JNIEnv, surface: &JObject<'_>) -> Result<(), String> {
    let libs = libs()?;
    let mut guard = state();
    if guard.is_some() {
        log::warn!("[platform] EGL 桥已初始化，忽略重复 setupBridgeWindow");
        return Ok(());
    }
    // SAFETY: env/surface 由 JNI 入口提供且调用期间有效；窗口引用由本模块 release。
    let window = unsafe { (libs.android.from_surface)(env.get_raw(), surface.as_raw()) };
    if window.is_null() {
        return Err("ANativeWindow_fromSurface 返回空指针：Surface 无效或已释放".to_string());
    }
    match initialize(libs, window) {
        Ok(egl) => {
            *guard = Some(egl);
            Ok(())
        }
        Err(error) => {
            // SAFETY: window 由 from_surface 获取，失败路径必须释放。
            unsafe { (libs.android.release)(window) };
            Err(error)
        }
    }
}

fn initialize(libs: &Libs, window: *mut ANativeWindow) -> Result<Egl, String> {
    let es3 = es3_requested();
    // SAFETY: 所有 EGL 调用都用本函数刚创建的对象；失败分支释放已创建对象。
    unsafe {
        let display = (libs.egl.get_display)(std::ptr::null_mut());
        if display.is_null() {
            return Err("eglGetDisplay(EGL_DEFAULT_DISPLAY) 返回空".to_string());
        }
        let (mut major, mut minor) = (0, 0);
        if (libs.egl.initialize)(display, &mut major, &mut minor) == EGL_FALSE {
            return Err(format!("eglInitialize 失败：{}", error(libs)));
        }
        log::info!(
            "[platform] EGL {major}.{minor} 初始化完成（{}）",
            if es3 { "ES3" } else { "ES2" }
        );

        let renderable = if es3 {
            EGL_OPENGL_ES3_BIT
        } else {
            EGL_OPENGL_ES2_BIT
        };
        let config_attribs = [
            EGL_SURFACE_TYPE,
            EGL_WINDOW_BIT,
            EGL_RENDERABLE_TYPE,
            renderable,
            EGL_RED_SIZE,
            8,
            EGL_GREEN_SIZE,
            8,
            EGL_BLUE_SIZE,
            8,
            EGL_ALPHA_SIZE,
            8,
            EGL_DEPTH_SIZE,
            24,
            EGL_STENCIL_SIZE,
            8,
            EGL_NONE,
        ];
        let mut config: EGLConfig = EGL_NO_POINTER;
        let mut count: EGLint = 0;
        let chosen =
            (libs.egl.choose_config)(display, config_attribs.as_ptr(), &mut config, 1, &mut count);
        if chosen == EGL_FALSE || count < 1 {
            return Err(format!(
                "eglChooseConfig 无匹配配置（LIBGL_ES 要求 ES{}）：{}",
                if es3 { 3 } else { 2 },
                error(libs)
            ));
        }

        let version: EGLint = if es3 { 3 } else { 2 };
        let context_attribs = [EGL_CONTEXT_CLIENT_VERSION, version, EGL_NONE];
        let context =
            (libs.egl.create_context)(display, config, EGL_NO_POINTER, context_attribs.as_ptr());
        if context.is_null() {
            return Err(format!("eglCreateContext 失败：{}", error(libs)));
        }

        let surface = (libs.egl.create_window_surface)(display, config, window, std::ptr::null());
        if surface.is_null() {
            (libs.egl.destroy_context)(display, context);
            return Err(format!("eglCreateWindowSurface 失败：{}", error(libs)));
        }

        if (libs.egl.make_current)(display, surface, surface, context) == EGL_FALSE {
            (libs.egl.destroy_surface)(display, surface);
            (libs.egl.destroy_context)(display, context);
            return Err(format!("eglMakeCurrent 失败：{}", error(libs)));
        }

        Ok(Egl {
            display,
            config,
            context,
            surface,
            window,
        })
    }
}

/// Kotlin `PlatformBridge.onSurfaceChanged(width, height)`：更新窗口尺寸并重建窗口表面。
pub(crate) fn surface_changed(width: i32, height: i32) -> Result<(), String> {
    if width <= 0 || height <= 0 {
        return Err(format!("Surface 尺寸无效：{width}x{height}"));
    }
    let libs = libs()?;
    let mut guard = state();
    let Some(mut egl) = guard.take() else {
        log::warn!("[platform] onSurfaceChanged {width}x{height} 早于 EGL 桥初始化，忽略");
        return Ok(());
    };
    let rebuilt = rebuild_surface(libs, &mut egl, width, height);
    if rebuilt.is_ok() {
        *guard = Some(egl);
    } else {
        // 旧表面已销毁，保持半初始化状态只会悬垂：整体释放，等下一次 surfaceCreated。
        teardown(libs, &egl);
    }
    rebuilt
}

fn rebuild_surface(libs: &Libs, egl: &mut Egl, width: i32, height: i32) -> Result<(), String> {
    // SAFETY: 句柄来自 initialize；重建在同一把锁内，期间没有其它 EGL 调用。
    unsafe {
        let status = (libs.android.set_buffers_geometry)(egl.window, width, height, 0);
        if status != 0 {
            log::warn!(
                "[platform] ANativeWindow_setBuffersGeometry({width}x{height}) 返回 {status}"
            );
        }
        (libs.egl.make_current)(egl.display, EGL_NO_POINTER, EGL_NO_POINTER, EGL_NO_POINTER);
        (libs.egl.destroy_surface)(egl.display, egl.surface);
        egl.surface = EGL_NO_POINTER;

        let surface =
            (libs.egl.create_window_surface)(egl.display, egl.config, egl.window, std::ptr::null());
        if surface.is_null() {
            return Err(format!(
                "Surface 重建失败 eglCreateWindowSurface：{}",
                error(libs)
            ));
        }
        if (libs.egl.make_current)(egl.display, surface, surface, egl.context) == EGL_FALSE {
            (libs.egl.destroy_surface)(egl.display, surface);
            return Err(format!(
                "Surface 重建后 eglMakeCurrent 失败：{}",
                error(libs)
            ));
        }
        egl.surface = surface;
        log::info!("[platform] EGL 表面重建为 {width}x{height}");
        Ok(())
    }
}

fn teardown(libs: &Libs, egl: &Egl) {
    // SAFETY: 状态已从 `STATE` 取出，只在这里释放一次；先解绑再销毁。
    unsafe {
        (libs.egl.make_current)(egl.display, EGL_NO_POINTER, EGL_NO_POINTER, EGL_NO_POINTER);
        if !egl.surface.is_null() {
            (libs.egl.destroy_surface)(egl.display, egl.surface);
        }
        (libs.egl.destroy_context)(egl.display, egl.context);
        (libs.android.release)(egl.window);
    }
}

/// Kotlin `PlatformBridge.onSurfaceDestroyed()`：解绑并释放窗口表面。
pub(crate) fn surface_destroyed() -> Result<(), String> {
    let libs = libs()?;
    let mut guard = state();
    match guard.take() {
        Some(egl) => {
            teardown(libs, &egl);
            log::info!("[platform] EGL 表面与上下文已释放");
        }
        None => log::info!("[platform] onSurfaceDestroyed 时 EGL 桥未初始化，忽略"),
    }
    Ok(())
}
