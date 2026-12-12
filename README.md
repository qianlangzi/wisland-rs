# Wisland (Rust 重构版)

独立于 `D:\wisland整合版` 的 Windows 11 原生 Rust 工作区。灵动岛和消息弹窗使用 **Direct3D 11 + Direct2D 1.3 + DirectWrite + DirectComposition**，共享渲染设备。默认使用 DXGI 低功耗适配器优先级。

## 目录结构

- `crates/wisland-core`：配置读写（无损保留 `live`/`learn` 等字段）、240 Hz 弹簧物理、四边液态几何（贴边圆角/泪滴形变/液桥/水滴/点击命中）、4+1 主题色板与 3s 亮度滞回切换。
- `crates/wisland-win32`：`DirectComposition` 真透明宿主、`WM_NCHITTEST` 异形穿透、全局热键、系统托盘、背景采样、WinRT 媒体控制、WASAPI 音量与实时峰值表、全屏/置顶避让、便携 WPN 通知快照读取、剪贴板历史与 `SendInput Ctrl+V`、Clash 配置发现与启动器。
- `crates/wisland-services`：多源 LRC 歌词解析与缓存、DeepSeek 桌面端 zstd 日志监听、Open-Meteo 天气、9 平台多协议翻译、腾讯行情（A/港/美 + GBK 解码）与天天基金估值/账本/模拟组合。
- `crates/wisland-knowledge`：读取整合版 `data/knowledge/queue.sqlite3`，支持早期 Rust 队列、附件去重、SSH 环回隧道、云端状态轮询和 Obsidian 写入冲突检测。
- `crates/wisland-render`：Direct3D 11 + Direct2D 1.3 + DirectWrite 液态玻璃管线、收起态视图、8 板块展开页、桌面消息弹窗与设置视图。
- `crates/wisland-app`：主程序入口、事件循环与 `--benchmark` 基准模式。
- `crates/wisland-knowledge-server` 提供 Rust 知识 API，可在本机或服务器独立运行。旧后台和旧研究脚本可从 Git 提交 `4a038e9` 找回。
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

`config.json`、`data/` 与 `server/.env` 已列入 `.gitignore`。迁移前退出两个版本，再复制整合版的 `config.json` 和整个 `data/`，以便保留 SQLite 队列与附件。复制前应备份目标目录已有的数据。

Rust 优先读取 `data/knowledge/queue.sqlite3`。只有目录里不存在该文件时，才会继续使用早期 Rust 版的 `knowledge.db`。两个数据库各自保留，启动时不会合并任务。已配置知识服务器和仓库时，应用会继续同步活动队列。

## 知识页的恢复与写入

复制文字、链接、截图或文件后按 `Ctrl+Alt+K`，也可以把文件、浏览器链接和选中文字直接拖到岛上。录屏请先保存为视频文件。新资料先进入本机 SQLite 队列，默认延迟 10 秒提交。打开面试模式后所有新资料都按题目处理，普通资料请关闭面试模式。

开启「自动关联与索引」后，成功处理的新材料按专题汇入 `10 Knowledge Hub/Wisland 索引.md`。新笔记链接到索引和具有共同主题的已入库资料。Obsidian 的反向链接自动显示引用关系。索引若被手改会停止覆盖，卡片显示提示。不会上传整个 Vault 或批量整理旧笔记。详见[本机与服务器部署](deploy/knowledge/README.md)。

- 在「回收站」搜索已移除材料，右键选择「恢复到本机」。恢复不会自动上传。已发送过的材料要等旧任务取消完成后，才能手动选择「重新上传整理」。
- 遇到「写入冲突」时，右键选择「将整理结果另存为新笔记」。原笔记保留在原处，另存成功后卡片才会指向新笔记。
- 开启「面试模式」后，新收集的材料按题写入 `面试准备/面试题目/`。首题与同一份材料中的其余题目互相链接，共用一份原件。没有提取到有效题目时显示「仅保存来源」。升级不会批量改写既有笔记。

## 功能验证范围

仓库测试覆盖临时知识队列、环回 HTTP 上传与回执、临时 Obsidian 仓库、基金定投计算、原生中文输入框和共享 GPU 的弹窗画面。行情、基金、天气、翻译和 TradingAgents 的线上结果取决于对应服务和用户配置。

## 个股研究

未设置研究 API 时，桌面端复用腾讯行情服务，计算报价变动、分时样本区间和最大回撤，不生成投资评级。若需多智能体研报，请在「设置 → 股票与研究」填写 TradingAgents HTTP 基址和可选令牌。接口沿用 `POST /api/research/jobs` 和 `GET /api/research/jobs/{id}`，支持进度、缓存报告、新闻、基本面和风险等章节。外部 TradingAgents 服务由用户独立提供。旧版的项目目录、解释器和远程运行设置不再执行，不会自动发送给新接口。
