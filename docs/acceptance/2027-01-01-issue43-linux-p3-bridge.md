# Issue #43 Linux P3 桥接移植、OneBot 与 Docker 运行验收

日期：2027-01-01。范围：固定 Linux QQNT `3.2.36-55723` 上的 Unix-domain core IPC、
私有文件权限、OneBot V11 HTTP/SSE/WS/MCP、进程内 v3 bridge agent、容器 OneBot 中继，
以及与 P2 Docker 登录控制面组合后的真实登录现场验收。**在声明的文本/只读查询范围内，
done criteria 1-5 均具备离线与固定版本现场证据**；未实现的媒体/其他查询/扩展能力保持
显式不支持边界，不声称支持。

## 结论与证据边界

| criterion | 状态 | 证据 | 剩余边界 |
|---|---|---|---|
| 1. 固定版本精确准入与未知版本零 native 调用拒绝 | **通过**（离线+现场） | 最终镜像 `sha256:9df5f712…bd5b14d`：`verify-qq` 官方 exit 0（`allowed=true`），篡改副本 exit 2 `module_size_mismatch`，缺失 `major.node` exit 2 `module_missing`；错误期望清单容器 `c65e78d4…` healthy，`admission.ok=false reason=module_hash_mismatch roles=session-shell-wrapper`，登录 agent `observer-arm-refused`，bridge agent `bridge-admission-rejected`，无 `observer-armed`，账本 `admission_rejected`，停止 `exited 0`；Node 测试确认拒绝时零 `_linkedBinding` 调用。 | 仅固定 3.2.36-55723 清单；其他构建拒绝，不自动适配。 |
| 2. Linux bridge 完成 `LoginInfo` 核验与只读查询现场 | **通过**（最终镜像现场） | 真实扫码确认后 P2 `verify-login` HTTP 200 `verified=true`、昵称存在；OneBot HTTP `get_login_info` `ok/retcode=0` 且 `user_id` 匹配、昵称存在；`get_friend_list` `ok/0`（4 项，登记测试好友存在）；`get_group_list` `ok/0`（11 项，登记测试群存在）；bridge 日志 `bridge-query kind=login_info|friend_list|group_list status=success`，消息 listener 全程仅注册 1 次。 | 查询范围为 `LoginInfo`/`SelfProfile`/`FriendList`/`GroupList`；其他查询未声明支持。 |
| 3. 文本私聊/群聊收发与 OneBot V11 transport 离线+现场 | **通过（文本范围）** | 现场：OneBot HTTP `send_private_msg` 与 `send_group_msg` 各单次发送唯一标记，`retcode=0` 返回持久 `message_id`，`get_msg` 回读类型/发送者/标记/ID 一致，core `journal.jsonl` 与 `journal.messages.jsonl` 均含两条出站标记。测试对端 B 入站两条唯一标记（其标签在私聊/群聊间互换：一条进入登记测试群、一条进入私聊），SSE `/_events` 实时收到私聊与群聊事件（`self_id`/发送者/群号/消息 ID 匹配），`get_msg` 同样回读一致，core 两个账本文件均含两条入站标记。HTTP/SSE/WS `/api`（`get_status` 成功）/MCP（`initialize` + `tools/list` 24 项）均有现场请求；离线覆盖见验收命令。 | 仅普通文本；富文本仅纯文本段；媒体/face/reply/mention 等由 capability 明确不支持并在离线测试拒绝，不返回假成功。现场群 `get_msg` 不返回 `group_id`（既有合同），群目标由 SSE 与账本核对。 |
| 4. core 重启、断连、停止、未知请求、慢客户端 Linux 回归 | **通过**（离线+现场停止） | `caligo-core` Unix domain socket transport/私有权限/Unix 信号；新增 `linux_core_recovery` 3 项（认证拒绝、同身份断连重连、core 停止/同 journal+message store 重启、`get_msg`/查询恢复、未知请求、慢半帧客户端、停止）；修复 `accept_loop` 单客户端 malformed/unknown 后继续服务；Linux 集成及 `caligo-core --lib` 全部通过；现场 manager stop 顺序完整，agent 日志 `observer-stopped`/`bridge-stopped`/`command-stop`，容器 `exited 0`。 | 真实登录态下的 core 重启/长期掉线重连矩阵仍以离线夹具为准；不做热卸载。 |
| 5. 与 P2 Docker 登录链路组合的完整 Docker E2E | **通过（固定构建/文本范围）** | 最终镜像现场容器 `d1c38ca5…`：fresh 卷、VNC/管理页扫码确认，`confirmed`/`bound=true`、`verify-login` 通过；manager metadata/overview `message_bridge=true`/`onebot_actions=true`；`/run/caligo/core-{bridge,control}` 0600、`/var/lib/caligo/core` 0700、core journal/messages/login cache 0600、management token 0600；登录/查询/收发/SSE/WS/MCP/停止全过程无崩溃、无热卸载，容器 `exited 0`。 | 未做长时间 soak、其他媒体/扩展与跨主机多账号；Debian apt 包非时间点快照；证据只在 ignored `local-evidence/`。 |

## 实现位置

- **core Unix 移植**：[crates/caligo-core/src/transport.rs](../../crates/caligo-core/src/transport.rs)、
  [transport/unix.rs](../../crates/caligo-core/src/transport/unix.rs)、[transport/windows.rs](../../crates/caligo-core/src/transport/windows.rs)、
  [account_manager.rs](../../crates/caligo-core/src/account_manager.rs)、[daemon.rs](../../crates/caligo-core/src/daemon.rs)、
  [journal.rs](../../crates/caligo-core/src/journal.rs)、[message_store.rs](../../crates/caligo-core/src/message_store.rs)、
  [commands/daemon.rs](../../crates/caligo-core/src/commands/daemon.rs)。Windows named pipe/legacy `onebotd` 合同保留。
- **Linux P3 装配**：[crates/caligo-linux/src/p3.rs](../../crates/caligo-linux/src/p3.rs)、
  [relay.rs](../../crates/caligo-linux/src/relay.rs)、[main.rs](../../crates/caligo-linux/src/main.rs)、
  [control.rs](../../crates/caligo-linux/src/control.rs)。共享 core daemon、OneBot HTTP/WS/SSE/MCP、
  可选容器公开中继、`message_bridge`/`linux_p3` 状态与停止接线。
- **进程内 bridge agent**：[scripts/linux-login/bridge-agent.js](../../scripts/linux-login/bridge-agent.js)、
  [login-agent.js](../../scripts/linux-login/login-agent.js)、[login-loader.js](../../scripts/linux-login/login-loader.js)。
  共用准入结果；登录 confirmed 后连接 v3 CLG1 帧；同会话 service wrapper 变化不重复注册 listener；
  查询/文本收发/精确回读/Unknown 不重发/事件与结果重连重放/优雅 offline/显式 stop 移除 listener。
- **Docker/脚本**：[Dockerfile](../../scripts/linux-login/Dockerfile)、[entrypoint.sh](../../scripts/linux-login/entrypoint.sh)、
  [run.sh](../../scripts/linux-login/run.sh)、[README](../../scripts/linux-login/README.md)。
- **测试**：[linux_core_recovery.rs](../../crates/caligo-core/tests/linux_core_recovery.rs)、
  [bridge-agent.test.mjs](../../scripts/linux-login/bridge-agent.test.mjs)、[login-agent.test.mjs](../../scripts/linux-login/login-agent.test.mjs)。

## 最终镜像现场证据（ignored `local-evidence/issue43-live-final/`）

- 镜像：`caligo-linux-login:3.2.36-55723`，ID
  `sha256:9df5f712be55fc55db79f863e91ed20bfcb15c5c1a4b50935711125b9bd5b14d`；
  正常容器 `caligo-linux-login-gen1`，ID `d1c38ca5…`（fresh 卷）。
- 管理/OneBot 端口：宿主回环管理 `57640`、OneBot `15710/16710/16711/16712`（HTTP/WS/SSE/MCP）。
- 现场结果：`verify-login` verified；`get_login_info`/好友/群列表成功；出站私聊/群聊各一条
  与 `get_msg`/core 账本一致；B 入站私聊/群聊各一条（marker 通道互换）在 SSE、`get_msg`、core
  `journal.jsonl` 与 `journal.messages.jsonl` 均可核对；WS API `get_status` 成功；MCP
  `initialize`/`tools/list` 200；listener 注册总数为 1；文件权限全部 owner-only；停止 `exited 0`。
- 原始材料（含真实昵称、聊天正文、群/好友标识、二维码原始响应与私密账本副本）仅在
  `local-evidence/issue43-live-final/` 与更早 ignored 目录；仓库不记录原始身份/聊天/凭据。
- 拒绝容器复验 `c65e78d4…`：`admission=false module_hash_mismatch`、`bridge-admission-rejected`、
  `observer-arm-refused`、无 `observer-armed`、停止 `exited 0`；`verify-qq` 篡改/缺失退出码 2。

## 验证命令与结果（最终代码）

- Linux `caligo-core`：`cargo test -p caligo-core --lib --locked --target-dir /tmp/target` →
  **104 passed / 0 failed**；集成：`ipc_contract` 14、`linux_core_recovery` 3、`onebot_http_lab` 1、
  `onebot_mcp_lab` 6、`recovery_contract` 13、`runtime_contract` 14、`session_revocation_contract` 3、
  `transport_contract` 3 全部 0 failed；`onebot_sse_lab` 在 Linux 目标收集 0 项（SSE/WS/HTTP/MCP
  单测在 `caligo-core --lib` 104 项内）。
- Linux `caligo-linux`：`cargo test -p caligo-linux --lib --locked --target-dir /tmp/target` →
  **31 passed / 0 failed**。
- Windows：`cargo test -p caligo-linux --locked --offline --target-dir target-harness` →
  **25 passed / 0 failed**；`cargo test -p caligo-core --lib --locked --offline --target-dir target-harness -- --test-threads=1`
  → **105 passed / 0 failed**（一次历史默认并行挂起已终止未定位，随后默认并行重跑与串行均通过；保留记录）。
- Node：`node --test scripts/linux-login/login-agent.test.mjs scripts/linux-login/bridge-agent.test.mjs`
  → **11 passed / 0 failed**（含 service wrapper 身份变化时 listener 只注册一次的回归）。
- 文档：`node scripts/check-docs.mjs` → PASS（17 live docs / 917 local links / 50 historical entries /
  10 features）；`git diff --check` → exit 0。

## 未闭合边界（保持于声明范围外）

1. 仅支持固定 `3.2.36-55723` 与普通文本/单聊群聊/LoginInfo/好友群列表；媒体、语音、图片、
   文件、视频、回复/提及、转发等未移植，capability 与动作层明确拒绝，不返回假成功。
2. 未做长时间 soak、跨主机/多账号部署、其他 OneBot 传输安全层与 Debian apt 时间点快照。
3. 真实 QQ 登录态下的 core 重启与掉线/换号现场矩阵未单独运行；对应恢复合同由 Linux 离线
   集成与现场停止/重连日志边界覆盖，不在本记录外推为长期运行证明。
