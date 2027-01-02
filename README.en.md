# Caligo

[简体中文](README.md) · **English** · [Documentation](docs/README.md) · [Releases](https://github.com/Enoa-devteam/Caligo/releases)

Caligo is an open-source OneBot V11 implementation for Windows x64 and Linux Docker. Written in Rust, it connects bot applications to the official QQ desktop client on the same machine.
Applications can exchange messages over HTTP or WebSocket, query groups and friends, and retrieve stored messages by ID.

The official QQ client handles sign-in, signing, and network communication. Caligo runs a bridge inside QQ and a separate core service that communicates with it over named pipes on Windows and Unix domain sockets in Linux Docker.
The core maintains session state, request outcomes, and message history for each account. No third-party QQ backend is required.

> **Compatibility**　The current release is [v0.6.0](https://github.com/Enoa-devteam/Caligo/releases/tag/v0.6.0).
> The Windows bridge accepts only QQ **9.9.36-53644** with matching module SHA-256 hashes; Linux Docker pins **3.2.36-55723**. Unknown or mismatched builds are rejected.
> Caligo is under development and has yet to pass production acceptance. Evaluate it in a controlled environment.

## Features and limitations

| Use case | Behavior and requirements |
| --- | --- |
| [Messaging](docs/acceptance/2026-11-24-feat-006-text-mvp.md) | Exchange private and group text messages, receive events, and retrieve messages by ID. If a send returns `DeliveryUnknown`, keep the request record and never retry automatically. |
| [Message segments and media](docs/acceptance/2026-11-29-feat-008-n6a-shape-probe.md) | Work with mentions, replies, images, voice messages, videos, files, and forwarded message bundles. Support varies by format and direction. Some operations require [local media tools](docs/guides/media-tools.md). |
| [Account and contact queries](docs/guides/onebot-queries.md) | Look up the signed-in account, friends, groups, and group members. Queries that read from QQ require an active bridge session. |
| [Application interfaces](docs/guides/onebot-app-entries.md) | OneBot V11 supports HTTP actions, HTTP POST event delivery, and forward and reverse WebSocket connections. SSE events and MCP tools are optional. |
| [Account management](docs/guides/account-management.md) | Select accounts, verify sign-in, and inspect message logs in a local web UI or terminal. Each account has its own data directory and credentials. |

Tests on specific builds cover application interoperability and [a 24-hour single-account run](docs/acceptance/2026-11-25-feat-007-n5-release.md).
Event streams do not replay missed events after reconnection. Safe release of native objects remains unverified, so leave the bridge loaded while QQ is running.
See the [progress log](progress.md) and [feature tracker](feature_list.json) for the scope of each test.

## Quick start on Windows

### 1. Verify the release package

Download the Windows x64 ZIP and its matching `.sha256` file from [GitHub Releases](https://github.com/Enoa-devteam/Caligo/releases).
Open PowerShell in the download directory. This example verifies v0.6.0, extracts the archive, and starts the local management server.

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

The ZIP includes the Chinese README. The [repository](https://github.com/Enoa-devteam/Caligo) hosts the English edition and the full documentation.
Keep `caligo.exe` and `caligo_bridge.dll` from the same archive together. For terminal mode, run `.\caligo.exe manage --terminal` in the extracted directory.

### 2. Configure an account and connect QQ

1. Open the local URL printed in the terminal. Copy the credential from the indicated `management.token` file, click **连接** (Connect), and add or select an account.
2. Sign in to the official QQ client. Follow the [bridge setup guide](docs/guides/management-ui.md#接入-qq-与核验) to verify the process and modules. Set `expect_client_pid` before starting the account service.
3. Click **启动托管** (Start service). **等待 QQ 桥接** (Waiting for the QQ bridge) means the account service is running. Connect the bridge separately as described in the guide.
4. Once the bridge is ready, click **核验 QQ 登录** (Verify QQ sign-in). Confirm that **登录已核验** (Sign-in verified) appears for the intended account.

### 3. Connect your application

Follow the [protocol guide](docs/guides/onebot-app-entries.md) to configure the application endpoint and account credentials. For managed accounts, use the ports configured for that account in `accounts.json`.
The web UI uses `management.token`, while the account service uses its own `auth.token`. Keep credentials, message contents, and diagnostic logs in a private local directory.

## Linux Docker

The headed login and OneBot bridge image for pinned Linux QQNT `3.2.36-55723` is published at
`ghcr.io/enoa-devteam/caligo-docker-package:0.6.0` (also tagged `3.2.36-55723`).
Pull it and follow the [Linux headed-login Docker guide](docs/guides/linux-login-docker.md) for volumes, configuration, and loopback ports.
The image bundles pinned QQ, the rust-silk codec, media tools, and the shared core/OneBot services. Fixed-build field checks cover text, rich messages, images, voice, files, videos, and forwarded messages; see the guide for capability boundaries.

## Development

On Windows x64, install the MSVC build tools, Windows SDK, [pinned Rust toolchain](rust-toolchain.toml), and Node.js.
Run these commands from the repository root. The initial dependency fetch requires network access. The verification script runs offline.

```powershell
.\init.ps1 -Mode docs
cargo fetch --locked
.\init.ps1 -Mode all
```

The `docs` mode checks documentation and project status files. The `all` mode also runs offline tests for the default and `research` builds.
Live QQ sessions require separate [native integration checks](docs/guides/native-research.md).

Most detailed guides and test records are in Simplified Chinese.

- [Architecture](docs/guides/architecture.md) · [Build, test, and packaging guide](docs/guides/development.md)
- [Documentation index](docs/README.md) · [Contributor instructions](AGENTS.md) · [Session handoff](session-handoff.md)

## License

Caligo is licensed under the [GNU Affero General Public License v3.0](LICENSE).
