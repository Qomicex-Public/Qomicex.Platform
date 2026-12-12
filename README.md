# Qomicex.Platform

Qomicex 的平台抽象层：把文件系统、JVM 启动、Java 发现、网络能力从
`qomicex-core-rust` / `qomicex-connector-rust` / `qomicex-downloader-rust`
中抽出来，桌面与 Android 共用同一套 trait。

- 契约：[docs/ADR-001-platform-abstraction.md](docs/ADR-001-platform-abstraction.md)
- 迁移进度与 TODO：[docs/TODO-platform-migration.md](docs/TODO-platform-migration.md)
- 桌面实现：`src/desktop/`
- Android 骨架：`src/android/`（Phase 4 接入 JNI/Kotlin）

## 状态

v0 骨架：trait、错误类型、桌面实现、Android 占位。业务模块尚未依赖本 crate。

## 开发

```bash
cargo test
cargo fmt --check
cargo clippy --all-targets
```
