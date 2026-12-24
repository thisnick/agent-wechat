# Agent WeChat

[English](README.md) | 简体中文

**面向桌面端、AI 智能体与自动化的开源微信替代客户端。**

以原生桌面应用、命令行（CLI）、HTTP API 或 AI 智能体的方式使用微信，无需运行官方微信客户端。基于官方 Linux 版微信实现，Agent WeChat 致力于将完整的微信客户端能力带到桌面端、CLI、API 与你的 AI 智能体。

[快速上手](#快速上手) · [为什么选择 Agent WeChat](#为什么选择-agent-wechat) · [功能支持](#功能支持) · [OpenClaw](#openclaw) · [文档](https://thisnick.github.io/agent-wechat/zh-cn/) · [下载](https://github.com/thisnick/agent-wechat/releases)

> [!WARNING]
> **风险提示与免责声明**
>
> - **非官方声明：** Agent WeChat 为独立开源项目，与腾讯或微信无任何隶属、合作、授权或背书关系。
> - **账号与风控风险：** 通过非官方协议客户端接入微信可能违反微信相关服务协议，存在触发安全风控、功能受限乃至账号永久封禁的风险。请充分了解相关风险后再行使用，切勿在无法承受风险的情况下用于主力或重要账号。
> - **适用范围与严禁滥用：** 本项目仅用于个人合理使用、互操作性探索及技术学习研究。**严禁**将本项目或其底层协议库用于批量群发/垃圾信息、诈骗、冒充他人、违规抓取数据、自动化养号、非法商业化云控/外挂或其他任何黑灰产及违法违规活动。
> - **责任自负：** 作者及贡献者不对因使用、修改或滥用本软件导致的任何账号损失、数据损失或法律责任承担任何担保或赔偿义务；使用者及下游集成方须自行遵守所在司法辖区的法律法规与相关平台规则。

## 效果演示

https://github.com/user-attachments/assets/62a60a63-18c3-40c0-a450-31c80e4d6070

官方微信客户端与 Agent WeChat 实时对话演示。

![Agent WeChat 桌面端展示引用回复与图片收发；其他会话已模糊处理](docs/public/demo/desktop.jpg)

## 为什么选择 Agent WeChat

- **无需官方客户端，无 RPA。** 使用 Rust 直接与微信通信——不依赖界面模拟点击、无障碍抓取、VNC 容器，也不做易随版本更新失效的 Windows DLL/内存注入。
- **完整的微信账号 API 与 CLI 能力。** 端到端覆盖日常微信功能：私聊、群聊、原图与原视频、语音消息、微信视频号、表情、语音与视频通话、朋友圈、收藏、转账与好友隐私设置。
- **面向自动化的功能对等。** 桌面应用、`wx` CLI、HTTP/WebSocket API 与 OpenClaw 插件共享同一套后端，并为脚本和智能体提供更精细的控制能力（JSON CLI、事件流、限定范围 API 令牌、无头媒体通话、离线 Profile 读取）。
- **兼容官方 Linux Profile。** 可在官方应用关闭时直接读写受支持的 Linux 版微信 Profile，也可完全独立运行。
- **可嵌入 Rust、WebAssembly 与 Node.js。** 需要底层完全控制权？纯 Rust 实现、兼容 `wasm32` 的 `wechat-protocol` 库无需运行 Daemon，即可直接用于 Node.js/WebAssembly 或你自己的原生应用。

## 快速上手

### 桌面应用

1. 从 [GitHub Releases](https://github.com/thisnick/agent-wechat/releases) 下载安装包（内置界面、`wx` CLI 与 FFmpeg）。
2. 选择 **使用此设备** 运行本地 Hub，或选择 **连接到其他 Hub**。
3. 添加微信 Profile 并在手机上确认登录。

详见[桌面端指南](https://thisnick.github.io/agent-wechat/zh-cn/start/desktop/)与[平台验收状态](RELEASING.md#platform-release-candidate-acceptance)。

### CLI 与 HTTP API

```bash
npm install -g --allow-scripts=@agent-wechat/cli @agent-wechat/cli
wx serve
```

在第二个终端中登录（如需接管已备份且已关闭的 Linux 版微信官方 Profile，请加上 `--official`）：

```bash
wx auth login
wx chats list
wx messages send CHAT_ID --text "Hello from wx"
wx moments list --limit 10
wx favorites list --limit 10
wx events --watch
```

详见[其他安装方式](https://thisnick.github.io/agent-wechat/zh-cn/start/install/)（pnpm、独立二进制、Docker）、[CLI 用法](https://thisnick.github.io/agent-wechat/zh-cn/use/read/)、[HTTP API](https://thisnick.github.io/agent-wechat/zh-cn/api/overview/) 与[服务端部署](https://thisnick.github.io/agent-wechat/zh-cn/start/run/)。如需语音和视频处理，请在 Daemon 主机安装 FFmpeg。

### OpenClaw

安装官方插件，将 AI 智能体接入微信：

```bash
openclaw plugins install @agent-wechat/agent-wechat
```

按照 [OpenClaw 安装指南](https://thisnick.github.io/agent-wechat/zh-cn/start/openclaw/)选择账号并配置私聊/群聊白名单（默认禁用）。智能体可直接使用多模态文本、视觉图片、语音转写与原生语音回复、视频/文件附件、表情、语音通话、`@` 提醒门控，以及 19 个结构化工具（`wechat_history`、`wechat_search`、`wechat_media`、`wechat_forward`、`wechat_contacts`、`wechat_stickers`、`wechat_call`、可选的 `wechat_archive_*` 等）。详见[智能体工具](https://thisnick.github.io/agent-wechat/zh-cn/openclaw/tools/)与[访问策略](https://thisnick.github.io/agent-wechat/zh-cn/openclaw/access/)。

## 功能支持

| 领域 | 支持能力 |
| --- | --- |
| **消息与富媒体内容** | 私聊与群聊；文本、引用回复、`@` 提醒、链接/音乐卡片、名片、位置、接龙、拍一拍、撤回、公众号文章转 Markdown、企业微信媒体，以及逐条/合并转发（1–100 条消息或聊天记录）。 |
| **媒体与视频号** | 压缩或原画质图片（支持超长截图）与视频；文件；原生 SILK 语音消息（支持播放超 60 秒语音）；聊天/朋友圈/收藏内联 HTTP Range 流式播放视频与视频号；自动下载缓存。 |
| **语音与视频通话** | 在桌面应用（预览、画中画、分屏聊天）与 `wx calls` 中拨打和接听一对一及群语音/视频通话；通过 `wx calls session` 与通话 WebSocket 运行无头合成/文件通话；OpenClaw 语音通话。 |
| **朋友圈与收藏** | 浏览时间线与相册、带可见范围发布动态、点赞/评论/回复及下载媒体；创建和编辑富文本收藏笔记（支持最大 200 MiB 附件）、管理标签与导出媒体。 |
| **联系人、群聊与表情** | 好友申请、备注、标签、星标/黑名单、单聊朋友圈权限；建群/成员/群设置管理；置顶、消息免打扰与折叠的群聊；动态自定义表情与免费官方表情包。 |
| **转账与红包** | 原位追踪转账与红包状态更新；收款或退回待处理转账，查看或拆开普通红包。 |
| **官方 Linux Profile** | 在官方客户端关闭时直接读写受支持的 Linux 版微信 Profile（同一时间单一写入者），以及无需 Daemon 或联网的 `wx profiles` 离线读取。 |

搜索范围覆盖本地已存储历史；不支持付费表情包；OpenClaw 通话仅支持语音。各功能的详细边界与限制请查阅[完整文档](https://thisnick.github.io/agent-wechat/zh-cn/)。

## 架构与库

```mermaid
flowchart LR
  Desktop[桌面与 Web 应用] --> API[HTTP、SSE 与通话 WS]
  CLI[wx CLI] --> API
  Agents[OpenClaw 与自定义脚本] --> API
  subgraph Host[你的设备或服务器]
    API --> Daemon[Rust Daemon / wechat-hub]
    Daemon --> Profile[(微信 Profile)]
    Daemon --> Store[(凭据、任务与事件)]
  end
  Custom[Rust / Node.js WASM 应用] --> Crates[wechat-protocol 等已发布库]
  Daemon --> Crates
  Crates <--> WeChat[微信服务器]
```

希望跳过 Daemon 直接基于协议开发？可使用发布在 [crates.io](https://crates.io/crates/wechat-protocol) 上的底层库：

- **`wechat-protocol`** —— 异步、纯 Rust 实现（无 OpenSSL 依赖），支持编译到 **`wasm32-unknown-unknown`** 并提供可插拔传输层，可直接在 **Node.js / WebAssembly** 或原生应用中运行。
- **`wechat-profile`、`wechat-calls`、`wechat-media`、`wechat-platform`** —— 官方 Linux Profile 读写、通话会话/Opus/PCM 与媒体/表情处理库。
- **`wechat-hub`** —— 将完整的 `wx serve` 后端直接嵌入你自己的 Rust 可执行文件。

详见[架构指南](https://thisnick.github.io/agent-wechat/zh-cn/how-it-works/architecture/)与[使用 Rust 库](https://thisnick.github.io/agent-wechat/zh-cn/api/rust/)。

## 基于 Agent WeChat 构建

- [LiteTalk（小而美）](https://github.com/teest114514/LiteTalk) —— SwiftUI iPhone 客户端，直连微信，无需常驻 Hub。
- [whochats](https://github.com/bbkingisking/whochats) —— 基于 Agent WeChat 后端的 Rust/GPUI 轻量桌面客户端。

## 无需账号即可体验

使用内置模拟器的合成会话与媒体在本地预览客户端界面：

```bash
pnpm install --frozen-lockfile
pnpm client:dev
```

正在使用 Agent WeChat？欢迎在[讨论区分享你的项目](https://github.com/thisnick/agent-wechat/discussions/954)，或参与[用途投票](https://github.com/thisnick/agent-wechat/discussions/955)与[部署方式投票](https://github.com/thisnick/agent-wechat/discussions/956)（本软件不收集任何遥测数据）。参与贡献请查阅 [AGENTS.md](AGENTS.md) 与[源码构建指南](https://thisnick.github.io/agent-wechat/zh-cn/contribute/build/)；演示脚本位于 [docs/demo/video](docs/demo/video/README.md) 与 [docs/demo/gallery](docs/demo/gallery/README.md)。

## 贡献者

<a href="https://github.com/thisnick/agent-wechat/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=thisnick/agent-wechat" alt="贡献者" />
</a>

## 许可证

MIT 许可证（[LICENSE](LICENSE)）。第三方组件声明见 [THIRD_PARTY_NOTICES.txt](packages/cli/THIRD_PARTY_NOTICES.txt) 与 [OFL.txt](docs/demo/video/fonts/OFL.txt)。
