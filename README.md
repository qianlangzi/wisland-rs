<div align="center">
  <img src="assets/logo.png" width="80" height="80" alt="Wisland Logo" />

  <h1>Wisland</h1>

  <p>
    <strong>为 Windows 打造的原生液态玻璃灵动岛</strong><br />
    用 Rust、Win32 与 Direct2D 从零构建，平时静默贴合于屏幕边缘，一键唤起全套桌面效率与娱乐工作台。
  </p>

  <p>
    <a href="https://github.com/qianlangzi/wisland-rs/releases/latest">
      <img src="https://img.shields.io/github/v/release/qianlangzi/wisland-rs?style=flat-square&label=Release&color=0ea5e9" alt="Latest Release" />
    </a>
    <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0f172a?style=flat-square&logo=windows&logoColor=38bdf8" alt="Windows 10/11 x64" />
    <img src="https://img.shields.io/badge/Stack-Rust%20%2B%20Direct2D%20%2B%20DComp-0f172a?style=flat-square&logo=rust&logoColor=f97316" alt="Rust + Direct2D" />
    <a href="LICENSE">
      <img src="https://img.shields.io/badge/License-MIT-0f172a?style=flat-square&color=10b981" alt="MIT License" />
    </a>
  </p>

  <p>
    <a href="https://github.com/qianlangzi/wisland-rs/releases/latest/download/wisland-app.exe"><strong>下载 Windows 免安装版</strong></a>
    &nbsp;·&nbsp;
    <a href="https://github.com/qianlangzi/wisland-rs/releases/latest">便携压缩包</a>
    &nbsp;·&nbsp;
    <a href="https://github.com/qianlangzi/wisland-rs/releases">版本记录</a>
    &nbsp;·&nbsp;
    <a href="docs/PLUGIN_DEV.md">插件开发指南</a>
    &nbsp;·&nbsp;
    <a href="deploy/knowledge/README.md">知识库部署</a>
    &nbsp;·&nbsp;
    <a href="https://github.com/qianlangzi/wisland-rs/issues">反馈问题</a>
  </p>

  <br />

  <img src="docs/images/demo.webp" width="760" alt="Wisland 实机液态玻璃动效演示：收起态时钟与音乐胶囊、悬停弹簧展开、主页专注与股票标签丝滑切换" />
  <br />
  <sub>实机录制：收起时贴合屏幕边缘显示时间、天气、歌词或系统监控；悬停与点击触发原生弹簧动效，丝滑切换主页、行情与效率工具。</sub>
</div>

<br />

---

## 为什么选择 Wisland

<table>
  <tr>
    <td width="25%" align="center" valign="top">
      <strong>🧊 原生液态玻璃</strong><br />
      <sub>纯 Rust + Direct2D / DirectComposition 渲染，实时背景毛玻璃与自适应明暗主题，零 Electron 开销。</sub>
    </td>
    <td width="25%" align="center" valign="top">
      <strong>🎯 像素级点击穿透</strong><br />
      <sub>输入与视觉双窗口解耦，保留完整抗锯齿与外阴影，透明边距跨线程点击精准透传底层应用。</sub>
    </td>
    <td width="25%" align="center" valign="top">
      <strong>🪶 事件驱动低占用</strong><br />
      <sub>按需重绘与系统事件监听，全屏应用自动休眠或贴边避让，游戏与观影零打扰。</sub>
    </td>
    <td width="25%" align="center" valign="top">
      <strong>🔒 本地隐私优先</strong><br />
      <sub>剪贴板与知识库默认纯本地落盘，持仓数据经 Windows DPAPI 账户级加密，支持防截屏模式。</sub>
    </td>
  </tr>
</table>

<br />

## 功能全景

### 🫧 灵动胶囊与桌面交互
- **多形态收起胶囊**：在收起态滚动鼠标滚轮即可瞬切 **时钟 / 小形象 / 实时系统监控（网速、CPU、内存） / 歌词**，支持自定义自动轮播列表与每项停留时长。
- **动态事件胶囊**：调节音量/亮度、插拔 USB 或蓝牙设备、浏览器开始下载文件时，自动弹出精致的动态进度与状态胶囊。
- **智能避让与自由吸附**：支持屏幕 **上 / 下 / 左 / 右** 四边吸附与多显示器切换；全屏自动隐藏（可选贴边露出）、窗口最大化自动缩为迷你胶囊、自动避让同类灵动岛，并支持悬停/单击展开、自定义缩放比例与防截屏/录屏（`exclude_from_capture`）。

---

### 🎵 音乐控制、并行多源歌词与 B 站字幕
- **原生媒体控制**：深度对接 Windows SMTC，在主页即可暂停、切歌、拖拽进度条，支持酷狗、网易云、B 站、Chrome / Edge / Zen / Firefox 等播放器并可自定义优先级。
- **并行多源歌词引擎**：并发查询 **酷狗、QQ 音乐、网易云、LRCLIB 与自定义歌词源**，按优先级择优；支持严格/宽松两阶段匹配，自动补全缺失的专辑封面与歌曲总时长。
- **B 站实时字幕桥接**：内置本地引导页一键安装油猴脚本，将 B 站视频实时字幕（支持单语 / 双语超宽平滑滚动）同步到灵动岛展示。

---

### ⚡ 效率工具箱（专注 · 剪贴板 · 翻译 · 天气 · 启动栏）

<table>
  <tr>
    <td width="50%" valign="top">
      <strong>🍅 番茄钟与专注计时</strong><br />
      主页一键开启 <code>25m</code> 专注或 <code>5m</code> 休息，支持自定义倒计时时长；收起后仍在胶囊中实时显示剩余进度。
    </td>
    <td width="50%" valign="top">
      <strong>📋 剪贴板历史（支持全文搜索）</strong><br />
      按 <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>V</kbd> 随时唤起，完整记录文字与截图历史；支持<strong>内联搜索框实时全文检索</strong>、一键重新复制与常用条目置顶。
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <strong>🌐 即时划词/剪贴板翻译</strong><br />
      复制任意外文后按 <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>J</kbd> 秒出译文，支持中英智能互译与页内直接输入回车翻译。
    </td>
    <td width="50%" valign="top">
      <strong>🌤️ 多城市实时天气</strong><br />
      支持 IP 自动定位与多城市切换置顶，展示实时温度、分时降水概率及未来五天气温范围。
    </td>
  </tr>
  <tr>
    <td colspan="2" valign="top">
      <strong>🚀 常用应用快捷启动栏</strong><br />
      点击主页底部「＋」自由添加常用程序或文件，自动提取系统图标，抬手即启。
    </td>
  </tr>
</table>

<div align="center">
  <table>
    <tr>
      <td align="center" width="50%">
        <a href="docs/images/translate.png">
          <img src="docs/images/translate.png" alt="翻译页：自动识别语种并显示译文与复制按钮" />
        </a>
        <br />
        <sub><strong>即时翻译</strong> · 自动识别语种，支持一键复制译文</sub>
      </td>
      <td align="center" width="50%">
        <a href="docs/images/weather.png">
          <img src="docs/images/weather.png" alt="天气页：实时天气、分时降水概率与未来五天气温趋势" />
        </a>
        <br />
        <sub><strong>多城天气</strong> · 分时降水概率与未来五日预报</sub>
      </td>
    </tr>
  </table>
  <sub>点击图片可查看大图（示例截图采集自早期版本，实际界面以最新版为准）。</sub>
</div>

---

### 🎛️ 桌面控制中心与代理联动
- **音量与亮度调节**：在控制页滑动调节系统主音量与显示器亮度（支持 WMI 及 Twinkle Tray 联动）。
- **Clash 代理一键控制**：支持对接 Clash Verge Rev，在灵动岛直接查看代理状态、快速开关与切换运行模式，无需反复切回代理客户端。
- **实时系统监控**：随时查看 CPU 占用、内存使用与实时上下行网速。

---

### 🔔 跨源消息通知中心
- **多平台统一聚合**：集中接收 **QQ、微信、飞书、钉钉、邮箱（Outlook / Thunderbird / IMAP）** 以及 **AI Agent / DSH 会话完成提醒**。
- **防打扰与精准唤起**：内置通知误报过滤与跨源弹窗去重，支持自定义弹窗位置/尺寸与指定来源正文预览；点击消息即可直接唤起对应客户端（支持为微信等应用配置专属唤起快捷键）。

---

### 📈 股票与基金盯盘 · 持仓账本 · AI 研报
- **全市场自选盯盘**：实时跟踪 **A 股、港股、美股与场外基金** 行情，支持涨跌幅异动提醒（默认 `3%` 阈值及个股自定义预警），列表流畅滚动且展开详情时保持选中项可见。
- **持仓账本与定投试算**：支持多笔买入、卖出、定投排期与导入持仓核对，自动模拟费率、单日盈亏估算与多币种分列展示。
- **隐私脱敏与本地加密**：金额和份额默认隐藏（点击眼睛图标可临时查看 30 秒，离开即隐藏），数据使用当前 Windows 账户的 **DPAPI** 加密保存。
- **个股研究报告**：支持配置研报 API，在详情页一键拉取查看个股研究报告。

---

### 📚 个人知识库收集（Local · Obsidian · AI）
- **双路径极速入库**：按 <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>K</kbd> 收集当前剪贴板内容，或**直接将文件、文字、截图拖拽到灵动岛**即可触发收集。
- **灵活的存储布局**：支持普通本地文件夹与 **Obsidian 仓库**（可沿用既有目录分类、统一放入收件箱或指定模板与附件目录）。
- **可选 AI 整理与自建服务**：默认纯本地离线归档；按需开启直连 OpenAI 兼容大模型（如 DeepSeek）自动分类摘要、MinerU 文档解析、面试整理模式，或通过自建知识服务（支持 SSH 隧道）同步管理。详见 [知识库设置与数据流向](deploy/knowledge/README.md)。

---

### 👀 桌面小形象与追视表情包
- **开箱即用的光标追视**：前往 **设置 → 外观与个性化 → 小形象 → 小形象表情包**，选择内置「**侧眸（10 张）**」即可体验随鼠标位置实时转向的追视小形象。
- **自由定制与导入**：支持直接选取本地图片（`PNG` / `JPG` / `WebP` / `BMP`）制作专属表情包，或导入 `.wisp` 追视包；支持「拉伸铺满 / 等比裁切铺满 / 完整居中」三种适配与自定义轮播间隔（设为 `0` 仅点击手动切换）。

---

### 🧩 Rhai 插件生态 & 自动更新
- **Rhai 脚本插件系统**：轻松编写自定义标签页，在 **设置 → 插件管理** 中选择 `manifest.json` 即可安装并支持热重载；随包附带可安装的计数器示例（`examples/plugin-counter`）与 [插件开发指南](docs/PLUGIN_DEV.md)。
- **标签页自由编排**：支持自定义默认打开页、隐藏不需要的标签页以及调整标签页排列顺序。
- **应用内自动更新与诊断**：支持检测并一键升级 GitHub Releases（及镜像源加速），并可一键导出运行与媒体诊断报告方便排障。

<br />

---

## 快速上手

> **运行环境**：64 位 Windows 10（1903 及以上）或 Windows 11。

1. **下载启动**：下载 [wisland-app.exe](https://github.com/qianlangzi/wisland-rs/releases/latest/download/wisland-app.exe) 或 [便携压缩包](https://github.com/qianlangzi/wisland-rs/releases/latest)，放入单独文件夹中双击运行。
2. **体验交互**：将鼠标移至**屏幕顶部中央**展开灵动岛，移开自动收起；在收起态滚动滚轮切换视图。
3. **右键设置**：右键系统托盘中的 Wisland 图标进入「设置」，自由配置吸附边缘、外观主题、歌词源、消息通知、知识库与插件。

### 默认快捷键

所有快捷键均可在设置中自定义：

| 快捷键 | 功能说明 |
| :--- | :--- |
| <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>I</kbd> | 展开或收起灵动岛 |
| <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>J</kbd> | 翻译当前剪贴板中的文字 |
| <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>V</kbd> | 打开剪贴板历史（全文搜索、图片预览与置顶） |
| <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>K</kbd> | 将剪贴板文字、图片或文件收集至知识库 |

<br />

## 详细规则与开发者文档

<details>
<summary><strong>📈 股票与基金持仓账本计算及隐私规则</strong></summary>

<br />

- 在 **股票 → 持仓账本 → 配置策略** 中输入代码或从自选选取：场外基金用六位代码，股票带市场前缀（如 `sh600000`、`hk00700`、`usAAPL`）。同一代码多笔交易自动合并，点击清单行可编辑。
- **导入持仓**：填写截至核对日的总成本和已确认份额；份额留空时按核对日起首个报价估算。后续买卖或定投请从核对日之后开始，请排除待确认订单并在分红/折算后按平台记录重新核对。应用不下单，也不会读取任何交易平台账户。
- **试算规则**：基于已公布净值或日线收盘价（股票最多拉取最近 640 根日线），每周/每月排期遇短月取月末、无报价顺延；每笔按输入费率扣费，基金份额四舍五入至两位，股票按六位小数模拟碎股。单日估算按上一报价日持有份额与最近两次报价差额计算，多币种分别展示，行情不全或报价日期不一致时不强制合计。
- **加密存储**：策略保存在 `data/investment_plans.json`，使用当前 Windows 账户的 DPAPI 加密（换机或换账户可能无法读取）；原账本单独保留，首次编辑保存后加密。行情请求仅向腾讯或东方财富发送标的代码，不发送金额、份额或日期。

</details>

<details>
<summary><strong>🗂️ 本地数据目录与联网说明</strong></summary>

<br />

| 路径 | 用途 |
| :--- | :--- |
| `config.json` | 应用配置与自选代码（完整配置项见 [config.example.json](config.example.json)） |
| `data/` | 剪贴板历史、本地表情包（`data/pet_packs/`）、加密持仓策略等本地数据 |
| `logs/` | 运行日志与媒体诊断信息（提交 Issue 附带前请检查是否含敏感信息） |

> 翻译、天气、歌词与行情功能需要联网查询外部服务，请避免使用翻译快捷键处理密码、密钥或其他敏感内容。

</details>

<details>
<summary><strong>🛠️ 从源码构建、工作区架构与质量检查</strong></summary>

<br />

### 构建要求
Windows x64 环境、Rust stable（MSVC 工具链）、Visual Studio C++ 生成工具与 Windows SDK：

```powershell
git clone https://github.com/qianlangzi/wisland-rs.git
cd wisland-rs
cargo build --release -p wisland-app
.\target\release\wisland-app.exe
```

### 工作区架构

| Crate | 职责 |
| :--- | :--- |
| `wisland-app` | 主程序入口、帧循环、输入分发、设置面板与各功能页面状态 |
| `wisland-core` | 岛体几何与弹簧物理、布局状态、主题色板与核心数据模型 |
| `wisland-render` | Direct2D / DirectComposition 与分层窗口液态玻璃渲染引擎 |
| `wisland-win32` | Win32 双窗口穿透、托盘、热键、OLE 拖放、SMTC 媒体、Clash 与系统监控 |
| `wisland-services` | 并行多源歌词、翻译、天气、股票/基金行情、通知、DSH、插件与自动更新 |
| `wisland-knowledge` | 本地知识收集、文件解析与 Obsidian / AI 整理管线 |
| `wisland-knowledge-server` | 可选的自建知识库后端服务 |
| `wisland-sdk` | 插件与扩展公共接口定义 |

### 开发检查与打包

```powershell
# 检查 Git 空白、全仓格式化、Clippy 警告并串行运行测试（避免原生桌面窗口互相干扰）
.\scripts\check.ps1

# 仅运行工作区测试
cargo test --workspace --locked -- --test-threads=1

# 构建 Release 便携包（输出至 dist/）
.\packaging\build-release.ps1
```

</details>

<br />

---

<div align="center">
  <sub>
    基于 <a href="https://github.com/AsamiAkito/wisland">AsamiAkito/wisland</a> 的设计灵感，使用 Rust、Win32 与 Direct2D 重写 · 采用 <a href="LICENSE">MIT License</a> 开源
  </sub>
</div>
