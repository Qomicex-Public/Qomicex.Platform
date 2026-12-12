// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! 桌面 JVM 启动：子进程 + stdout/stderr 按行读取。

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use crate::{
    JvmHandle, JvmHost, JvmLaunchPlan, LaunchTarget, LogLine, LogStream, PlatformError, ProcessExit,
};

pub struct DesktopJvmHost;

impl JvmHost for DesktopJvmHost {
    fn supported(&self) -> bool {
        true
    }

    fn launch(
        &self,
        plan: JvmLaunchPlan,
        log_sink: Arc<dyn Fn(LogLine) + Send + Sync>,
    ) -> Result<Box<dyn JvmHandle>, PlatformError> {
        let java = java_binary(&plan.java_home);
        let mut command = Command::new(&java);
        command.args(launch_args(&plan));
        if let Some(cwd) = &plan.cwd {
            command.current_dir(cwd);
        }
        for (key, value) in &plan.env {
            command.env(key, value);
        }
        command.stdout(Stdio::piped()).stderr(Stdio::piped());

        let mut child = command.spawn().map_err(|error| {
            PlatformError::Failed(format!("无法启动 JVM ({}): {error}", java.display()))
        })?;
        let pid = child.id();

        if let Some(stdout) = child.stdout.take() {
            spawn_reader(stdout, LogStream::Stdout, log_sink.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_reader(stderr, LogStream::Stderr, log_sink);
        }

        let child = Arc::new(Mutex::new(Some(child)));
        let state = Arc::new(ExitState::default());
        spawn_waiter(child.clone(), state.clone());

        Ok(Box::new(DesktopJvmHandle {
            pid: Some(pid),
            child,
            state,
        }))
    }
}

/// `java_home` 为空时交给 PATH。
pub(crate) fn java_binary(java_home: &Path) -> PathBuf {
    if java_home.as_os_str().is_empty() {
        return PathBuf::from("java");
    }
    #[cfg(windows)]
    {
        java_home.join("bin").join("java.exe")
    }
    #[cfg(not(windows))]
    {
        java_home.join("bin").join("java")
    }
}

/// JVM 参数 + 目标 + 程序参数。
pub(crate) fn launch_args(plan: &JvmLaunchPlan) -> Vec<String> {
    let mut args = plan.jvm_args.clone();
    match &plan.target {
        LaunchTarget::MainClass {
            main_class,
            classpath,
            program_args,
        } => {
            if !classpath.is_empty() {
                args.push("-cp".to_string());
                args.push(join_classpath(classpath));
            }
            args.push(main_class.clone());
            args.extend(program_args.iter().cloned());
        }
        LaunchTarget::Jar {
            path,
            classpath,
            program_args,
        } => {
            if !classpath.is_empty() {
                args.push("-cp".to_string());
                args.push(join_classpath(classpath));
            }
            args.push("-jar".to_string());
            args.push(path.to_string_lossy().into_owned());
            args.extend(program_args.iter().cloned());
        }
    }
    args
}

fn join_classpath(classpath: &[PathBuf]) -> String {
    if let Ok(joined) = std::env::join_paths(classpath) {
        return joined.to_string_lossy().into_owned();
    }
    let separator = if cfg!(windows) { ";" } else { ":" };
    classpath
        .iter()
        .map(|path| path.to_string_lossy())
        .collect::<Vec<_>>()
        .join(separator)
}

fn spawn_reader<R>(reader: R, stream: LogStream, sink: Arc<dyn Fn(LogLine) + Send + Sync>)
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let lines = BufReader::new(reader).lines();
        for line in lines.map_while(Result::ok) {
            sink(LogLine { stream, text: line });
        }
    });
}

#[derive(Default)]
struct ExitState {
    exit: Mutex<Option<ProcessExit>>,
    ready: Condvar,
}

struct DesktopJvmHandle {
    pid: Option<u32>,
    child: Arc<Mutex<Option<Child>>>,
    state: Arc<ExitState>,
}

impl JvmHandle for DesktopJvmHandle {
    fn pid(&self) -> Option<u32> {
        self.pid
    }

    fn wait(&self) -> Result<ProcessExit, PlatformError> {
        let mut guard = self.state.exit.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(exit) = guard.as_ref() {
                return Ok(exit.clone());
            }
            guard = self
                .state
                .ready
                .wait(guard)
                .unwrap_or_else(|p| p.into_inner());
        }
    }

    fn request_stop(&self) {
        if let Ok(mut guard) = self.child.lock()
            && let Some(child) = guard.as_mut()
        {
            let _ = child.kill();
        }
    }
}

fn spawn_waiter(child: Arc<Mutex<Option<Child>>>, state: Arc<ExitState>) {
    thread::spawn(move || {
        loop {
            {
                let mut guard = child.lock().unwrap_or_else(|p| p.into_inner());
                let Some(process) = guard.as_mut() else {
                    return;
                };
                match process.try_wait() {
                    Ok(Some(status)) => {
                        publish(
                            &state,
                            ProcessExit {
                                code: status.code().unwrap_or(-1),
                                success: status.success(),
                            },
                        );
                        *guard = None;
                        return;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        publish(
                            &state,
                            ProcessExit {
                                code: -1,
                                success: false,
                            },
                        );
                        *guard = None;
                        return;
                    }
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
    });
}

fn publish(state: &ExitState, exit: ProcessExit) {
    let mut guard = state.exit.lock().unwrap_or_else(|p| p.into_inner());
    *guard = Some(exit);
    state.ready.notify_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(target: LaunchTarget) -> JvmLaunchPlan {
        JvmLaunchPlan {
            java_home: PathBuf::from("/jre"),
            target,
            jvm_args: vec!["-Xmx1G".to_string()],
            env: Vec::new(),
            cwd: None,
            renderer_library: None,
        }
    }

    #[test]
    fn jar_without_classpath_uses_dash_jar() {
        let args = launch_args(&plan(LaunchTarget::Jar {
            path: PathBuf::from("/installer.jar"),
            classpath: Vec::new(),
            program_args: vec!["--installClient".to_string()],
        }));
        assert_eq!(
            args,
            vec!["-Xmx1G", "-jar", "/installer.jar", "--installClient"]
        );
    }

    #[test]
    fn jar_with_classpath_prepends_cp() {
        let args = launch_args(&plan(LaunchTarget::Jar {
            path: PathBuf::from("/installer.jar"),
            classpath: vec![PathBuf::from("/lib/a.jar")],
            program_args: Vec::new(),
        }));
        assert_eq!(args[0], "-Xmx1G");
        assert_eq!(args[1], "-cp");
        assert!(args[2].contains("a.jar"));
        assert_eq!(args[3], "-jar");
        assert_eq!(args[4], "/installer.jar");
    }

    #[test]
    fn main_class_appends_program_args() {
        let args = launch_args(&plan(LaunchTarget::MainClass {
            main_class: "net.minecraft.client.main.Main".to_string(),
            classpath: vec![PathBuf::from("/lib/a.jar")],
            program_args: vec!["--username".to_string(), "dev".to_string()],
        }));
        assert!(args.contains(&"net.minecraft.client.main.Main".to_string()));
        assert_eq!(args.last().unwrap(), "dev");
    }

    #[test]
    fn empty_java_home_falls_back_to_path() {
        assert_eq!(java_binary(Path::new("")), PathBuf::from("java"));
    }
}
