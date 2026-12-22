<p align="center">
  <img src="src-tauri/icons/logo.png" width="150" alt="ClipFlow" />
</p>

<h1 align="center">ClipFlow</h1>

<p align="center">局域网内的剪贴板与文件同步工具 · 无需账号 · 数据不过公网</p>

<p align="center">
  <img alt="platform" src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-0078D6" />
  <img alt="tauri" src="https://img.shields.io/badge/Tauri-2-24C8DB" />
  <img alt="vue" src="https://img.shields.io/badge/Vue-3-42B883" />
  <img alt="license" src="https://img.shields.io/badge/license-MIT-blue" />
</p>

ClipFlow 让同一局域网内的两台 Windows 电脑像共用一块剪贴板：复制文字或图片会自动同步到已配对设备，也可以把文件拖进窗口直接发到对方电脑。所有连接都是点对点直连（TCP + 双向 TLS），不经过任何服务器。

## 功能

- **设备配对**：手动输入 IP 或局域网自动发现，双向证书校验 + 安全码人工核对，配对后固定证书指纹
- **文字同步**：基于 `WM_CLIPBOARDUPDATE` 原生监听，带事件去重，避免循环同步；再次复制相同内容仍会同步
- **图片同步**：支持普通复制与截图工具（含延迟渲染、仅提供 `CF_BITMAP` 的场景）
- **文件分享**：拖放或选择文件/文件夹发送（文件夹递归展开并还原目录结构）；默认接收方确认并选择目录后才传输，分块校验 BLAKE3 后落盘；可在设置中指定默认保存位置，之后收到的文件自动保存
- **历史记录**：文字与图片均持久化保存，分页浏览，可点击重新复制；图片带缩略图并可点击放大查看，条数上限可调
- **设备别名**：为本机视角的设备改名，历史、文件、消息中统一显示
- **传输控制**：文件传输显示进度与速度，可随时取消，取消后自动清理临时文件；设置页可修改缓存目录并一键清理缓存（含剪贴板历史）
- **系统通知**：收到文字、图片或文件保存完成时提醒，可在设置中关闭
- **开机启动**：登录 Windows 后自动运行，设置页一键开关
- **自动更新**：从 GitHub Releases 检查并安装新版本
- **本地化**：托盘常驻，菜单可开关同步/通知并查看已连接设备；关闭窗口最小化到托盘；本地日志，无云端依赖

## 快速开始

1. 从 [Releases](https://github.com/zmler/clip-flow/releases) 下载 `ClipFlow_x64-setup.exe` 并安装（两台电脑都需要）
2. 首次启动允许 Windows 防火墙访问**专用网络**（TCP `38671`、UDP `38672`）
3. 在首页手动填写对方 IPv4 与端口 `38671` 发起连接；对方会收到配对请求
4. 双方核对界面上的安全码一致后接受配对
5. 直接复制文字/图片，或把文件拖入「文件分享」页发送

> 自动发现依赖 UDP 广播，部分企业网络或开启了 AP 隔离的路由器会拦截；此时使用手动 IP 连接即可。

## 构建

环境要求：Windows 10/11 x64、Node.js 20+、Rust stable（MSVC 工具链）、VS 2022 Build Tools。

```bash
npm install
npm run tauri dev      # 开发运行
npm run tauri build    # 生成安装包（NSIS + MSI）
```

安装包输出在 `src-tauri/target/release/bundle/`。

发布带自动更新的安装包时需要签名私钥（不要提交到仓库）：

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY = "C:\path\to\updater.key"
npm run tauri build
```

构建会生成安装包对应的 `.sig` 签名文件；将安装包、`.sig` 与 `latest.json` 一起上传到 GitHub Release，客户端即可检查更新。

## 技术栈

- 桌面壳：Tauri 2（Rust）
- 前端：Vue 3 + TypeScript + Vite + Pinia
- 网络：Tokio，TCP 长度前缀帧，UDP 发现
- 安全：rustls 双向 TLS，证书指纹固定
- 剪贴板：arboard + Windows 原生剪贴板监听
- 完整性：BLAKE3；日志：tracing

## 项目结构

```
src/                     前端（views / stores / api / styles）
src-tauri/src/
  app/                   启动、托盘、日志、全局状态
  commands/              Tauri 命令
  network/               连接、帧、发现、服务端
  security/              TLS 证书与指纹
  device/                设备与可信列表
  sync/                  剪贴板监听、文字/图片同步、历史
  sharing/               文件分享与分块传输
  storage/               本地配置
docs/                    产品需求文档
.trae/rules/             开发规则与约束
```

## 协议概要

- 端口：TCP `38671`（控制、剪贴板、文件数据），UDP `38672`（发现广播）
- 帧格式：`[4B 大端 header 长度][JSON header][4B 载荷长度][二进制载荷]`
- 消息：`hello / hello_ack`、`pair_request / pair_accept / pair_reject`、`heartbeat`、`clipboard.text`、`clipboard.image`、`share.offer / share.accept / share.reject`、`file_chunk`、`transfer.complete`、`error`
- 未配对连接不会注册为设备，也不会处理任何同步或分享消息

## 隐私与安全

- 仅在局域网内点对点传输，不需要账号，不经过中继或云端
- 双向 TLS 校验 + 证书指纹固定，设备 ID 与指纹不一致会被拒绝
- 剪贴板历史持久化保存在本机 `%APPDATA%\com.clipflow.desktop\history`（文字与图片原图），可在设置中调整条数上限或一键清空；日志不记录剪贴板正文
- 配置文件位于 `%APPDATA%\com.clipflow.desktop`，日志位于 `%LOCALAPPDATA%\com.clipflow.desktop\logs`

## 已知限制

- 目前仅支持 Windows 10/11 x64
- 支持文件与文件夹分享（文件夹递归展开，按相对路径还原目录结构），不支持断点续传、公网/NAT 穿透
- 单次最多 200 个文件，文件大小仅受目标磁盘剩余空间限制（传输前预检），图片上限 20 MiB
- 不提供文件右键（资源管理器）分享

## 路线图

- 更多设置项与主题
- 跨平台支持（macOS / Linux）

## 贡献

欢迎提交 Issue 与 Pull Request。提交前请先阅读 [开发规则](.trae/rules/project_rules.md)，保持现有技术栈与目录边界。

## License

[MIT](LICENSE) © 2026 zmler
