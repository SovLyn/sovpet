# 开发与分发检查

## 当前工程

Windows 原型已在 `x86_64-pc-windows-msvc`、Rust / Cargo 1.95.0 下构建。
使用 Rust 2024 edition、Visual Studio C++ 构建工具和 Windows SDK；运行需要支持 DirectX 11 的交互式桌面。
检查还需 rustfmt 和 Clippy。GPUI 0.2.2 在 Release 构建时需要 SDK 的 `fxc.exe` 编译着色器。
若工具不在 PATH 且 SDK 版本不是 GPUI 默认查找的 10.0.26100.0，可在当前 PowerShell 会话指定实际文件路径，例如：

```powershell
$env:GPUI_FXC_PATH = "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.0.22000.0\x64\fxc.exe"
cargo run --release --locked
```

固定 `gpui = 0.2.2`：0.3.0 的 `gpui-macros` 调用 `trim_prefix`，在本机 Rust 1.95 上报 E0658。
不要为此修改全局工具链或注册表缓存。升级 GPUI 时需重新验证窗口行为和构建要求。

```sh
cargo run --locked
cargo fmt --all -- --check
cargo check --locked
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
```

`cargo run` 会启动常驻窗口，需要交互式桌面；`cargo run --release --locked` 不附带调试控制台。
非 Windows 构建仅报告平台不支持，不验证桌宠逻辑。

## Windows 桌面冒烟测试

在已解锁、Explorer 托盘可用的桌面执行。测试会短暂打开真实置顶窗口，普通 `cargo test` 默认跳过。

```sh
cargo test --locked --test windows_smoke -- --ignored
cargo test --locked --bin sovpet platform::session -- --ignored
cargo test --release --locked --test windows_smoke -- --ignored
```

测试依次启动内置芽芽和 `--skin assets/snowcap` 的团雪，按子进程 ID 查找窗口，检查 DPI 对应的尺寸、窗口样式、前台状态、中心／四角命中。
另检查原画坐标 `(340, 158)`（猫尾）和 `(295, 96)`（企鹅帽），两套皮肤在这两个点的命中结果应刚好相反。换示例图时同步核实测试取点。
只向本次启动的窗口投递鼠标消息和托盘回调，验证拖动、右键隐藏、原位恢复与 `WM_CLOSE` 退出；
不移动真实鼠标、不截屏。其他置顶窗口遮住小猫时可能影响命中测试。升级 GPUI 或 `tray-icon` 时需复核窗口类名与回调消息号。

`cargo test --locked` 还会在临时目录交替替换两套待机图、重新加载并删除文件；这只验证加载器读到新文件且目录可清理，不代表测过长时间 GPU 资源回收。

会话测试在未显示的测试窗口上查询本次会话的初始状态，向它发送锁屏与解锁消息，核实事件传递与销毁清理。它不会真的锁定桌面。

仍需人工验证：

1. 在浅色和深色背景上确认轮廓无黑底、边框和异常裁切。轻点应只短暂眯眼，拖动松开不应触发表情。
2. 在编辑器中输入时试点透明处和拖动角色，检查焦点、任务栏、Alt-Tab；从实际托盘菜单退出。
3. 在缩放比例不同的显示器间快速拖动，核对抓取点与透明区域；拔掉副屏后检查可见位置、隐藏状态和恢复入口。
4. 分别在角色可见和隐藏时手动锁屏再解锁，检查没有续播旧表情、隐藏窗口未自动出现，并复测资源占用。

## 代码约定

- 先保持单 crate；新增模块必须有当前使用者，不建立假想的插件或多后端框架。
- UI、网络、存储各自承担实际复杂性，不让绘制函数执行网络或磁盘操作。
- 系统专用类型集中管理，不向人格、记忆或模型协议扩散。
- 使用 rustfmt 默认格式；提交前运行 Clippy 并解释无法消除的警告。
- 新增行为同时增加合适的测试；真实窗口行为另做人工验证。
- 新增或变更功能时，在同一提交中同步更新[角色资产表](../assets/README.md)。即使无需新图，也要说明复用或程序生成方式；已经接入的功能不要留在计划区。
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

`Cargo.toml` 使用显式 `include` 白名单：Rust 源文件、指定测试、内置图片、公开文档和 LICENSE。
不要将其随意扩大为整个工作目录或所有 Markdown 文件。
本项目暂不发布到 crates.io，`publish = false` 是有意设置。

本地检查打包范围，不会上传文件：

```sh
cargo package --list --allow-dirty --locked
```

`--allow-dirty` 只用于在有未提交改动时检查本地包内容，不代表可以忽略发布前的 Git 状态。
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
区分进程工作集、私有提交量与 GPU 专用／共享内存；不能用 Debug 构建或单次瞬时读数声称最终预算达标。

### M1 本机基线（`7bef469`）

Windows 11 x64，单屏 144 DPI（150%），Release，GPUI 0.2.2。两张 384 × 384 PNG，窗口为 192 × 192 逻辑像素、288 × 288 物理像素。
预热后在同一进程依次采样。点击只切换两张静帧，没有常驻动画循环；拖动以约 30 次/秒投递窗口消息，并核实窗口位置跨度为 180 像素。

| 状态 | 时长 | 累计进程 CPU 时间 | 工作集 / 私有提交量（MiB） | GPU 专用 / 共享（MiB） |
| --- | ---: | ---: | ---: | ---: |
| 静止 | 10.03 s | 109 ms | 54.84 / 48.05 | 4.56 / 7.96 |
| 轻点 9 次 | 11.17 s | 141 ms | 55.69 / 48.51 | 4.56 / 9.46 |
| 拖动 | 10.01 s | 438 ms | 55.67 / 48.48 | 4.56 / 9.46 |
| 隐藏 | 10.02 s | 31 ms | 55.68 / 48.48 | 4.56 / 9.46 |

CPU 取 `GetProcessTimes` 内核与用户时间差，不是整机百分比；内存为每段末尾 `K32GetProcessMemoryInfo` 快照。
GPU 取该进程的 Windows 性能计数器，每段采样 5 次，整数引擎利用率均显示 0%，不代表没有 GPU 工作。
隐藏后仍保留纹理与窗口资源。以上只供后续同环境对比，不是性能承诺，未覆盖长期运行、连续动画或锁屏恢复。
