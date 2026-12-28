# Soulsteads Chat Connector

🌐 [English](README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [Português (Brasil)](README.pt-BR.md) · [日本語](README.ja.md) · [Deutsch](README.de.md) · [Bahasa Indonesia](README.id.md) · [Русский](README.ru.md) · [Français](README.fr.md)

本文是 [英文 README](README.md) 的简体中文译本。以英文版本为准。

<!-- English source: README.md at a10f3b70d9b36fb76d5abb0713f310c49cd614e7 (blob 354d07e4779f0bb8bfc9d7dbbcfca49c7f3c214d). -->

![Chat Connector — 将聊天功能集成到你的应用中。](assets/masthead.svg)

**[试用](#try-it) · [连接应用](docs/CONNECT-AN-APP.md) · [所有指南](docs/README.md)**

[![Rust CI](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml)
[![许可证：Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?logo=rust)](Cargo.toml)

**为多个平台构建同一套聊天集成。**

Soulsteads Chat Connector 是一个 Rust SDK，用于将你自己的应用连接到 Slack、Telegram、Discord 及其他受支持的聊天平台。复用你的消息处理逻辑，由库接收消息、调整回复格式并将其路由回原会话。访问权限、应用行为和托管由你的应用负责。它不是独立的机器人或智能体运行时。

[使用 SDK](#use-it-in-your-app) · [试用示例](#try-it)

[![桌面浏览器测试台，展示已完成的工具步骤、格式化回复，以及提供方通过的检查](assets/web-provider-test-bench.webp)](assets/web-provider-test-bench.webp)

*上图为使用确定性测试智能体的[本地 Web 提供方测试台](docs/TEST-HARNESS.md)，并非独立聊天应用。*

<a name="what-you-can-build"></a>
## 你可以构建什么

- **服务两个受众群体的帮助助手。** 让团队在 Slack 提问，让社区在 Discord 提问。两者共用同一套问答逻辑；回复会保留在原始消息或讨论串中。
- **可以处理文件的聊天工作流。** 让用户发送截图和问题，然后在同一会话中返回报告。在支持的平台上使用共享的附件接口，无需为每个聊天平台单独编写上传逻辑。
- **用户可以跟踪的进度。** 智能体工作时，在平台支持的情况下显示正在输入的指示器，或简短报告当前进度。只需用 Markdown 编写一次回复，让连接器调整格式。
- **你自己应用中的聊天功能。** 将聊天集成的同一套回复逻辑用于 Web 提供方。登录、浏览器界面和保存的历史记录始终由你控制。

按需添加提供方，无须改变应用处理消息的决策方式。每个提供方仍需要各自的配置。

<a name="try-it"></a>
## 试用

在上图所示的本地 Web 提供方测试台中体验正在输入提示、工具更新和格式化回复。

[运行 Telegram 示例](docs/RUST-QUICKSTART.md#try-it)，让专用机器人回复一名获准用户的私聊 ping。

**Linux 兼容性：** Ubuntu x86-64 和 ARM64 已通过 v0.2.1 原生软件包的基本功能测试。Arch x86-64 已通过 v0.2.0 套件安装器的测试；v0.2.1 Linux 可执行文件也能在 Arch 上正确显示版本。Omarchy 在满足相同前提条件时预计可用（glibc 2.34+、Bash、curl、tar、coreutils 和 CA 证书），但尚未单独测试。套件命令仅安装固定稳定版本的本地开发者测试工具，不会启动服务或发布 crate。

```bash
curl -fsSL https://raw.githubusercontent.com/soulsteads/soulsteads/main/install.sh | bash -s -- chat-connector
```

<a name="provider-setup"></a>
## 提供方配置

| 聊天应用 | 接收 | 回复 | 配置 |
| --- | --- | --- | --- |
| Telegram | Bot API 轮询 | 原始消息和论坛主题 | [Telegram](docs/TELEGRAM.md) |
| Slack | 经过签名的 Events API Webhook | 原始讨论串，或在原始消息上创建新讨论串 | [Slack](docs/SLACK.md) |
| Discord | Bot Gateway | 所在频道或讨论串中的原始消息 | [Discord](docs/DISCORD.md) |
| Mattermost | 机器人 WebSocket | 原始频道和讨论串 | [Mattermost](docs/MATTERMOST.md) |
| Matrix | 在已加入的未加密房间中增量同步 | 原始事件和讨论串 | [Matrix](docs/MATRIX.md) |
| WhatsApp | 经过签名的 Business Cloud API Webhook | 引用回复原始一对一联系人 | [WhatsApp Business](docs/WHATSAPP.md) |
| 网页聊天 | 可选的进程内提供方 API | 属于原应用的房间或讨论串 | [网页聊天](docs/WEB.md) |

<a name="use-it-in-your-app"></a>
## 在你的应用中使用

请参阅[SDK 和开发测试组件发布指南](docs/RELEASES.md)，获取原生软件包和独立的 Cargo 源代码归档。

[添加 crate 并启用所需的提供方](docs/RUST-QUICKSTART.md#use-it-in-your-app) · [连接提供方](docs/CONNECT-AN-APP.md) · [所有指南](docs/README.md)

应用能够发送回复后，可按需添加[文件共享](docs/ATTACHMENTS.md)、
[智能体进度](docs/TURNS.md)或[聊天命令](docs/COMMANDS.md)。

每个提供方均需单独配置账户。如果你想把已有的编码智能体连接到聊天平台，而不是开发应用，请考虑使用 [Agent Messaging](https://github.com/soulsteads/soulsteads-agent-messaging)。

*属于 [Soulsteads 团队智能体基础设施](https://github.com/soulsteads/soulsteads)，无需其他产品。*

[Apache-2.0](LICENSE)。

<!-- Soulsteads project concept and direction: Scott Glover (scottgl@gmail.com). -->
