# Wisland (Rust 重构版)

独立于 `D:\wisland整合版` 的 Windows 11 原生 Rust 重构工作区。采用 **Direct3D 11 + Direct2D 1.3 + DirectWrite + DirectComposition** 硬件渲染并默认锁定集显（`DXGI_GPU_PREFERENCE_MINIMUM_POWER`），保持与原版一致的液态玻璃视觉风格与 8 大板块交互，同时显著降低启动延迟与内存占用。

## 目录结构

- `crates/wisland-core`：配置读写（无损保留 `live`/`learn` 等字段）、240 Hz 弹簧物理、四边液态几何（贴边圆角/泪滴形变/液桥/水滴/点击命中）、4+1 主题色板与 3s 亮度滞回切换。
- `crates/wisland-win32`：`DirectComposition` 真透明宿主、`WM_NCHITTEST` 异形穿透、全局热键、系统托盘、背景采样、WinRT 媒体控制、WASAPI 音量与实时峰值表、全屏/置顶避让、便携 WPN 通知快照读取、剪贴板历史与 `SendInput Ctrl+V`、Clash 配置发现与启动器。
- `crates/wisland-services`：多源 LRC 歌词解析与缓存、DeepSeek 桌面端 zstd 日志监听、Open-Meteo 天气、9 平台多协议翻译、腾讯行情（A/港/美 + GBK 解码）与天天基金估值/账本/模拟组合。
- `crates/wisland-knowledge`：兼容原版 `knowledge.db` SQLite 表结构与旧库迁移、SHA-256 去重、面试题库提取、Obsidian 安全写入与冲突检测、SSH 环回隧道与 `server/app.py` 客户端。
- `crates/wisland-render`：Direct3D 11 + Direct2D 1.3 + DirectWrite 液态玻璃管线、收起态视图、8 板块展开页、桌面消息弹窗与设置视图。
- `crates/wisland-app`：主程序入口、事件循环与 `--benchmark` 基准模式。
- `server/`：从 `D:\wisland整合版\server` 原样迁入的云端知识整理服务。
- `assets/`：从原仓库迁入的图标与品牌素材。

## 构建、测试与运行

```powershell
# 全工作区单元测试与跨模块集成冒烟测试（零警告）
$env:RUSTFLAGS="-D warnings"
cargo test --workspace

# Release 构建
cargo build --release -p wisland-app

# 实测冷启动、内存占用与选中 GPU
.\target\release\wisland-app.exe --benchmark

# 启动灵动岛
.\target\release\wisland-app.exe
```

## 迁移现有用户数据（可选）

`config.json`、`data/` 与 `server/.env` 已列入 `.gitignore`。如需复用原整合版数据，可将 `D:\wisland整合版\config.json` 与 `D:\wisland整合版\data\` 复制到本目录；数据库与配置格式完全兼容。
