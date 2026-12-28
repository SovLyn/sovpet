# 开发与分发检查

## 当前工程

仓库使用 Rust 2024 edition，目前只有无第三方依赖的二进制入口。
安装 Rust 工具链、Cargo、rustfmt 和 Clippy 即可执行当前检查。
Windows 上编译还需要所选工具链对应的 linker；通常使用 MSVC 构建工具。
GPUI 尚未接入，其 SDK、图形后端和 Rust 版本要求在原型阶段单独验证。
当前不承诺一个覆盖未来依赖的 MSRV，也不自动更新开发者的工具链。

```sh
cargo run --locked
cargo fmt --all -- --check
cargo check --locked
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
```

当前 `cargo run` 只输出项目状态后退出。
当前没有功能测试；`cargo test` 成功仅证明测试构建路径未失败。

## 代码约定

- 先保持单 crate；新增模块必须有当前使用者，不建立假想的插件或多后端框架。
- UI、网络、存储各自承担实际复杂性，不让绘制函数执行网络或磁盘操作。
- 系统专用类型集中管理，不向人格、记忆或模型协议扩散。
- 使用 rustfmt 默认格式；提交前运行 Clippy 并解释无法消除的警告。
- 新增行为同时增加合适的测试；真实窗口行为另做人工验证。
- 固定可构建的依赖版本，提交应用的 `Cargo.lock`；Git 依赖固定 commit。
- 不为初始骨架一次性加入尚无调用方的大量依赖。

## Git 中什么可以公开

可公开内容是源代码、产品／架构文档、许可证及明确获准分发的资源。
本地协作说明、代理会话、机器配置、凭据、聊天、记忆库、日志、截图和待审核素材不进入版本控制。

`.gitignore` 保护未跟踪文件，但不会使已经跟踪的文件自动变私密，也不能阻止强制添加。
不要为了让提交通过而强制加入被忽略的文件。若发现已有敏感内容被跟踪，先停止分发并单独处理；不要擅自重写历史。

查看已跟踪及可加入版本控制的文件：

```sh
git status --short
git ls-files --cached --others --exclude-standard
```

密钥不能写入普通配置示例。确需示例时只能使用明确的占位值。

## Cargo 分发是独立的一道检查

`Cargo.toml` 使用显式 `include` 白名单：仅 Rust 源文件、指定公开文档和 LICENSE。
不要将其随意扩大为整个工作目录或所有 Markdown 文件。
本项目暂不发布到 crates.io，`publish = false` 是有意设置。

本地检查打包范围，不会上传文件：

```sh
cargo package --list --allow-dirty --locked
```

`--allow-dirty` 只用于在未提交的骨架上检查本地包内容，不代表可以忽略发布前的 Git 状态。
后续若执行 `cargo package`，还应检查生成归档的实际内容；Cargo 可能生成自身需要的清单元数据。
不要直接把整个工作目录压缩分发。Git 导出、Cargo 包、可执行程序安装包的文件范围不同，需要分别检查。
忽略规则和白名单也不能发现写在源代码里的密钥；内容审核仍然必要。

## 许可证维护

- 当前为 MIT + No Capture（MITNC-1.1），不是标准 MIT 或 Non-Commercial。
- 原文固定来源：[the-shop/mitnc 的 v1.1 LICENSE](https://github.com/the-shop/mitnc/blob/v1.1/LICENSE)。
- 采用时只把版权行替换为 `Copyright (c) 2026 SovLyn`，不自行改写其条款。
- Cargo 使用 `license-file = "LICENSE"`，不同时填写 `license = "MIT"`。
- 新源文件沿用入口文件的许可证标识和权利保留注释。
- 第三方代码和素材不得删除其许可证与署名；使用前检查兼容性。
- 不擅自升级许可证版本、重新授权贡献或发布制品。

## 性能证据

原型阶段分别记录静止、动画、拖动、隐藏、锁屏恢复后的 CPU、进程内存和 GPU 状态。
记录硬件、Windows 版本、构建模式、模型图片尺寸、窗口大小、帧率和采样时长。
区分 CPU 工作集、私有内存与 GPU 专用／共享内存；不能用 Debug 构建或单次瞬时读数声称最终预算达标。
