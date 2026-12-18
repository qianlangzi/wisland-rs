<div align="center">

<img src="docs/images/hero-banner.svg" alt="Wisland — Rust 原生 Windows 10/11 桌面灵动岛" width="100%" />

<br/>

[![Release](https://img.shields.io/github/v/release/qianlangzi/wisland-rs?style=for-the-badge&logo=github&color=38BDF8&label=最新版)](https://github.com/qianlangzi/wisland-rs/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/qianlangzi/wisland-rs/total?style=for-the-badge&color=10B981&label=总下载量)](https://github.com/qianlangzi/wisland-rs/releases)
[![Platform](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D6?style=for-the-badge&logo=windows&logoColor=white)](https://github.com/qianlangzi/wisland-rs/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-2024%20Native-F97316?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/License-MIT-A855F7?style=for-the-badge)](LICENSE)

<br/>

### 👉 [**直接下载最新版 wisland-app.exe（单文件绿色免安装）**](https://github.com/qianlangzi/wisland-rs/releases/latest) 👈

[长什么样](#-长什么样) · [为什么选它](#-为什么是-wisland) · [核心功能](#-核心功能) · [30 秒上手](#-30-秒上手) · [插件二创](#-热插拔插件系统) · [从源码构建](#-开发者与源码构建)

</div>

---

## 👀 长什么样？

<div align="center">
  <img src="docs/images/showcase.svg" alt="Wisland 界面总览：收起态灵动胶囊、展开态液态玻璃工作台与设置中心" width="100%" />
</div>

> **一句话概括体验**：平时安静贴在屏幕边缘当一颗 **30 MB 内存** 的液态玻璃胶囊（听歌显歌词、看时间天气、看 CPU/网速、接硬件/下载提醒）；鼠标一划或按下 `Ctrl+Alt+I`，以 **165Hz 物理弹簧动效** 丝滑展开成你的桌面全能工作台。

---

## ⚡ 为什么是 Wisland？

市面上大多数桌面灵动岛基于 Electron / WebView2，开着就像常驻了一个 Chrome 浏览器。**Wisland 从零用纯 Rust + Win32 + Direct3D 11 + Direct2D 1.3 + DirectComposition 原生打造**：

| 对比项 | 常见 Electron / WebView2 浮窗 | **Wisland（Rust 纯原生）** |
| :--- | :--- | :--- |
| 🧠 **常驻内存** | 250 ~ 500 MB | **~30 MB**（无 GC 抖动，稳态一条直线） |
| 🔋 **静默 CPU** | 2% ~ 5% | **< 0.6%**（事件驱动，隐藏即停采样） |
| 🎞️ **动效帧率** | 60Hz CSS 过渡 | **原生高刷 165Hz+ 弹簧物理引擎** |
| 🪟 **系统融合** | 网页套壳，易卡输入法/DPI | **Win10 & Win11 双兼容 · Per-Monitor DPI v2 · 原生中文内联 IME** |
| 🚀 **更新体验** | 手动去网页下包、关程序、删旧包 | **应用内一键原子自更新（SHA-256 校验 + 无黑框重启 + 自动清理旧包）** |

---

## ✨ 核心功能

<table>
<tr>
<td width="50%" valign="top">

### 🎵 媒体控制 · 滚动歌词 · B 站字幕
- **全平台 SMTC 识别**：酷狗、网易云、Chrome / Edge / Firefox 等一键控播，支持自定义优先级。
- **多源歌词 + B 站实时字幕**：酷狗 / 网易云 / LRCLIB 多级回退；接入 B 站 CC/AI 字幕（中文 / 原词 / 双语滚动），后台听 B 站也能同步显词。
- **封面取色 & 律动波形**：自动提取专辑主色渲染液态玻璃渐变。

</td>
<td width="50%" valign="top">

### 🌐 免费免 Key 多引擎极速翻译
- **零配置零费用**：无需填任何 API Key，开箱即用。
- **并发竞速容灾**：Google Translate 与微软 Bing（国内直连）并发抢答，兜底 MyMemory，支持 **130+ 语种**、**中外智能互译**、**音标词典**。
- **岛内直接打字**：支持原生中文输入法内联拼音；`Ctrl+Alt+J` 一键翻译剪贴板。

</td>
</tr>
<tr>
<td width="50%" valign="top">

### 🎛️ 快捷控制中心 & 硬件胶囊
- **丝滑原生控制**：1:1 跟手音量 / 原生 COM WMI 亮度滑块（~35ms 零黑框）、Wi-Fi / 蓝牙开关、**Clash Verge 节点与模式切换**。
- **事件驱动硬件提醒**：插拔电源、低电量、蓝牙/USB 外设、CapsLock 切换自动弹出胶囊提醒。
- **实时下载 & 系统监控**：零插件监听浏览器下载进度；按需展示 CPU / 内存 / 实时网速。

</td>
<td width="50%" valign="top">

### 📋 剪贴板 · 番茄钟 · 知识库 · 行情天气
- **剪贴板历史**：自动记录文字与高清截图，双列卡片预览、置顶与一键复制。
- **番茄钟 & 滚轮定时**：内置 25m / 5m 快捷专注与原生时分秒滚轮选择器，收起态同步环形进度。
- **Obsidian 知识收集**：文字/截图/文件拖入即归档，点击直达对应笔记。
- **行情 & 天气**：A 股 / 港股 / 美股分时与提醒 + 免 Key 多城市实时天气。

</td>
</tr>
</table>

---

## 🧩 热插拔插件系统

不想改主程序源码，也想在灵动岛里加自己的专属功能？Wisland 内置 **`wisland-sdk` + Rhai 脚本热插拔引擎**：

- **零重启安装**：在「设置 → 插件管理」选择任意插件的 `manifest.json`，校验后立即热加载到导航栏。
- **修改即生效**：写完脚本点一下「热重载」，无需重启灵动岛。
- **完整开发指南**：查看 [docs/PLUGIN_DEV.md](docs/PLUGIN_DEV.md) 几分钟写出你的第一个桌面小组件。

---

## 🚀 30 秒上手

1. 前往 [**Releases 页面**](https://github.com/qianlangzi/wisland-rs/releases/latest) 下载：
   - **单文件直跑**：`wisland-app.exe`（双击即用，无需安装）
   - **便携压缩包**：`wisland-rs-vX.Y.Z-windows-x86_64.zip`（含示例配置与图标）
2. 双击运行 `wisland-app.exe`（支持 **Windows 10 1903+** 与 **Windows 11 x64**）。
3. 右键系统托盘图标可随时开启 **开机自动启动**、打开 **液态玻璃设置中心** 或点击 **检查更新**（后续新版本直接在应用内一键下载并自动重启替换，无需再手动下载删旧包）。

> [!NOTE]
> **首次下载提示 SmartScreen 怎么办？**
> 本项目为免费开源软件，暂未购买商业代码签名证书。首次从浏览器下载运行时若出现 Windows Defender SmartScreen 蓝/红框提示，点击 **「更多信息 → 仍要运行」** 即可（后续使用应用内一键自更新不会再触发）。

---

## ⌨️ 默认全局快捷键

| 快捷键 | 动作 |
| :--- | :--- |
| `Ctrl + Alt + I` | 展开 / 收起灵动岛 |
| `Ctrl + Alt + J` | 快速翻译当前剪贴板内容 |
| `Ctrl + Alt + V` | 打开剪贴板历史 |
| `Ctrl + Alt + K` | 一键收集剪贴板内容到知识库 |

*所有快捷键、四边吸附位置、主题配色、动效档位均可在「设置中心」可视化修改并实时生效。*

---

## 🛠️ 开发者与源码构建

<details>
<summary><b>点击展开：架构设计（Mermaid 图）</b></summary>

```mermaid
flowchart TB
    App["wisland-app\n主事件循环 · 输入分发 · 设置面板 · 插件宿主 · 诊断日志"]
    Render["wisland-render\nD3D11 + D2D1.3 + DirectWrite 液态玻璃渲染引擎"]
    Win32["wisland-win32\nDComp 合成 · Win10/11 兼容 · 媒体/硬件/WMI/IME"]
    Services["wisland-services\n免 Key 翻译 · 歌词 · 天气 · 行情 · 原子自更新"]
    Knowledge["wisland-knowledge\nSQLite 本地队列 · Obsidian 同步 · SSH 隧道"]
    Sdk["wisland-sdk\n声明式 UI 组件 · 弹簧动效 · Rhai 插件协议"]
    Core["wisland-core\n弹簧物理 · 液态轮廓几何 · 主题配色 · 配置管理"]

    App --> Render & Win32 & Services & Knowledge & Sdk
    Render --> Core & Sdk
    Win32 --> Core
    Services --> Core
```

</details>

<details>
<summary><b>点击展开：从源码编译 & 一键打包</b></summary>

需要 **Windows 10/11 (x64)** 与 **Rust 工具链 (stable)**：

```powershell
# 克隆仓库
git clone https://github.com/qianlangzi/wisland-rs.git
cd wisland-rs

# 运行单元测试
cargo test --workspace -- --test-threads=1

# 编译 Release 正式版
cargo build --release -p wisland-app

# 启动运行
.\target\release\wisland-app.exe
```

一键构建发布包（输出到 `dist/`）：

```powershell
.\packaging\build-release.ps1
```

</details>

<details>
<summary><b>点击展开：隐私说明与诊断日志</b></summary>

- **完全本地优先**：`config.json`、剪贴板历史、知识库索引与滚动日志（`logs/`）全部保存在本机；不主动上报任何遥测数据。
- **一键脱敏诊断**：在「设置 → 配置文件与重置 → 导出脱敏诊断日志」可一键生成已自动隐藏所有密钥/Token 的诊断报告，方便提 Issue 排查问题。

</details>

---

## 🙏 致谢与开源协议

- 产品原型灵感源自 [AsamiAkito/wisland](https://github.com/AsamiAkito/wisland)（MIT License），在此基础上使用纯 Rust + Win32 / Direct2D / DirectComposition 原生重构并大幅扩展。
- 本项目基于 [MIT License](LICENSE) 开源。如果 Wisland 让你的 Windows 桌面更顺手，欢迎点个 ⭐ **Star** 支持，也欢迎提 Issue 和 PR！
