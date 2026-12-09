# ClipFlow 项目规则

## 需求依据
唯一依据：`ClipFlow_产品需求与AI开发说明_v1.0.docx`。范围、协议字段、阶段验收均以该文档为准；文档未定义处取简单、安全、可维护方案，并在 README 记录决策。

## 技术栈（固定，不替换）
- 桌面：Tauri 2；前端：Vue 3 + TypeScript + Vite + Pinia。
- Rust：Tokio（网络/后台任务）、Serde + serde_json、长度前缀帧、blake3、tracing + tracing-subscriber。
- 剪贴板：arboard 负责读写，监听必须走 Windows 原生 `AddClipboardFormatListener / WM_CLIPBOARDUPDATE`，不做高频轮询。
- 传输安全：rustls / tokio-rustls，配对后固定证书指纹或公钥。
- Windows 10/11 x64 优先；平台相关代码集中在适配层，为 macOS/Linux 预留。

## 范围红线
- v1.0 闭环：配对 → 文字/图片双向自动同步 → 拖放窗口分享文件 → 接收方手动下载保存。右键菜单为 P1 增强。
- 不做：公网/NAT/中继/云端/账号体系、手机端与 Web 端、文件夹递归分享、断点续传、群组、权限后台。
- 文件分享与剪贴板同步是两条独立流程，禁止把文件分享实现成"复制路径到剪贴板"。
- 文件接收必须由用户点击下载并选择目录；禁止自动保存、自动打开、自动写入系统剪贴板。
- 手动输入 IP:端口连接是 P0；UDP 自动发现仅为辅助，发现失败不得阻塞手动连接。
- 剪贴板写入必须带来源标记 + event_id 去重防循环；用户再次主动复制相同内容仍需作为新事件同步（不能只按 Hash 永久屏蔽）。
- 默认不持久化剪贴板内容；日志禁止记录完整文字/图片/文件正文。
- 任何阶段不得用 UI 假数据代替真实网络、真实剪贴板、真实文件传输来验收。

## 网络约定
- TCP 服务端 `0.0.0.0:38671`（控制消息 + 剪贴板 + 文件传输），UDP 发现 `38672`。
- 帧格式：`[4B 大端 header_len][JSON header][4B payload_len][binary payload]`；大文件数据与剪贴板事件分离调度，不得互相阻塞。
- 消息类型：hello / hello_ack、pair_request / pair_accept、heartbeat、clipboard.text、clipboard.image、share.offer / accept / reject / download_request / file_chunk / complete / error。
- 分享流程：offer 只发清单（文件名、大小、Hash、分享 ID），收到 download_request 后才传字节；接收端写临时文件 → 校验 BLAKE3 → 移动到用户目录。
- 多网卡：枚举并展示全部 IPv4，监听所有接口，发现报文经各有效接口发送；连接失败时轮询已保存的其他地址。
- 限制（可配置）：文字 5 MiB、图片 20 MiB、单文件 2 GiB、单次最多 20 个文件；超限提示并跳过，不得崩溃。

## 目录结构约束
`src/{components,views,stores,api}`；`src-tauri/src/{commands,app,clipboard,network,device,sync,sharing,storage,security}`。新增模块须落入既有边界，不随意新建顶层目录。

## UI 规范（视觉基线参考 demo.jpg、demo1.jpg）
- 整体：深色现代桌面工具，克制、低饱和、无重阴影；侧栏 + 内容区两栏布局。
- 色板：页面底 `#1A1A1E`，侧栏 `#202024`，卡片 `#26262B`，悬停/选中 `#2E2E34`，边框 `rgba(255,255,255,.06)`。
- 强调色：紫 `#7C5CFC`（侧栏选中项为实心紫胶囊、白字）；图标底色可沿用紫红→蓝绿渐变区分条目类型。
- 文字：主 `#EDEDF0`，次 `#9A9AA3`，弱 `#6E6E76`；标题 14px/600，正文 13px，元信息 11–12px，纯数字与 Hash 用等宽字体。
- 形状：卡片圆角 12–16px，搜索框/标签为全胶囊，chip 用小号紫底浅紫字。
- 条目卡片：左侧序号方块 + 类型图标方块，中部内容，右上角时间/状态，底部一行小字图标操作（Copy / Delete / Preview）。
- 状态必须一眼可辨：在线/离线、同步开/关、传输进度与速度、成功/失败。
- 过渡 150–200ms；首版不做复杂动画，不增加文档第 8 节之外的页面。

## 开发方式
按 `P0-1 工程骨架 → P0-2 网络基础 → P0-3 设备配对 → P0-4 文字同步 → P0-5 图片同步 → P0-6 文件分享 → P1-1 右键菜单 → P1-2 完善` 推进；每阶段先列计划与涉及文件，再实现、格式化、编译、按文档第 10/11 节验收，通过后才进入下一阶段。涉及 Windows 原生 API 或 Tauri 插件时先核对当前版本官方文档，不猜 API。
