<div align="center">

<img src="assets/wisland.ico" width="84" height="84" alt="Wisland Logo" />

# Wisland

**原生 Rust 打造的 Windows 11 桌面灵动岛 · 极致丝滑 · 30 MB 级超低内存**

[![Rust](https://img.shields.io/badge/Rust-2024%20Edition-orange?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Windows 11](https://img.shields.io/badge/Platform-Windows%2011%20x64-0078D6?logo=windows&logoColor=white)](https://github.com/qianlangzi/wisland-rs/releases)
[![DirectComposition](https://img.shields.io/badge/Renderer-D3D11%20%2B%20D2D1.3%20%2B%20DComp-6366F1)](#架构设计)
[![Releases](https://img.shields.io/github/v/release/qianlangzi/wisland-rs?include_prereleases&label=Release&color=10B981)](https://github.com/qianlangzi/wisland-rs/releases)

*告别 Electron / WebView2 动辄 300 MB 的内存占用——纯原生 Win32 + Direct3D 11 + Direct2D 1.3 + DirectComposition 驱动，165Hz 物理弹簧动效、实时毛玻璃背景取色，稳态仅 ~30 MB 内存与 < 0.6% CPU。*

</div>

---

## ✨ 为什么选择 Wisland？

| 对比维度 | 常见 Electron / WebView2 桌面浮窗 | **Wisland (Rust 原生)** |
| :--- | :--- | :--- |
| **常驻内存占用** | 250 ~ 500 MB | **~30 MB**（无内存泄露，曲线平稳） |
| **静默 CPU 占用** | 2% ~ 5% | **< 0.6%**（零空闲轮询） |
| **交互帧率与手感** | 60Hz CSS 过渡 | **原生高刷（最高 165Hz+）弹簧物理动效** |
| **系统级融合** | 受限于浏览器沙箱 | **Per-Monitor DPI v2 · 四边吸附 · 防浮窗遮挡 · 原生内联 IME** |
| **启动速度** | 2 ~ 4 秒 | **毫秒级冷启动** |

---

## 🚀 核心功能一览

### 🎵 媒体控制、滚动歌词与 B 站字幕桥接
- **全平台 SMTC 识别**：无缝支持酷狗音乐、网易云音乐、Chrome / Edge / Firefox / Zen 浏览器等播放器，自定义优先级。
- **多源歌词 + B 站实时字幕**：内置酷狗 / 网易云 / LRCLIB 多级歌词回退；支持 B 站 CC / AI 字幕桥接（单语中文 / 外语原词 / 自动滚动双语同显），后台听 B 站歌也有同步歌词。
- **封面取色 & 律动波形**：自动提取专辑封面主题色渲染毛玻璃渐变，配合实时音频律动波形。

### 🌐 免费免 Key 多引擎极速翻译
- **零门槛、零费用**：无需配置任何大模型 API Key，开箱即用。
- **并发竞速容灾链**：`自动` 模式下 **Google Translate (`dict-chrome-ex`)** 与 **Bing 微软翻译（国内直连，156 语种）** 并行竞速，谁先返回即刻采用，失败自动兜底 `clients5` / `MyMemory`。
- **高效体验**：支持 130+ 语种、**中外智能互译**、查单词自动附带**音标与词性释义**、**岛内直接打字**（支持原生中文输入法内联拼音）以及全局快捷键 `Ctrl+Alt+J` 一键翻译剪贴板。

### ⚡ 事件驱动硬件胶囊 & 系统监控
- **硬件状态胶囊**：插拔电源、低电量、USB / 蓝牙外设连接与断开、CapsLock 切换时自动弹出细腻提醒（纯 Win32 事件驱动，静默 0% CPU）。
- **按需系统监控**：收起态滚轮可切换「系统监控」胶囊，展开「控制」页右上角实时展示 **CPU % / 内存 / 网卡 ↓↑ 实时网速**（仅在可见时按需采样，隐藏即停止）。
- **零插件下载监听**：自动监控 Windows `下载` 目录（Chrome / Edge / Firefox / aria2 等临时文件），收起态实时显示下载进度，完成后弹出「下载完成 · 点击打开」胶囊。

### ⏱️ 番茄钟 & 手机闹钟式滚轮定时
- 主页内置磨砂玻璃分段番茄钟胶囊（`● 25m` | `● 5m` | `自定义`），收起态右侧同步环形进度弧。
- 点击「自定义」唤起原生 Win11 Acrylic **时 : 分 : 秒 滚轮选择器**，自由切换专注 / 休息模式。

### 📋 剪贴板历史 & 知识收集（Obsidian 直达）
- **剪贴板历史**：自动记录文字与高清图片截图，大圆角双列预览卡片、一键复制、置顶与清空。
- **知识收集**：将文字、截图或文件拖入灵动岛即可归档；同层原地展开内联搜索框实时过滤；点击知识卡片通过 `obsidian://open` 直达对应的 Obsidian 笔记。

### 🌤️ 天气、自选股与快捷控制中心
- **多城市天气**：免 Key Open-Meteo 实时天气与多日预报，支持收起态绑定常驻城市。
- **自选股与基金**：沪深京 A 股 / 港股 / 美股实时行情、分时走势与涨跌幅提醒。
- **控制中心**：系统音量/亮度滑块、Wi-Fi / 蓝牙开关、Clash Verge 节点与模式切换（未运行 Clash 时自动优雅降级为「任务管理器 / 下载目录 / 系统设置」快捷工具卡）。

---

## ⌨️ 默认全局快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `Ctrl + Alt + I` | 展开 / 收起灵动岛 |
| `Ctrl + Alt + J` | 快速翻译当前剪贴板内容 |
| `Ctrl + Alt + V` | 打开剪贴板历史 |
| `Ctrl + Alt + K` | 一键收集剪贴板内容到知识库 |

> 所有快捷键均可在「设置 → 全局快捷键」中自由修改。

---

## 🏗️ 架构设计

```mermaid
flowchart TB
    App["wisland-app\n主事件循环 · 输入分发 · 设置面板 · 诊断日志"]
    Render["wisland-render\nD3D11 + D2D1.3 + DirectWrite 渲染引擎"]
    Win32["wisland-win32\nDComp 合成 · 硬件/媒体/下载/剪贴板 · 注册表自启 · IME"]
    Services["wisland-services\n免费多引擎翻译 · 歌词 · 天气 · 行情 · GitHub 更新检查"]
    Knowledge["wisland-knowledge\nSQLite 本地队列 · Obsidian 笔记同步 · SSH 隧道"]
    Core["wisland-core\n弹簧物理 · 液态轮廓几何 · 主题配色 · 配置管理"]

    App --> Render
    App --> Win32
    App --> Services
    App --> Knowledge
    Render --> Core
    Win32 --> Core
    Services --> Core
```

---

## 📦 下载与安装

### 方式一：直接下载发行版（推荐）
前往 [Releases](https://github.com/qianlangzi/wisland-rs/releases) 下载最新版本：
- **安装版**：`Wisland-Setup-x64.exe`（支持桌面快捷方式与开机自启）
- **绿色便携版**：`Wisland-portable-x64.zip`（解压后双击 `wisland-app.exe` 即可运行）

> 首次启动会展示 3 步轻引导卡片；右键系统托盘图标可随时开关 **开机自动启动**、**检查更新**、**打开日志目录** 或打开原生 Win11 风格设置中心。

### 方式二：从源码构建

需要 **Windows 10/11 (x64)** 与 **Rust 工具链 (stable)**：

```powershell
# 克隆仓库
git clone https://github.com/qianlangzi/wisland-rs.git
cd wisland-rs

# 运行全量测试
cargo test --workspace -- --test-threads=1

# 编译 Release 版本
cargo build --release -p wisland-app

# 运行
.\target\release\wisland-app.exe
```

### 一键打包发行版（便携 ZIP + Inno Setup 安装包）

```powershell
.\packaging\build-release.ps1
```
产物将自动输出到 `dist/` 目录（若本机已安装 Inno Setup 6，将同步生成标准 `.exe` 安装包）。

---

## 🛠️ 隐私与诊断

- **完全本地优先**：所有配置文件（`config.json`）、剪贴板历史、知识库索引与滚动日志（`logs/`）均保存在本机；未触发翻译/行情/天气/检查更新时无多余网络请求。
- **崩溃兜底与一键脱敏**：遇到异常退出时自动生成 `logs/crash-*.log`；在「设置 → 配置文件与重置 → 导出脱敏诊断日志」中可一键生成已自动脱敏所有密钥/Token 的诊断报告，便于反馈问题。

---

## 🙏 致谢

本项目灵感与产品原型来自 [AsamiAkito/wisland](https://github.com/AsamiAkito/wisland)（MIT License），在此基础上使用纯 Rust + Win32 / Direct2D / DirectComposition 原生重构，并进行了性能优化与功能扩展。

---

## 📄 License

本项目基于 [MIT License](LICENSE) 开源，并保留原项目版权声明。欢迎提交 Issue 与 Pull Request！
