# Wisland 插件开发指南（源码级 SDK）

本指南介绍如何在**不修改灵动岛本体**（窗口管理、液态变形、DirectComposition、Direct2D 渲染循环）的前提下，仅依赖 `wisland-sdk` 为 Wisland 开发新的功能标签页。

完整示例请直接参考仓库内自带的打卡插件：[crates/wisland-plugin-habit](file:///d:/wisland-rs/crates/wisland-plugin-habit/src/lib.rs)。

---

## 一、设计边界：插件能做什么 / 不能做什么

**插件可以直接复用 Wisland 抽离好的能力：**
- **声明式 UI 积木**：玻璃卡片（`Card`）、横纵排布（`Row` / `Column`）、按钮（`Button` / `accent_button`）、开关（`Toggle`）、进度条（`Progress`）、滑块（`Slider`）、文本层级（`Display` / `Title` / `Body` / `Caption`）、胶囊徽章（`Badge`）。由宿主原生 Direct2D 绘制，自动跟随浅色/深色/胭脂/晴空主题。
- **原生弹簧动效**：直接复用 `AnimatedValue`（内置 `snappy` / `gentle` / `bouncy` 手感预设）或底层 `Spring`，在 `tick` 里推进动画；静止时自动返回 `false`，零额外性能开销。
- **宿主交互能力**（通过 `PluginContext`）：
  - `ctx.notify_banner(title, detail, duration_ms)`：弹出灵动岛顶部横幅 + 呼吸光效
  - `ctx.desktop_popup(title, body)`：弹出 Wisland 风格桌面通知弹窗
  - `ctx.copy_to_clipboard(text)`：写入系统剪贴板
  - `ctx.open_url(url)`：调用默认浏览器打开链接
  - `ctx.save_config(json)`：将插件自己的配置持久化到 `config.json` 的 `plugins.<id>` 下
- **导航栏自动集成**：插件标签页自动加入导航栏，支持滚轮切页、拖拽排序（`island.tab_order`）和隐藏（`island.hidden_tabs`）。

**插件不能修改灵动岛本体：**
- 插件不依赖 `wisland-render`、`wisland-win32` 或 `wisland-app`，无法破坏窗口置顶、全屏避让、毛玻璃合成与主事件循环。

---

## 二、3 步新建一个插件

### 第 1 步：新建插件 Crate

在 `crates/` 下新建目录（例如 `crates/wisland-plugin-hello`），`Cargo.toml` 只需依赖 `wisland-sdk`：

```toml
[package]
name = "wisland-plugin-hello"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
wisland-sdk = { workspace = true }
serde_json = { workspace = true }
```

在根目录 `Cargo.toml` 的 `[workspace].members` 和 `[workspace.dependencies]` 中加入 `wisland-plugin-hello`。

### 第 2 步：实现 `IslandPlugin`

在 `crates/wisland-plugin-hello/src/lib.rs` 中实现 `IslandPlugin`：

```rust
use wisland_sdk::prelude::*;

pub struct HelloPlugin {
    count: u32,
    progress: AnimatedValue,
}

impl HelloPlugin {
    pub fn new() -> Self {
        Self {
            count: 0,
            progress: AnimatedValue::gentle(0.0),
        }
    }
}

impl IslandPlugin for HelloPlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "hello",
            name: "示例",
            glyph: Glyphs::BOLT,
            preferred_height: 210.0,
            description: "我的第一个 Wisland 插件",
            version: "0.1.0",
            author: "YourName",
        }
    }

    fn tick(&mut self, ctx: &mut PluginContext<'_>) -> bool {
        // 只有在动画未静止时返回 true，避免空转耗电
        self.progress.step(ctx.dt)
    }

    fn on_event(&mut self, event: PluginEvent, ctx: &mut PluginContext<'_>) -> bool {
        match event {
            PluginEvent::Click { id } if id == "inc" => {
                self.count += 1;
                self.progress.set_target((self.count as f32 / 10.0).min(1.0));
                if self.count == 10 {
                    ctx.notify_banner("达成目标！", "已经点击了 10 次", 3000);
                }
                true
            }
            _ => false,
        }
    }

    fn view(&self) -> PluginView {
        let card = UiNode::titled_card(
            "计数器",
            Some(format!("当前次数：{}", self.count)),
            UiNode::column(
                10.0,
                vec![
                    UiNode::progress(self.progress.value(), UiTone::Accent),
                    UiNode::accent_button("inc", "+1 计数"),
                ],
            ),
        );
        PluginView::new(card).with_height(210.0)
    }
}
```

### 第 3 步：注册到主程序（仅需 1 行）

1. 在 `crates/wisland-app/Cargo.toml` 的 `[dependencies]` 中添加 `wisland-plugin-hello.workspace = true`。
2. 在 `crates/wisland-app/src/plugins.rs` 的 `PluginManager::with_default_plugins()` 中加一行：

```rust
mgr.register(wisland_plugin_hello::HelloPlugin::new());
```

运行 `cargo run -p wisland-app` 即可在灵动岛顶部导航栏看到新标签页。
