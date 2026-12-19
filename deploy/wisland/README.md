# Wisland · 1Panel 发版手册

日常发版只需向 1Panel 上传一个 ZIP。服务通过 Docker Compose 部署，不依赖 1Panel 的 OpenResty 网站模块。面板操作入口为「文件」和「容器」，无需登录 SSH。文件路径框和收藏夹可用于快速进入发版目录，见 [1Panel 文件管理功能说明](https://1panel.cn/blog/ai-terminal-agent-skills-wechat-v2-1-6.html)。

## 发布下一个版本

1. 在 Windows 的项目里提高 Cargo.toml 的版本号并同步 Cargo.lock，例如从 0.1.6 升到 0.1.7。在装有项目编译环境的电脑上双击 `packaging\build-1panel.cmd`。如果开发者已经提供了新版本的 1Panel 发布包，直接从下一步开始。
2. 进入 1Panel「文件」，把下面的绝对路径粘贴到路径栏，建议收藏。上传 `dist\1panel\wisland-rs-v0.1.7-windows-x86_64.zip`，保留文件名，不用解压，也不用编辑 JSON。

   `/opt/1panel/docker/compose/wisland/inbox/`

3. 等待约 5–15 秒，打开下面的文件并刷新，核对文件名和版本。状态 `published` 表示发布成功，`ready` 表示服务已启动，`rejected` 和 `error` 的说明见 message。也可以在「容器」中查看 `wisland-publisher` 的日志。

   `/opt/1panel/docker/compose/wisland/status/result.json`

4. 打开[在线版本清单](http://8.160.161.158/wisland/latest.json)，确认 payload 里的版本号。使用已接入镜像的旧版客户端点“检查更新”验证。新版本号必须更高。已经公开的版本不覆盖，出错时把修正版编成更高版本再发布。

**不要把个人 config.json、用户数据、密钥或调试文件上传到 inbox。** 发布包只包含根目录 wisland-app.exe、config.example.json 和 assets/wisland.ico。单个 ZIP 和解压后总大小均不能超过 128 MiB。压缩包名字、内置版本和 Windows x64 程序头必须匹配。若有文件权限报错，在面板里将上传的 ZIP 设为 644，不要改变 private 的权限。请只给可信发布者写入 inbox 的权限，上传到此处的合格包会被自动签名。

## 目录与日常维护

根目录为 `/opt/1panel/docker/compose/wisland/`。本手册也保存在该目录。

| 目录或文件 | 用途 |
|---|---|
| inbox/ | 上传入口。成功后可清理已发布的输入 ZIP，不影响线上文件。 |
| status/result.json | 最近一次发布状态和错误信息，供 1Panel 查看。 |
| public/wisland/releases/ | 线上版本目录，按版本保留 EXE 和 ZIP。不要删除最新版本。 |
| public/wisland/latest.json | 自动生成的 Ed25519 签名清单，不要手改。 |
| private/release.pem | 更新签名私钥。请安全离线备份，禁止公开、替换或打包。丢失后原客户端无法信任新签名。 |
| private/nginx.before-wisland | 接入前的入口配置备份。不要直接覆盖后续其他站点变更。 |
| docker-compose.yml、nginx.conf、publish.py | 服务配置，常规发版不用修改。 |
| edge.conf | 现有入口 Nginx 的路径转发片段，已接入 /srv/m-lab/nginx.conf。 |

在 1Panel「容器」里可查看和重启 `wisland-downloads` 与 `wisland-publisher`。前者只读公开目录，后者无网络接口，负责校验、签名及最后切换版本清单。发布失败时已正常上线的版本继续可用。手动删除新版清单不会安全回滚，应用只接受更高版本。

如需重建编排，先备份整个目录并确认私钥及文件权限完好。在 1Panel 的容器编排中从现有文件导入 `/opt/1panel/docker/compose/wisland/docker-compose.yml`，项目名使用 `wisland`，不要重复启动同名容器。依赖 Docker 网络 `m-lab_default`，下载服务内部地址为 `wisland-downloads:8080`。这套编排由 SSH 创建，面板版本不同，外部编排的编辑入口可能不同。日常发版不需要导入或重建。

## 客户端与官网

- 此次服务器版为 v0.1.6。旧版只知道 GitHub，第一次需要安装这次生成的 EXE。GitHub 上另有一个同名 v0.1.6，两个构建的哈希不一致。已安装 GitHub 版的用户也需要手动替换一次，本次没有改动 GitHub Release。
- 服务器版 EXE 的 SHA-256 为 `86C693917419C48141C8B006FF31B3B0DC3FCE5C817155C63B0FF0D3719BFA19`，ZIP 为 `78455B16DCA3C69195B3DEFC523FA77FBFA2DE1570E41255C05C7FED323B62CB`。后续需要同时发布到 GitHub 时，请把同一 ZIP 里的原始 EXE 作为 wisland-app.exe 上传到 GitHub Release，无需再次编译。
- 当前使用 IP 和 HTTP，适合应用内通过内置公钥验签后下载。浏览器直接下载不会代替客户端验签，首次分发优先使用本地构建包，或通过可信渠道另行提供 SHA-256。分享截图前请隐藏管理口令。
- 默认并行查询服务器和 GitHub。同版本且没有大小或哈希冲突时，比较两边传回前 128 KiB 的用时，用较快的连接继续传输。失败或哈希不匹配时改用另一份相同版本。仅服务器发布的版本不会回退到旧版 GitHub 文件。
- 在“设置 → 系统与控制”可修改更新镜像地址。GitHub 仓库留空表示仅使用镜像，镜像留空表示仅使用 GitHub。两项留空关闭检查。自定义 GitHub 仓库不混用官方镜像。
- 官网预留独立路径。当前网站根路径保持原状，下载入口只使用 `/wisland/`。未来官网可让 HTTPS 域名的 `/wisland/` 转发到同一个下载容器，保留现有 IP 路径供旧客户端访问。不要把整个编排目录或 private 映射到网站。
- 升级原有 m-lab 站点时请保留 `edge.conf` 对应的路径转发规则和共享网络。更换入口后重新检查版本清单、文件下载及根站点。
