# Sovpet

一个以 Rust 为主体、优先控制常驻资源占用的 AI 桌宠玩具项目。

目标是一个有性格、能记住少量偏好、知道何时保持安静的桌面角色，而不是自动执行任务的 Agent。

> **Windows 桌宠，默认离线。** 支持本地换肤、表情、轻动态和锁屏暂停。[本地聊天单屏验收](docs/development.md#m31-本地文字交互验收)已通过，聊天混合 DPI 另做专项。
> 默认显示固定回复，不需要密钥。可选[启用 DeepSeek 单轮文字聊天](#启用-deepseek-可选)，用户已验证官方接口可正常回复。不截图、不读其他应用通知、不在本机保存聊天或长期记忆。

## 首版方向

- **Windows 首发**，保留以后支持 macOS 的可能；暂不实现 macOS，不考虑 Linux。
- **原生显示优先**：首先验证 GPUI，不使用 Tauri / WebView。
- **轻动态二维角色**：眨眼、轻微起伏、摇摆、表情切换及少量互动动画；不需要 Live2D SDK。
- **可换皮肤**：替换图片与动作，不改变角色性格和已有记忆。
- **桌面交互**：拖动、隐藏／恢复、文字气泡；首版不做语音。
- **系统感知**：仅锁屏、解锁、休眠恢复等状态，不读取其他应用的通知内容。
- **屏幕感知**：只有用户主动触发时才截图并发送，不后台定时观察屏幕。
- **云端 AI**：按需调用；眨眼、动画、基本系统事件响应由本地逻辑处理。
- **有限长期记忆**：从聊天中提取少量明确事实，支持查看、纠正、删除。

## 明确的后续 TODO（非首版）

以下三项已确定要做，不是待定的候选功能；当前尚未实现：

- [ ] **自主任务感知**：在用户授权开启后，自主截屏或通过其他方式了解用户正在做什么。
- [ ] **自主位置调整**：根据桌面和交互情况调整自己的位置，不只依赖用户拖动。
- [ ] **读取系统级通知**：读取系统提供、获准访问的通知内容，不仅是锁屏／休眠等状态事件。

首版的手动截图和不读取通知只是阶段性范围。具体任务与约束见 [开发路线](docs/roadmap.md)。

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
| 右键单击托盘图标 | 打开菜单，可选「聊一聊」「显示 / 隐藏」或「退出 Sovpet」；「聊一聊」会先恢复已隐藏的角色 |

聊天打开时只显示半透明输入栏。按 Enter 发送，Ctrl＋Enter 换行，Esc 退出并丢弃草稿。最多输入 2,000 字符，输入栏最多三行。发送后，原窗口只显示回复正文，长回复最多显示五行，超出可滚动。按 Esc 或切到别的窗口就收起回复，不拦截其他应用里的 Esc。隐藏或锁屏也会关闭聊天窗口。若 Windows 没有把焦点切到输入栏，可点一下它。
若找不到托盘图标，展开 Windows 通知区域的隐藏图标列表。

**想换形象？** 先退出桌宠，试试仓库里的企鹅「团雪」。这套皮肤只有待机图，轻点时不会切到芽芽的笑脸。

```sh
cargo run --locked -- --skin assets/snowcap
```

制作自己的皮肤时，按[角色资产表](assets/README.md)准备一张 384 × 384 的透明待机 PNG 和 [skin.toml](docs/skins.md)，开心图、拖动图和两张眨眼图可选。呼吸和摇摆只需在 `[animations]` 下设置 `breathe = true`。
直接运行 `sovpet.exe --skin "D:\My Pets\my-pet"` 即可临时换肤。要在本机默认使用某套皮肤，把完整皮肤包放在 `sovpet.exe` 同级的 `default-skin/`，使清单位于 `default-skin/skin.toml`。未放清单时默认显示内置芽芽；`sovpet.exe --builtin` 可随时跳过本机皮肤。无需重新编译，详见[本机默认皮肤](docs/skins.md#本机默认皮肤)。

### 启用 DeepSeek（可选）

不配置时保留本地固定回复。启用后，每次发送都会把内置引导提示词和本次输入发给 DeepSeek 官方 API，**可能产生费用**。提示词引导桌宠像朋友一样用一两句纯文本接话，暂不可自定义。不附带历史记录、截图或皮肤信息。

1. 打开 Windows「控制面板 → 凭据管理器 → Windows 凭据 → 添加普通凭据」。地址填 `Sovpet/DeepSeek`，用户名可填 `Sovpet`，密码填自己的 API Key（不加 `Bearer ` 前缀）。不要把密钥发到聊天里或写进 TOML。
2. 在资源管理器打开 `%LOCALAPPDATA%`，创建 `Sovpet` 文件夹和 UTF-8 文件 `config.toml`，内容只有一行：

   ```toml
   deepseek_enabled = true
   ```

3. 从托盘退出并重启 Sovpet。看到「发送给 DeepSeek…」后，按 Enter 发送一条不敏感的短消息。等待时只显示「…」。Esc、切窗、隐藏、锁屏或重开聊天会取消等待，不自动重试；已发送的请求仍可能计费。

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

## 技术方向

| 范围 | 计划选型 |
| --- | --- |
| 图片、气泡、设置界面 | GPUI 0.2.2，已接入角色、文字输入和回复气泡，尚无设置界面 |
| 系统事件与窗口补充能力 | `windows` |
| 托盘、菜单 | `tray-icon` 及其 `muda` 菜单，不引入 WebView |
| 手动截图 | 优先评估 `xcap` |
| 模型请求 | 已接入 DeepSeek Flash，复用 GPUI 依赖的 `zed-reqwest`，按需运行后台 Tokio |
| 本地记忆 | `rusqlite` / SQLite |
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
