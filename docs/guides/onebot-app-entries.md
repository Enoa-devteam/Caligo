# OneBot 与 MCP 应用入口

适用：修改 `caligod` 的协议装配、动作发现或事件传输。
依据：[启动入口](../../crates/caligo-core/src/commands/daemon.rs)、
[真实动作注册表](../../crates/caligo-core/src/onebot.rs)、
[SSE](../../crates/caligo-core/src/onebot_sse.rs)、
[MCP](../../crates/caligo-core/src/onebot_mcp.rs)。

## 启动与共享语义

使用 `caligo.exe manage` 时，先在[账号配置](account-management.md)中核对目标账号的 `ports`。
`null` 表示未启用。应用连接该账号已监听的端口，使用账号目录下的 `auth.token`。
管理页面的地址和 `management.token` 仅用于[管理接口](management-ui.md)。

单独运行 `caligo.exe daemon` 时，HTTP 默认绑定 `127.0.0.1:5700`；
可选 `--onebot-sse-bind 127.0.0.1:6701` 与
`--onebot-mcp-bind 127.0.0.1:6702` 分别启用两个独立 loopback listener。
端口 `0` 可由系统分配，实际地址以启动首行 JSON 的 `onebot_sse` / `onebot_mcp` 为准。
Linux Docker P3 复用同一共享 core 组件：容器内 OneBot 只监听回环 `5710/6710/6711/6712`，
`entrypoint.sh` 中继绑定 `5700/6700/6701/6702`，`run.sh --onebot-*-port` 只映射宿主
`127.0.0.1`；OneBot Bearer 使用持久 `management.token`，见[Linux 登录 Docker](linux-login-docker.md)。

所有监听复用 daemon token，客户端发送 `Authorization: Bearer <token>`。
启动 JSON 含本机凭据，应由启动方私下读取，不能加入诊断或公开日志。
control Stop 和 Ctrl+C 使用同一停止标志，进程等待协议工作线程退出。

HTTP、WS 和 MCP 调用同一动作层。`ACTION_REGISTRY` 同时驱动支持判断、
handler 分派和工具发现；注册元数据不证明 native backend 已就绪，
读写标签不替代鉴权。只有强回执和持久 OneBot ID 同时具备才返回标准发送成功。
超时、unknown 与未支持保持原有结果，客户端不能自动重发未知请求。
`ACTION_REGISTRY` 还注册 Caligo 扩展 `send_private_msg_async`、`send_group_msg_async`、
`send_msg_async`：响应 `status=async`/`retcode=1`/`data=null` 仅表示受理，终态仍按同一
回执/未知规则处理，不等同送达。

## Rust SDK（共享动作层）

`sdk` 模块提供 loopback `OneBotClient`，默认入口为按账号 OneBot HTTP 端点：
构造时拒绝非回环 origin 与非 64 位十六进制 token，可从私有 `auth.token` 读取；
`OneBotClient::actions()` / `action(name)` 直接复用 `ACTION_REGISTRY`，`call` /
`call_with_echo` 发送标准 `{action, params, echo}` JSON 并返回完整动作响应。
SDK 不直接访问 bridge、QQ 原生模块或独立发送路径，未知动作在本地即返回拒绝，
未声明能力、`Unknown` 与业务失败保留共享动作层的原始 `status`/`retcode`/`wording`。

```rust
let client = caligo_core::sdk::OneBotClient::from_token_file(
    "http://127.0.0.1:5700", root.join("qq-1234567890").join("auth.token"))?;
let reply = client.call("get_version_info", &serde_json::json!({}))?;
```

管理 HTTP `/v1/accounts/{id}/actions/{action}`、OneBot HTTP/WS/SSE 与 MCP
`tools/call` 使用同一 `ACTION_REGISTRY` 与 `onebot_server::action_handler`；
SDK 只是它的 HTTP 客户端封装。接口与离线合同见
[`sdk.rs`](../../crates/caligo-core/src/sdk.rs) 与
[`onebot_sdk_lab.rs`](../../crates/caligo-core/tests/onebot_sdk_lab.rs)。

## HTTP、HTTP POST 与 WebSocket

`caligod` 的 OneBot 入口共用同一动作层：HTTP `POST /` 为同步动作；可选 HTTP POST 事件推送使用
`X-Self-ID` 与可选 HMAC-SHA1 `X-Signature`；正向 WS 提供 `/api`（仅动作）、`/event`（仅事件）与
`/`（双向），握手接受 `Authorization: Bearer <token>` 或 `?access_token=`；反向 WS 作为 Universal
客户端携带 `X-Self-ID`、`X-Client-Role: Universal` 与可选 Bearer，按配置间隔重连。

每个事件订阅者（每个 WS 连接、HTTP POST worker、SSE）各有一条有界队列；队列满时丢弃并计数，
不阻塞 native 事件受理线程。慢写端达到写超时后该连接被关闭，日志记录 `dropped events`；
HTTP POST 停止时若发生失败或丢失，日志记录 `delivered/failed/dropped`。事件不提供重放游标，
断线重连只接收后续事件；需要历史消息时用 `get_msg`。

协议回归在 [onebot_transport.rs](../../crates/caligo-core/src/onebot_transport.rs) 与
[onebot_http_lab.rs](../../crates/caligo-core/tests/onebot_http_lab.rs)；慢连接只做确定性
transport 测试。另有 [NoneBot2 互通及慢连接观测](../acceptance/2026-11-24-feat-006-text-mvp.md#62-现场-attempt-2通过单构建)
和 [24 小时运行记录](../acceptance/2026-11-25-feat-007-n5-release.md)。现场观察到慢 POST 导致 WS 延迟、
重连期间客户端漏收事件，真实 TCP 背压仍待验证。

## SSE
`GET /_events` 返回 `text/event-stream`，事件为 `data: <JSON>\n\n`，
复用 HTTP POST quick operation 之后的 general/WS fanout。
每个客户端独立有界队列；队列丢失时断开，并在统计中记录 overflow/dropped。
写入有总期限，空闲时发送注释心跳。请求头、事件大小和客户端数均有上限。

此入口不提供断点重放，拒绝 `Last-Event-ID`，不生成可能被误认为重放游标的 id。
断开后重新订阅仅接收后续事件；持久消息查询仍通过动作层和 MessageStore。

## MCP

`POST /mcp` 是无状态 Streamable HTTP JSON-RPC 入口。
支持 `2025-03-26` 与 `2025-06-18`；无版本头按 `2025-03-26` 处理。
`initialize`、`ping`、`tools/list`、`tools/call` 使用对应消息合同。
客户端声明 `Accept: application/json, text/event-stream`；提供 Origin 时须为
loopback 来源，提供不支持的 `MCP-Protocol-Version` 时明确失败。

工具名称直接使用注册表动作名，包含真实 async alias；参数 schema 来自同一注册表。
工具结果中的文本为完整 OneBot 响应 JSON，业务错误保留 retcode/status，
异步受理仍不表示消息已确认。未注册目录、媒体或原始包工具不会被发现列表声明支持。

该入口不建立 MCP session，不提供 MCP SSE stream 或自动恢复；
OneBot SSE 是独立的业务事件端点。协议层测试与原生 QQ 验收分别记录于
[整合执行记录](../execution/2026-11-13-snowcat-capability-integration.md)。
