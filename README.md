# Caligo

**简体中文** · [English](README.en.md) · [文档索引](docs/README.md) · [下载发布包](https://github.com/Enoa-devteam/Caligo/releases)

Caligo 是面向 Windows x64 与 Linux Docker 的开源 OneBot V11 实现，使用 Rust 将本机官方 QQ 客户端与机器人应用连接起来。
应用可以通过 HTTP 或 WebSocket 收发消息、查询群与好友信息，并按消息 ID 读取本地记录。

官方 QQ 客户端负责登录、签名和网络通信。Caligo 的进程内桥接模块与进程外核心服务在 Windows 上通过命名管道、在 Linux Docker 中通过 Unix domain socket 通信。
核心服务按账号维护会话状态、请求结果和消息记录，运行时无需第三方 QQ 后端。

> **适用范围**　当前发布版为 [v0.6.0](https://github.com/Enoa-devteam/Caligo/releases/tag/v0.6.0)。
> Windows 正式桥接仅接受模块 SHA-256 匹配的 QQ **9.9.36-53644**；Linux Docker 固定 **3.2.36-55723**。未知或不匹配构建会被拒绝。
> 项目仍在开发中，尚未通过整体验收。请在受控环境中评估。

## 功能与限制

| 场景 | 功能与使用条件 |
| --- | --- |
| [消息收发](docs/acceptance/2026-11-24-feat-006-text-mvp.md) | 私聊和群聊文本、事件上报、按 ID 查询消息。发送结果为 `DeliveryUnknown` 时，请保留请求记录，切勿自动重发。 |
| [消息段与媒体](docs/acceptance/2026-11-29-feat-008-n6a-shape-probe.md) | 支持提及、回复、图片、语音、视频、文件和合并转发等场景。收发方向与可用格式各有差异，部分操作需要配置[本地媒体工具](docs/guides/media-tools.md)。 |
| [资料查询](docs/guides/onebot-queries.md) | 查询登录账号、好友、群和群成员信息。依赖 QQ 的查询需要可用的桥接会话。 |
| [应用接入](docs/guides/onebot-app-entries.md) | OneBot V11 支持 HTTP 动作、HTTP POST 事件上报、正向和反向 WebSocket。可另行启用 SSE 事件流与 MCP 工具。 |
| [账号管理](docs/guides/account-management.md) | 通过本机管理页面或终端选择账号、核验登录、查看消息日志。各账号使用独立的数据目录和凭据。 |

已有固定构建的应用互通和[单账号 24 小时运行记录](docs/acceptance/2026-11-25-feat-007-n5-release.md)。
事件订阅断线后不补发历史事件，客户端可能漏收。原生对象的安全释放仍有待验证，请勿热卸载桥接模块。
各项验收范围见[当前进度](progress.md)和[功能清单](feature_list.json)。

## Windows 快速开始

### 1. 校验发布包

从 [GitHub Releases](https://github.com/Enoa-devteam/Caligo/releases) 下载同一版本的 Windows x64 ZIP 和 `.sha256` 文件。
在下载目录打开 PowerShell。以下命令以 v0.6.0 为例，校验通过后解压并启动本机管理服务。

```powershell
& {
    $ErrorActionPreference = 'Stop'
    $zip = 'caligo-0.6.0-windows-x64.zip'
    $expected = ((Get-Content -LiteralPath "$zip.sha256" -Raw) -split '\s+')[0]
    if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $expected) {
        throw 'SHA-256 mismatch'
    }
    Expand-Archive -LiteralPath $zip -DestinationPath .\caligo
    Set-Location .\caligo
    .\caligo.exe manage
}
```

发布包只附中文说明。[在线仓库](https://github.com/Enoa-devteam/Caligo)提供英文版和完整文档。
请使用同一发布包中的 `caligo.exe` 和 `caligo_bridge.dll`。如需使用终端管理，在解压目录运行 `.\caligo.exe manage --terminal`。

### 2. 配置账号并接入 QQ

1. 打开终端显示的本机地址，从终端提示的 `management.token` 文件复制管理凭据，点击「连接」。添加或选择账号。
2. 在官方 QQ 客户端登录。按[接入 QQ 与核验](docs/guides/management-ui.md#接入-qq-与核验)核对进程和模块，在启动账号前配置 `expect_client_pid`。
3. 点击「启动托管」。显示「等待 QQ 桥接」时，账号服务已启动。按同一指南单独接入桥接模块。
4. 桥接就绪后点击「核验 QQ 登录」，确认页面显示「登录已核验」且账号一致。

### 3. 连接应用

按[协议指南](docs/guides/onebot-app-entries.md)配置应用的地址和账号凭据。使用管理器时，请读取该账号在 `accounts.json` 中配置的端口。
管理页面的 `management.token` 与账号目录的 `auth.token` 用途不同。凭据、聊天原文及现场日志应留在本机私有目录。

## Linux Docker

固定 Linux QQNT `3.2.36-55723` 的有头登录与 OneBot 桥接镜像发布在
`ghcr.io/enoa-devteam/caligo-docker-package:0.6.0`（同源标签 `3.2.36-55723`）。
拉取后按[Linux 有头登录 Docker 指南](docs/guides/linux-login-docker.md)准备数据/配置卷与宿主回环端口；
镜像内包含固定 QQ、rust-silk 编解码器、媒体工具与共享 core/OneBot 服务；固定构建现场覆盖文本、富文本、图片、语音、文件、视频与合并转发，能力边界见指南。

## 从源码开发

在 Windows x64 上准备 MSVC 构建工具、Windows SDK、[指定的 Rust 工具链](rust-toolchain.toml) 和 Node.js。
在仓库根目录运行以下命令。首次获取依赖需要联网，验证脚本使用离线模式。

```powershell
.\init.ps1 -Mode docs
cargo fetch --locked
.\init.ps1 -Mode all
```

`docs` 只检查文档与状态文件。`all` 还会执行默认构建和 `research` 构建的离线测试。
真实 QQ 接入须另行满足[原生研究与现场准入要求](docs/guides/native-research.md)。

- [架构与调用链](docs/guides/architecture.md) · [开发、测试与打包](docs/guides/development.md)
- [文档索引](docs/README.md) · [协作约定](AGENTS.md) · [会话交接](session-handoff.md)

## 许可证

Caligo 采用 [GNU Affero General Public License v3.0](LICENSE)。
