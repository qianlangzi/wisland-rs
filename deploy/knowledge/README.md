# Wisland Rust 知识服务

桌面端负责收集、去重、轮询和写入 Obsidian。服务只接收主动投递的材料和附带说明，使用独立 SQLite 队列。它不会挂载 Vault。客户端写入成功并回执后，服务会清空该任务的原件、说明和结果字段。回执前请保留服务数据。取消不能撤回已发给模型的内容。

| 场景 | 服务位置 | Wisland 设置 → 知识 |
| --- | --- | --- |
| 只想收集，暂时不用模型 | 无 | 关闭自动上传，右键可逐条提交 |
| 无服务器 | Windows 本机 | 关闭 SSH，API 地址填 `http://127.0.0.1:18768` |
| 有服务器，无域名 | Linux 服务器 | 开启 SSH，填写主机、用户、私钥及 SSH 端口。远端 API 端口填 8767，电脑转发端口可用 18767 |
| 有域名 | Linux 服务器 | 将 HTTPS 反向代理指向服务器上的 `127.0.0.1:8767`，关闭 SSH，填写 HTTPS 基址 |

访问令牌的值与服务的 `KNOWLEDGE_TOKEN` 相同。它和模型密钥各自独立。只用环回 HTTP 或 HTTPS。开启 SSH 时将忽略直连地址，SSH 只负责端口转发。多个客户端在同一电脑运行时应使用不同的本地转发端口。原整合版后台默认远端端口为 8766。

## Windows 本机

解压 Windows 包，在有写入权限的目录运行。把 `service.env.example` 复制成 `service.env`，每行填入一个 `名称=值`，不要加引号。令牌请使用至少 24 个字符的随机值。运行下列 PowerShell 命令，窗口关闭后服务停止。

```powershell
.\start-local.ps1
```

也可直接设置进程环境变量后运行 `wisland-knowledge-server.exe`。模型服务需要兼容 `/chat/completions`，基址按提供方要求填写，常见形式是 `http://127.0.0.1:11434/v1`。本机已有模型服务时填实际模型名。使用云模型时请填 HTTPS 基址、模型名和模型密钥，材料预览会发给提供方。服务没有内置模型。模型不能处理图片时截图和视频需要更换支持视觉输入的模型。纯本地模型依然会为用户投递的网页链接尝试读取公开网页。

## Linux x86_64 服务器

解压 Linux 包。包内为静态 Rust 二进制、systemd 单元和配置模板。服务器预装 FFmpeg 后可抽取音视频预览。操作前确认 8767 空闲，已有部署请先备份配置。首次安装可执行以下命令。

```sh
sudo install -d -m 755 /opt/wisland-knowledge-rs
sudo install -m 755 wisland-knowledge-server /opt/wisland-knowledge-rs/
sudo install -m 644 wisland-knowledge-rs.service /etc/systemd/system/
sudo install -m 600 service.env.example /opt/wisland-knowledge-rs/service.env
sudoedit /opt/wisland-knowledge-rs/service.env
sudo systemctl daemon-reload
sudo systemctl enable --now wisland-knowledge-rs
sudo systemctl is-active wisland-knowledge-rs
```

配置文件里填写模型与令牌。沿用旧 DeepSeek 配置时仅需 `DEEPSEEK_API_KEY`、`DEEPSEEK_MODEL` 和 `KNOWLEDGE_TOKEN` 三项，去掉所有 `KNOWLEDGE_LLM_*` 行。单元使用动态用户和独立目录 `/var/lib/wisland-knowledge-rs`。每个库只运行一个实例。反代需允许 256 MiB 请求体和足够的上传时间，不要记录请求查询参数中的文件名。请勿直接暴露 HTTP 端口。

## Docker 或 1Panel

解压 Linux x86_64 部署包，在解压目录准备好 `service.env`，使用 `docker compose up -d --build`。构建时会安装 FFmpeg。Compose 和 systemd 使用相同的主机端口，请二选一。配置和数据卷独立于原 Python 服务。

## 验证、切换与回退

先检查设置页的 Obsidian 根目录包含 `.obsidian`。等待旧服务的进行中任务结束，再切换服务。不同后台不共享任务 ID 和队列。首次连接或更换地址时，尚未发送的旧材料会留在本机。修改 SSH 端口后请先保存，等待新转发生效再检查连接。健康检查只检查 API、令牌和本地仓库目录，不会调用模型。正式投递前可使用临时仓库和测试材料验证摘要及链接。

回退时切回原地址或原 SSH 远端端口 8766。确认 Rust 服务没有未完成任务再运行 `sudo systemctl disable --now wisland-knowledge-rs`。不要删除队列目录。

## 轻量索引的范围

- 客户端默认发送上限 256 MiB。API v4 默认使用 `index`，每次最多读取 16000 字。文字、文档和链接可在上传前右键切换到 `deep`，正文上限提高到 64000 字。受预览和格式限制，不能保证覆盖全文。桌面端始终保留原件。
- 模型连接失败、限流及临时服务错误会在约 20、40、80 秒后重试，最多四次尝试。已取消的任务不能被迟到的结果恢复。服务每小时清理一次超过 30 天未确认的原件和结果，处理中的任务除外。活跃队列重新同步时可从本机副本再次提交过期任务。
- DOCX、PPTX、XLSX 读取 Office XML 文本，最多 60 个条目、8 MiB 解压文本。PDF 读取 32 MiB 以内的文字层。旧版 PPT、DOC、扫描 PDF 等无法提取正文时只存来源，不生成推测摘要。
- 链接读取不需登录的公开静态文本，限制为默认端口、公开 IPv4 和 2 MiB，不执行脚本或跟随跳转。无法读取时保留原链接。
- 截图转为缩略图。录屏通过 FFmpeg 读取开头 60 秒内最多 5 帧，不转写视频音轨。音频预览最长 90 秒，需配置相同模型基址下的 `KNOWLEDGE_SPEECH_MODEL`。可使用 `KNOWLEDGE_FFMPEG` 指定可执行文件的绝对路径。
- 面试模式会提取问题并拆分笔记。没有有效题目时只保留来源。索引列出每份材料的主笔记，同材料的其他问题与主笔记互链。普通模式按分类写入，原件位于 `05 Resources/Attachments`。
