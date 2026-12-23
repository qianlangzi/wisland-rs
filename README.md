<h1 align="center"><img src="assets/logo.png" width="42" alt="" /> Wisland</h1>

<p align="center">
  <strong>Windows 桌面上的灵动岛</strong><br>
  平时贴在屏幕边缘，显示时间、歌词或网速。<br>
  鼠标移上去，就能切歌、开个番茄钟，或是翻译刚复制的那句话。
</p>

<p align="center">
  <a href="https://github.com/qianlangzi/wisland-rs/releases/latest/download/wisland-app.exe"><strong>下载 Windows 版（免安装）</strong></a>
  · <a href="https://github.com/qianlangzi/wisland-rs/releases">版本记录</a>
  · <a href="https://github.com/qianlangzi/wisland-rs/issues">反馈问题</a>
  · <a href="docs/PLUGIN_DEV.md">插件开发</a>
</p>

<p align="center">
  <img src="docs/images/home.png" width="682" alt="Wisland 主页，左侧是正在播放的歌曲，中间是 25 分钟专注倒计时，底部是常用应用" />
  <br>
  <sub>一边听歌，一边专注 25 分钟。底部的「＋」可以把常用应用加进来。</sub>
</p>

## 第一次用

适用于 64 位 Windows 10（1903 及以上）和 Windows 11。

1. 下载 [wisland-app.exe](https://github.com/qianlangzi/wisland-rs/releases/latest/download/wisland-app.exe)，放进一个单独的文件夹，双击运行。
2. 把鼠标移到**屏幕顶部中间**，灵动岛就会展开。移开鼠标，它会自动收起。
3. 在主页点 **25m** 开始专注，或点 **5m** 休息一会儿。收起后也能看到计时进度。

不习惯放在顶部？右键托盘里的 Wisland 图标，打开「设置」，把「吸附位置」改到左侧、右侧或底部。喜欢单击展开的话，关掉「悬停默认展开」就行。

## 小形象表情包

默认内置「原版表情」矢量动态预设。打开「设置 → 外观与个性化 → 小形象」，可随时在原版表情与本地自定义表情包之间切换，也支持直接选择本地图片（PNG / JPG / WebP / BMP）制作自己的表情包，或导入 `.wisp` 追视包。

本地表情包存放在 `data/pet_packs/` 下（每个子文件夹即一套表情），支持「拉伸铺满」「等比裁切铺满」「完整居中」三种适配方式；多图表情包默认每 10 秒轮播一张，点击小形象也会立即切换（将轮播间隔设为 0 可仅手动切换）。

## 平时怎么用

**看外文资料时**，复制一句话，按 `Ctrl + Alt + J` 就能看到译文。也可以在「翻译」页直接输入，按回车翻译。

**出门前**，打开「天气」看看下班时会不会下雨。点城市旁边的「＋」还能添加其他城市。

<p align="center">
  <a href="docs/images/translate.png"><img src="docs/images/translate.png" width="49%" alt="翻译页自动识别英文，显示简体中文译文和复制译文按钮" /></a>
  <a href="docs/images/weather.png"><img src="docs/images/weather.png" width="49%" alt="上海天气，包含分时降水概率和未来五天的气温范围" /></a>
  <br>
  <sub>以上截图来自 Wisland v0.1.5，点击可看大图。</sub>
</p>

**听歌时**，在主页就能暂停、切歌，前提是播放器支持 Windows 媒体控制。想调音量或屏幕亮度，打开「控制」页。部分显示器不支持调节亮度。

**下载大文件时**，在收起的灵动岛上滚动滚轮，切到「系统监控」，就能看到实时网速、CPU 和内存占用。

## 常用快捷键

| 默认快捷键 | 能做什么 |
| --- | --- |
| `Ctrl + Alt + I` | 展开或收起灵动岛 |
| `Ctrl + Alt + J` | 翻译刚复制的文字 |
| `Ctrl + Alt + V` | 找回之前复制的文字或截图，点一下重新复制，也可以置顶 |
| `Ctrl + Alt + K` | 把剪贴板里的文字、图片或文件收进知识库 |

快捷键都可以在设置里改。到「设置 → 知识收集」选择普通文件夹或 Obsidian 仓库。可以沿用自己的分类、统一放入收件箱，或使用独立目录。默认仅在本机收集。需要 AI 整理时，可直连兼容 OpenAI 的模型接口，也可连接自建知识服务。详见[知识库设置与数据流向](deploy/knowledge/README.md)。

## 股票和基金策略

在「股票 → 持仓账本 → + 建策略」选择自选股、刚查询的基金，或直接输入代码。场外基金用六位代码，股票加市场前缀，例如 `sh600000`、`hk00700`、`usAAPL`。选择单次买入、每个报价日、每周或每月，填入金额、起始日和费率。保存后自动进入「基金盯盘」，同一代码合并显示，点击可看明细。点账本中的策略可修改、设置截止日或删除。修改会重算整个区间。

已有持仓可选「实际持仓」，一次填写截至核对日的总成本和已确认份额，后续定投从核对日之后开始。请排除待确认订单。应用不下单，也不会读取支付宝账户。实际扣款、赎回、分红或份额变动后，请按平台记录重新核对。

试算采用已公布净值或日线收盘价，按标的币种计算。周、月从起始日排期，月末遇短月取月末，无报价顺延，多期重叠只计一次。每笔按输入费率扣费，基金份额四舍五入至两位，股票按六位小数模拟碎股，不计整手限制和额外税费。股票最多查询最近 640 根日线。打开账本或盯盘时按需刷新，每五分钟更新，可手动刷新。请看每行的报价日期，试算盈亏与平台实际成交可能有差异。

金额和份额默认隐藏，点击「显示 30 秒」可临时查看。建策略、编辑、确认和主动打开原账本时能看到输入值。新策略保存在 `data/investment_plans.json`，用当前 Windows 账户的 DPAPI 加密，换机或换账户可能无法读取。行情查询会向腾讯或东方财富发送标的代码，不发送持仓金额、份额或计划日期。原账本单独保留，首次编辑保存后加密。

## 数据存在哪里

设置保存在 `config.json`，剪贴板历史等本地数据在 `data/`，诊断日志在 `logs/`。反馈问题时，请先检查附件里有没有私人内容或密钥。

翻译会把原文发送给在线翻译服务。天气、歌词和行情也需要联网。请避免用翻译快捷键处理密码或其他敏感信息。

## 开发与扩展

想加一个自己的标签页，可以从 [插件开发指南](docs/PLUGIN_DEV.md) 开始。写好 Rhai 脚本后，在「设置 → 插件管理」里选择插件的 `manifest.json`。改完脚本可以直接重新加载。

<details>
<summary>从源码构建 Wisland</summary>

在 Windows x64 上安装 Rust stable（MSVC 工具链）、Visual Studio C++ 生成工具和 Windows SDK，然后在 PowerShell 中构建并启动应用。

```powershell
git clone https://github.com/qianlangzi/wisland-rs.git
cd wisland-rs
cargo build --release -p wisland-app
.\target\release\wisland-app.exe
```

运行工作区测试

```powershell
cargo test --workspace -- --test-threads=1
```

[打包脚本](packaging/build-release.ps1) 会先关闭正在运行的 Wisland，再将发布包写入 `dist/`。默认配置见 [config.example.json](config.example.json)。

</details>

---

Wisland 基于 [AsamiAkito/wisland](https://github.com/AsamiAkito/wisland) 的设计，用 Rust、Win32 和 Direct2D 重写。采用 [MIT 许可证](LICENSE)。
