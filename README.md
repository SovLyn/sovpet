# Sovpet

一个以 Rust 为主体、优先控制常驻资源占用的 AI 桌宠玩具项目。

目标是一个有性格、能记住少量偏好、知道何时保持安静的桌面角色，而不是自动执行任务的 Agent。

> **Windows 桌宠，默认离线。** 可换肤、拖动、隐藏，支持眨眼、轻摆和锁屏暂停。偶尔会主动搭句话。主动搭话和本地固定回复都无需密钥；也可[启用 DeepSeek 单轮文字聊天](#启用-deepseek)。
> 当前不截图、不读其他应用通知、不在本机保存聊天或长期记忆。[单屏交互](docs/development.md#m31-本地文字交互验收)和[官方接口基础联调](docs/development.md#m32-单模型验证)已通过。

## 当前如何运行

在 Windows x64 上安装 Rust MSVC 工具链、Visual Studio C++ 构建工具和 Windows SDK（含 `fxc.exe`）。
本机验证过的工具链与构建说明见 [开发文档](docs/development.md)。

```sh
cargo run --locked
```

没有安装本机默认皮肤时，内置小猫「芽芽」出现在工作区右下角，待机时轻轻起伏、左右摇摆，偶尔眨眼。透明空白处可以点击下方窗口。隐藏或锁屏时暂停表情计时。显示器断开时，桌宠会尝试自动回到可用工作区；已隐藏的角色仍留在托盘。

| 操作 | 效果 |
| --- | --- |
| 左键轻点角色 | 若有 `happy` 图，显示约 0.9 秒后恢复；否则保持待机 |
| Shift＋左键轻点角色 | 打开「聊一聊」；按住左键移动超过拖动阈值仍只是拖动 |
| 按住左键拖动 | 可跨屏移动，松手时整个窗口收进落点所在的工作区。芽芽被提起时睁大眼，松开时眨眼 |
| 右键单击角色 | 隐藏到托盘 |
| 左键单击托盘图标 | 显示 / 隐藏。恢复时尽量保留原位置；若原屏已断开，则移入最近工作区并按该屏缩放恢复尺寸 |
| 右键单击托盘图标 | 打开菜单，可选「聊一聊」「显示 / 隐藏」「勿扰（暂停主动搭话）」或「退出 Sovpet」；「聊一聊」会先恢复已隐藏的角色 |

聊天打开时只显示半透明输入栏。按 Enter 发送，Ctrl＋Enter 换行，Esc 退出并丢弃草稿。最多输入 2,000 字符，输入栏最多三行。发送后，原窗口只显示回复正文，长回复最多显示五行，超出可滚动。按 Esc 或切到别的窗口就收起回复，不拦截其他应用里的 Esc。隐藏或锁屏也会关闭聊天窗口。若 Windows 没有把焦点切到输入栏，可点一下它。
若找不到托盘图标，展开 Windows 通知区域的隐藏图标列表。

**它什么时候会搭话？** 角色可见且电脑已解锁时，随机等 45–90 分钟，桌宠会从本地短句里挑一句，比如「我申请休息。顺便也替你申请了。」气泡不抢焦点，6 秒后收起。即使启用 DeepSeek，主动搭话也不会发请求或计费。

- 手动聊天优先，收起聊天后重新计时。到点时若你在拖动角色，或前台应用全屏，就跳过这次，不补发。
- 隐藏、锁屏或勾选托盘「勿扰」会收起搭话气泡并停止计时，恢复后重新计时。勿扰不影响手动聊天，只在本次运行有效。

**想换形象？** 先退出桌宠，试试仓库里的企鹅「团雪」。这套皮肤只有待机图，轻点时不会切到芽芽的笑脸。

```sh
cargo run --locked -- --skin assets/snowcap
```

制作自己的皮肤时，按[角色资产表](assets/README.md)准备一张 384 × 384 的透明待机 PNG 和 [skin.toml](docs/skins.md)，开心图、拖动图和两张眨眼图可选。呼吸和摇摆只需在 `[animations]` 下设置 `breathe = true`。
直接运行 `sovpet.exe --skin "D:\My Pets\my-pet"` 即可临时换肤。要在本机默认使用某套皮肤，把完整皮肤包放在 `sovpet.exe` 同级的 `default-skin/`，使清单位于 `default-skin/skin.toml`。未放清单时默认显示内置芽芽；`sovpet.exe --builtin` 可随时跳过本机皮肤。无需重新编译，详见[本机默认皮肤](docs/skins.md#本机默认皮肤)。

### 启用 DeepSeek

不配置时保留本地固定回复。启用后，每次发送都会把内置引导提示词和本次输入发给 DeepSeek 官方 API，**可能产生费用**。提示词引导桌宠用一两句纯文本接话，像熟人一样偶尔吐槽，遇到难过的事先听、不挖苦人。暂不可自定义。不附带历史记录、截图或皮肤信息。

1. 打开 Windows「控制面板 → 凭据管理器 → Windows 凭据 → 添加普通凭据」。地址填 `Sovpet/DeepSeek`，用户名可填 `Sovpet`，密码填自己的 API Key（不加 `Bearer ` 前缀）。不要把密钥发到聊天里或写进 TOML。
2. 在资源管理器打开 `%LOCALAPPDATA%`，创建 `Sovpet` 文件夹和 UTF-8 文件 `config.toml`，内容只有一行：

   ```toml
   deepseek_enabled = true
   ```

3. 从托盘退出并重启 Sovpet。看到「发送给 DeepSeek…」后，按 Enter 发送一条不敏感的短消息。等待时只显示「…」。Esc、切窗、隐藏、锁屏或重开聊天会取消等待，不自动重试；已发送的请求仍可能计费。

**发送失败后怎么恢复？** 网络中断或超时，等网络恢复后再发；提示凭据、密钥或权限问题，先核对 Windows 普通凭据和接口权限；遇到限流，稍后再发。重新打开「聊一聊」并手动输入新消息即可，桌宠不会补发上一条。只修改凭据不必重启。

要关闭云端，将开关改成 `false` 或移除配置文件，然后重启。要移除密钥，另在凭据管理器删除上述普通凭据。详见[请求内容、费用和隐私边界](docs/privacy.md#m3-文字交流与配置)。

### 基础检查

```sh
cargo fmt --all -- --check
cargo check --locked
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
```

交互式 Windows 桌面另可执行 `cargo test --locked --test windows_smoke -- --ignored`，会依次启动并关闭芽芽和团雪。
测试覆盖范围、人工复核项与 Release 占用记录见 [开发文档](docs/development.md)。

## 接下来做什么

[聊天异常与恢复](docs/development.md#m33-异常与恢复)和[本地主动搭话](docs/development.md#m34-人格与主动发言)已通过本机模拟和 Windows 实窗测试。下一步先明确手动截图的目标与授权方式，再做截图、休眠恢复和可查看、纠正、删除的有限长期记忆。基本功能跑通后，再做[界面设计、聊天混合 DPI 和配置专项](docs/roadmap.md#基本功能跑通后的专项)，包括自定义提示词和 OpenAI／Claude 协议的模型选择。

[首版之后](docs/roadmap.md#首版之后明确要做的-todo)还要做经授权的自主任务感知、自主位置调整和读取系统级通知。这些功能目前均未启用。

## 技术方向

Windows 首发，保留未来的 macOS 路线，不实现 Linux。使用 GPUI 原生绘制，不引入 WebView 或 Live2D SDK。皮肤只改变外观，不携带人格、记忆或密钥。

| 范围 | 实现与计划 |
| --- | --- |
| 图片、气泡、设置界面 | GPUI 0.2.2，已接入角色、文字输入和回复气泡，尚无设置界面 |
| 系统事件与窗口补充能力 | `windows` |
| 托盘、菜单 | `tray-icon` 及其 `muda` 菜单，不引入 WebView |
| 手动截图 | 计划评估 `xcap`，尚未接入 |
| 模型请求 | 已接入 DeepSeek Flash，复用 GPUI 依赖的 `zed-reqwest`，按需运行后台 Tokio |
| 本地记忆 | 计划使用 `rusqlite` / SQLite，尚未接入 |
| 皮肤与配置 | PNG + TOML，`serde` / `toml` |
| API 密钥 | Windows 凭据管理器，按需调用 `CredReadW` |

实际依赖以 `Cargo.toml` 为准。暂不采用游戏引擎、向量数据库或插件系统。

## 文档

- [需求与范围](docs/requirements.md)
- [架构与技术风险](docs/architecture.md)
- [开发路线与验证标准](docs/roadmap.md)
- [开发与分发检查](docs/development.md)
- [隐私与数据生命周期](docs/privacy.md)
- [本地皮肤包格式与使用方法](docs/skins.md)
- [角色资产表与换图验收清单](assets/README.md)

## 许可证

本项目采用 [MIT + No Capture License（MITNC-1.1）](LICENSE)。
采用来源：[the-shop/mitnc，v1.1](https://github.com/the-shop/mitnc/blob/v1.1/LICENSE)。

**NC 是 No Capture，不是 Non-Commercial。** 该许可并不普遍禁止商业使用；
授权受排除对象等条款限制，具体以完整 LICENSE 为准。
这是一份 **source-available（源码可见）许可，不是 OSI 开源许可证**，也不是标准 MIT。

第三方依赖和美术素材保留各自的许可证；本项目的许可证不替代它们。
