# Wisland 插件开发指南

想添加一个标签页，可以先试 [Rhai 计数器](../examples/plugin-counter/)。它只需要两个文件，安装后无需重启或编译 Wisland。需要直接调用 Rust 库时，可以选择下文的源码插件方式。

## 安装并试用计数器

1. 将 [manifest.json](../examples/plugin-counter/manifest.json) 和 [main.rhai](../examples/plugin-counter/main.rhai) 保存到同一个空文件夹。使用 GitHub 时请下载两个文件的原始内容。已有源码的用户可以直接使用 `examples/plugin-counter/`。
2. 打开「设置 → 插件管理 → 安装外部插件」，选择该文件夹中的 `manifest.json`。
3. 在导航栏打开「计数器」。初始值为 **0**，连续点击两次「+1」应显示 **2**，点击「清零」回到 **0**。
4. 要修改示例，点击「打开 plugins 目录」，编辑已安装的 `wisland_example_counter/main.rhai`，再点「重新加载外部插件」。重新加载会重新扫描所有外部插件。示例只在内存中计数，重新加载或重启后从零开始。
5. 在「卸载外部插件」中选择「计数器」。卸载会删除 `plugins/wisland_example_counter/` 整个目录。请将需要保留的修改另存到安装目录之外。

安装时，宿主会把源文件夹顶层的文件复制到 `plugins/<id>/`，不复制子目录。从其他目录安装同 ID 的外部插件会替换原目录。制作自己的插件时，请先改用独立的 ID。

## 编写 Rhai 插件

### 清单

将清单命名为 `manifest.json`，使用 UTF-8 无 BOM 编码。字段以[宿主加载器](../crates/wisland-app/src/plugin_runtime.rs)为准。

| 字段 | 用途 |
| --- | --- |
| `id` | 必填，1–32 个字符，只能用小写英文字母、数字、`-` 和 `_`。不能与内置插件或保留页面 ID 重名。 |
| `name` | 必填，导航栏显示的非空名称。 |
| `entry` | 同目录的脚本文件名，默认 `main.rhai`。 |
| `preferred_height` | 默认 240，清单值限制在 140–420 个逻辑像素之间。 |
| `glyph` | 取字符串的首个字符，省略时使用闪电图标。 |
| `description`、`version`、`author` | 可选，在插件管理中描述插件。 |

保留的页面 ID 有 `home`、`msg`、`stock`、`weather`、`ctl`、`clip`、`trans` 和 `knowledge`。

### 状态与事件

脚本只需定义 `view`。宿主会先用空映射尝试构建界面，因此第一次访问状态字段时应提供默认值。计数器使用 `state.count ?? 0`。

| 函数 | 返回值及调用时机 |
| --- | --- |
| `fn view(state)` | 返回一个 UI 节点，或 `#{ root: text("你好"), height: 200 }`。界面重建时可能多次调用，请只在这里构建界面。 |
| `fn init(state, config)` | 可选。安装、启动或重新加载时返回初始状态。未保存过配置时，`config` 可能为 `()`。 |
| `fn on_event(state, ev)` | 可选。处理事件后返回完整的新状态。没有处理的事件也要返回 `state`，否则下一次收到的状态可能变成 `()`。 |
| `fn tick(state, dt, now_secs)` | 可选。两个时间参数以秒为单位。返回 `#{ state: state, dirty: true }` 时，宿主保存新状态并重建视图。界面不变时可用 `dirty: false`，仅更新状态。 |

用 `ev.type` 区分事件。按钮和开关收到 `"click"` 与 `ev.id`，开关需要脚本自行切换状态。滑块收到 `"slider"`、`ev.id` 和 `ev.value`。滚轮事件为 `"scroll"` 与 `ev.delta`。切换标签页时还会收到 `"activate"` 或 `"deactivate"`。

### 组件与宿主操作

如果安装时出现 `Expression exceeds maximum complexity`，可以像计数器示例一样先用 `let` 保存按钮行等子节点，再组合成卡片。

- 布局可用 `column(gap, children)`、`row(gap, children)`、`card(child)`、`titled_card(title, subtitle, child)`、`divider()` 和 `space(px)`。间距用整数，子节点列表用数组。
- 文本可用 `display_text(t)`、`title(t)`、`text(t)`、`caption(t)` 和 `badge(t, tone)`。
- 控件可用 `button(id, label)`、`accent_button(id, label)`、`toggle(id, label, checked)`、`progress(value, tone)` 和 `slider(id, label, value, display)`。进度和滑块使用 `0.0` 到 `1.0` 的浮点数。色调可选 `neutral`、`accent`、`success`、`warning`、`danger`、`muted`。
- 在初始化、事件或计时回调中可以调用 `notify_banner(title, detail, ms)`、`desktop_popup(title, body)`、`copy_to_clipboard(text)`、`open_url(url)` 和 `save_config(map)`。网址必须以 `https://` 或 `http://` 开头。`save_config` 会写入 `config.json` 的 `plugins.<id>`，下次初始化时通过 `config` 读取。卸载不会清除此配置。

## 接入 Rust 源码插件

源码插件需要重新编译 Wisland。可参考[宿主注册代码及测试中的 DummyPlugin](../crates/wisland-app/src/plugins.rs)，其中测试展示了最小实现和注册流程。

1. 在 `wisland-app` 中新增并声明模块，使用 `use wisland_sdk::prelude::*;`。若单独创建 crate，还要将它加入[工作区](../Cargo.toml)，让新 crate 依赖 [wisland-sdk](../crates/wisland-sdk/src/lib.rs)，并在 [wisland-app 的依赖表](../crates/wisland-app/Cargo.toml)中添加新 crate。
2. 实现 [IslandPlugin](../crates/wisland-sdk/src/plugin.rs) 的 `meta(&self) -> PluginMeta` 和 `view(&self) -> PluginView`。内置插件的 `external` 设为 `false`。用 [UiNode](../crates/wisland-sdk/src/ui.rs) 构建视图，按需实现 `init`、`tick` 和 `on_event`。
3. 在 `PluginManager::with_default_plugins()` 中，在扫描外部插件前使用 `mgr.register(...)` 注册插件实例。编辑后运行 `cargo build --locked -p wisland-app`。

## 验证仓库示例

在 Windows 上从仓库根目录运行以下命令。测试通过插件管理器安装仓库里的两个文件，检查按钮点击、重新加载与卸载，使用独立的临时目录。

```powershell
cargo test --locked -p wisland-app --bin wisland-app bundled_counter_install_click_reload_and_uninstall
```

## 通用音频服务

主界面和插件共用 Windows 输出设备。可以在「设置 → 外观与个性化 → 声音反馈」关闭点击声、调整点击音量或插件音量上限。插件内容区不自动插入点击声。

仅在插件标签展开并可见时发起播放。Rhai 在事件或计时回调里调用下列函数。Rust 插件可以用 `ctx.emit(PluginEffect::Audio(request))` 发送 `AudioRequest`。

| Rhai 函数 | 行为 |
| --- | --- |
| `play_sound("click")` | 播放内置提示音，可选 click、expand、success。 |
| `play_audio("alert.wav")` | 播放本插件目录顶层的 WAV 或 MP3。限 8 MiB、30 秒、单声道或双声道、8–96 kHz。拒绝子目录、绝对路径和目录外链接。 |
| `play_note(69, 500)` | 播放单音，参数为 MIDI 音号和持续毫秒数。 |
| `play_chord([60,64,67], 600)` | 同时播放 1–8 个音。 |
| `play_sequence([60,[60,64,67]], 500, 120, "soft")` | 依次播放单音或和弦，参数为步骤数组、每步时长、步间静音毫秒数和音色（pure 或 soft）。 |
| `set_volume(0.7)` | 设置本插件的相对音量（0.0–1.0），与全局插件音量相乘。重载后需要重新设置。 |
| `stop_audio()` | 停止本插件播放。 |

每次回调只保留最后一条播放或停止请求及最后一次音量调整。新播放替换上一段，连续内容请合并到一个序列中。每段最多 32 步、30 秒，MIDI 音号 0–127，每步 30–5000 毫秒，间隔 0–3000 毫秒。

自然结束或播放失败时，Rhai 收到 `ev.type == "audio_end"`，`ev.ok` 为布尔值。Rust 对应 `PluginEvent::AudioEnded { ok }`。停止、替换、切换标签、收起、重载及卸载会取消原播放，不发送旧播放的完成事件。请在 `deactivate` 中清理本插件的计时和播放标记。
