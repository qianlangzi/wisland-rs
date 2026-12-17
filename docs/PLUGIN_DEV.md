# Wisland 插件开发指南

Wisland 同时支持两种插件方式，**均无需修改灵动岛本体**：
1. **外部热插拔插件（推荐给用户与快速二创）**：用 `manifest.json` + `main.rhai` 脚本编写，在设置 → **插件管理** 中一键**安装 / 热重载 / 卸载**，无需编译主程序。
2. **源码级 Rust 插件（`wisland-sdk`）**：适合需要高性能或接入复杂 Rust 生态的内置功能扩展。

---

## 一、外部热插拔插件（推荐，免编译、支持一键安装与卸载）

仓库自带一个可直接安装的完整示例：[examples/plugin-countdown](file:///d:/wisland-rs/examples/plugin-countdown/main.rhai)。

### 1. 如何安装 / 卸载 / 热重载
- **安装插件**：打开 Wisland 设置 → **插件管理** → 点击 **「安装外部插件」**，选中插件文件夹内的 `manifest.json`，验证通过后会立刻出现在灵动岛导航栏，无需重启。
- **卸载插件**：打开设置 → **插件管理** → 点击 **「卸载外部插件」**，选择要删除的插件，会彻底删除 `plugins/<id>/` 并立即移除标签页。
- **修改脚本后热重载**：直接改 `plugins/<id>/main.rhai`，然后点击 **「重新加载外部插件」** 即可生效。

### 2. 插件目录结构
每个外部插件只需 2 个文件：
- `manifest.json`：声明插件 ID、导航栏名称、图标、高度、作者与入口脚本。
- `main.rhai`：实现 `init(state, config)`、`on_event(state, ev)`、`tick(state, dt, now_secs)`（可选）、`view(state)`。

### 3. 内置 UI 积木与宿主函数（脚本内可直接调用）
- **布局与组件**：`column(gap, [...])`、`row(gap, [...])`、`card(child)`、`titled_card(title, subtitle, child)`、`display_text(t)`、`title(t)`、`text(t)`、`caption(t)`、`badge(t, tone)`、`button(id, label)`、`accent_button(id, label)`、`toggle(id, label, checked)`、`progress(val, tone)`、`slider(id, label, val, display)`、`divider()`、`space(px)`
- **宿主能力**：`notify_banner(title, detail, ms)`、`desktop_popup(title, body)`、`copy_to_clipboard(text)`、`open_url(url)`、`save_config(map)`

---

## 二、源码级 Rust 插件（`wisland-sdk`）

完整示例参考内置的打卡插件：[crates/wisland-plugin-habit/src/lib.rs](file:///d:/wisland-rs/crates/wisland-plugin-habit/src/lib.rs)。

1. 在 `crates/` 下新建 crate，仅依赖 `wisland-sdk`。
2. 实现 `IslandPlugin` trait（可复用 `AnimatedValue` 弹簧动效与 `UiNode` 声明式组件）。
3. 在 [crates/wisland-app/src/plugins.rs](file:///d:/wisland-rs/crates/wisland-app/src/plugins.rs) 的 `PluginManager::with_default_plugins()` 中加一行 `mgr.register(MyPlugin::new());`，重新编译即可。
