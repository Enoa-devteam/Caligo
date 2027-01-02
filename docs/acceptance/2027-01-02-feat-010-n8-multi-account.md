# feat-010 N8 多账号与开发者入口验收（2027-01-02）

适用：issue #19（N8a 多账号隔离、N8b 管理与 SDK/MCP 开发者入口）。
本记录包含可重复离线合同与同日固定构建的双真实 QQ 现场验收；原始身份、
聊天、凭据、日志与现场包只保存在本机 ignored `local-evidence/`。

## 现场固定构建与准入

- 构建：基线提交 `94457aa` 叠加本轮 SDK/测试/文档工作树改动的本地 release
  构建；现场使用隔离暂存副本，构建 pin 为 `caligo.exe` SHA-256
  `1A0587D05A051204CF0F4F25AFB3950626F98651D3A1F877395E00DB145A03A1`、
  `caligo_bridge.dll` SHA-256
  `3F929D7FA5B76A7E0F8BBB861A5312F3BB3C1CFED20B9382F18F77A69D1EED22`。
- 宿主：官方 QQ `9.9.36-53644`。A、B 两台新鲜 QQ 主根（B 为
  `--from-multiple-login` 子根）分别加载 `QQNT.dll`/`major.node`/`wrapper.node`，
  三模块 SHA-256 均匹配固定 manifest（SHA-256
  `A40F7746196B0414F4D153EC9EE3D9CE0512CC6991E40AA8A8785F062242EA8C`）；
  PE/backend 审计均为 `PASS_KNOWN_BACKEND_AND_TEMP_MODULE_GATE`，envscan
  各 1 hit、0 read failures，接入前均未映射 bridge。
- 入口：真实 `caligo.exe manage --root <私有 root>`；管理 HTTP 启动并分别
  start A/B 两个账户后，以正式托管 `qq-entry` 各接入一次。A/B 经
  `verify-login` 核验为各自账号；token、pipe、私有目录、journal 与协议端口
  相互独立。

## 完成条件映射（现场 + 离线）

| 完成条件 | 现场证据（2027-01-02） | 离线/历史证据 | 边界 |
|---|---|---|---|
| 双账号同时工作且凭据/状态/存储独立 | 两账号同时 `running/connected/verified=2`；管理 HTTP、OneBot HTTP、MCP 与 SDK 读取动作分别返回各自 `user_id`/昵称；3 轮 SDK 并发与 3 轮跨账号管理/HTTP/MCP 并发全部归属正确；两账号 token 均为独立 64 hex，`A`/`B` 目录、`auth.token`、`journal.jsonl`、`journal.messages.jsonl` 独立；消息账本逐行 `identity.account_id` 仅为本账号，事件日志仅含本账号 scope 标记；交叉 HTTP token 均 403、MCP 交叉 token 均 401、缺失 token 均 401 | `account_isolation_lab` 同 manager 双真实 daemon/pipe，相同 native ID 分别落库；2026-11-14 双账号现场历史见[执行记录](../execution/2026-11-13-snowcat-capability-integration-continued.md) | 同主机同一 bridge 仅允许一个 `no_cache` `LoginInfo` 原生查询在途；观察到同账号并发重复 `no_cache` 查询返回 `failed/1502 宿主查询尚未就绪`（共享动作层原样保留失败、不自动重试） |
| 一个账号退出不影响另一个 | 管理 API 停止 A 后，A 的 HTTP/MCP listener 关闭、消息接口 409、状态 `stopped`，但 A 的 token/journal 保留；B 的连接 id 不变、认证状态不变，B 的管理动作、HTTP、MCP、SDK 读取动作与持久消息继续可用 | 历史现场停 A 后 B `get_login_info` 仍成功；`account_isolation_lab`/`manager_smoke` 覆盖离线隔离 | 现场未做长期 soak、真实 QQ 换号/掉线矩阵；停 A 后需新 QQ 宿主代次才能重新接入 bridge（本轮未热卸载/未重连旧宿主） |
| 管理与 SDK/MCP 经共享 registry，不旁路 QQ | 管理 `/capabilities` 声明、MCP `tools/list` 与 SDK `OneBotClient::actions()` 均为同一 24 项 `ACTION_REGISTRY`；管理 `/actions/get_login_info`、OneBot HTTP、MCP `tools/call` 与该账号真实 QQ 查询结果一致；SDK 以双方 `auth.token` 读取真实 loopback HTTP 并完成并发 `get_version_info`/`get_status`/`get_login_info`，交叉 token 被 403 拒绝 | `management_http_lab`、`onebot_mcp_lab`、`onebot_sdk_lab`、`account_isolation_lab`、`manager_smoke` | SDK 仅为 loopback OneBot HTTP 客户端，不提供直达 QQ/bridge 的原生旁路 |

## 现场执行结果

本机 ignored 现场包 `local-evidence/feat010-n8-field-20270102/` 记录：

- `verify-dual-field.py`：54/54 检查通过（退出码 0）；包含现场登录核验、
  24 项 registry 对齐、认证隔离、逐账号 journal 归属、SDK/MCP/HTTP/管理
  共享动作、三轮跨账号并发、停 A 后 B 持续可用与 SDK 单账号核验。
- SDK 现场 runner：两账号各完成版本/状态/登录查询，3 轮 barrier 并发
  查询均返回各自身份；交叉 token 错误均为 `HttpStatus(403)`。
- 清理：管理 `/v1/shutdown` 返回 `stopped` 且 manager 退出；A/B
  `qq-entry-stop` 均退出 0；两端 QQ 仍响应且各保留本轮唯一 bridge（未热
  卸载）；`caligod`/manager 进程已退出。全程只调用只读动作，未发送任何
  QQ 消息（`messages_sent=0`）。
- Manager 重启持久性：以同一私有 root 重新启动 `caligo.exe manage`，读取
  到 A/B 已停止配置；再次 start 后两账号 token 哈希、journal 与配置保留，
  HTTP/MCP listener 重新绑定且共享只读动作可执行；随后停止并正常退出。
  本次重启检查在 QQ owner 已停止后进行，未做新 QQ 宿主代次重新接入。

## 本轮代码与文档交付

- 共享 registry SDK：[sdk.rs](../../crates/caligo-core/src/sdk.rs)。`OneBotClient`
  只接受 loopback `http(s)` origin 与 64 位十六进制 bearer token（可读取私有
  `auth.token`），动作列表与本地校验复用 `ACTION_REGISTRY`，请求发往账号
  OneBot HTTP 入口；Debug 输出与错误不包含 token。
- 隔离/恢复合同：[account_isolation_lab.rs](../../crates/caligo-core/tests/account_isolation_lab.rs)、
  SDK 合同：[onebot_sdk_lab.rs](../../crates/caligo-core/tests/onebot_sdk_lab.rs)、
  进程 smoke 扩展：[manager_smoke.rs](../../crates/caligo-core/tests/manager_smoke.rs)。
- 离线验证：`sdk::tests` 2/2（默认与 research）、`onebot_sdk_lab` 1/1（默认与
  research）、`account_isolation_lab` 1/1、`account_manager_lab` 6/6、
  `management_http_lab` 11/11、`onebot_mcp_lab` 6/6、`manager_smoke` 3/3；
  `node scripts/check-docs.mjs` PASS。

## 部署与更新边界

发布包由 [package-release.ps1](../../.github/scripts/package-release.ps1) 生成，
包含 `build-info.json` 版本文件（版本、commit、工具链与包内文件 SHA-256）。
更新采用版本文件 + 下次安全重启切换：先停止 manager、所属账户与 QQ owner，
再替换磁盘上的 `caligo.exe`/`caligo_bridge.dll` 等发布文件，下一次启动使用新
文件；私有多账号 root 独立保留，不随二进制替换删除。atomic replace 只保证
磁盘发布，不承诺在 QQ 或 manager 运行中热替换 DLL/bridge。当前 v0.5.0
Windows ZIP 与 Linux GHCR/Docker 标签的发布证据见
[progress](../../progress.md)；本轮现场使用本地固定 release 构建，未执行
安装/升级包替换现场。

## 复现命令

```powershell
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:TEMP = "$PWD\target-harness\test-tmp"; $env:TMP = $env:TEMP
mkdir $env:TEMP -Force | Out-Null
$env:CALIGO_TEST_EVIDENCE_DIR = "$env:TEMP\manager-smoke-evidence"
cargo test -p caligo-core --lib sdk::tests --locked --offline --target-dir target-harness
cargo test -p caligo-core --test onebot_sdk_lab --locked --offline --target-dir target-harness
cargo test -p caligo-core --test account_isolation_lab --locked --offline --target-dir target-harness
cargo test -p caligo-core --test manager_smoke --locked --offline --target-dir target-harness
.\init.ps1 -Mode docs
```

## 未闭合项与状态

- `done_criteria` 三项均已有 2027-01-02 现场证据与离线合同证据。
- `feat-010` 的 `feature_list.json` 状态保持 `in-progress`：其依赖
  `feat-007` 仍为 `in-progress`，`check-docs` 要求 `done` 依赖也已完成；
  不绕过依赖门提升状态。
- 长期 soak、停服后新 QQ 宿主代次重连以及安装包原地升级现场不属于本轮
  完成范围，继续保留为后续验收边界。
