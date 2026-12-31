# 第三方声明

本仓库使用 egui 与 Rust 生态中的开源组件。Better-CUI 的 [GPL-3.0-only](LICENSE) 声明适用于项目自有代码。以下随仓库提供的第三方源码保留各自的上游标注和许可证。

| 目录 | 来源与用途 | 许可及修改说明 |
| --- | --- | --- |
| [vendor/hdrshot-egui-backend](vendor/hdrshot-egui-backend) | [hdrshot-egui-backend 0.3.0](https://crates.io/crates/hdrshot-egui-backend/0.3.0)，包含来自 [egui_software_backend](https://github.com/DGriffin91/egui_software_backend) 的 CPU 光栅器。当前项目使用本地修改版。 | [MIT](vendor/hdrshot-egui-backend/LICENSE-MIT) 或 [Apache-2.0](vendor/hdrshot-egui-backend/LICENSE-APACHE)，详见[来源和改动](vendor/hdrshot-egui-backend/README.md)。 |
| [vendor/epaint](vendor/epaint) | [epaint 0.38.1](https://crates.io/crates/epaint/0.38.1) 的文字整形实验副本，默认构建不引用此副本。 | 保留上游双许可标注，本仓库按 [MIT](vendor/epaint/LICENSE-MIT) 随附。参见[实验说明](vendor/epaint/BETTER-CUI.md)。 |

## 依赖与可选工具

- Rust 依赖及其版本见 [Cargo.toml](Cargo.toml) 和 [Cargo.lock](Cargo.lock)。可以在项目根目录使用 `cargo metadata --locked --format-version 1` 查看解析出的包和许可字段。
- 项目通过 HTTP(S) 和 WebSocket 与 [ComfyUI](https://github.com/Comfy-Org/ComfyUI) 通信。加密连接由 [native-tls](https://github.com/rust-native-tls/rust-native-tls) 调用平台 TLS 实现，Windows 使用系统 Schannel，在 Linux 上构建需要 OpenSSL 开发包。前端兼容性实验参考 [ComfyUI_frontend](https://github.com/Comfy-Org/ComfyUI_frontend) 的控件、中文名称、工作流和接口行为。项目与上游独立维护。
- [兼容性脚本](scripts/compat)用于搭建独立对照环境。部分脚本会按指定版本下载第三方仓库或读取节点声明，相关来源在脚本和[测试说明](docs/compatibility.md)中列出。请遵循各上游项目的许可。
- 模型权重、外部服务、系统字体和 FFmpeg 可执行文件由使用者自行提供。仓库没有附带这些文件。
