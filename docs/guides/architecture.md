# 架构与调用链

适用：修改模块边界、IPC、原生收发接线、OneBot 动作与状态传播。
维护依据：当前源文件与 Cargo manifests；阶段状态统一查 [progress](../../progress.md)。
代码重命名或职责迁移时更新本页链接，历史设计继续保存在 plans。

## 模块职责

| 模块 | 责任与源码入口 |
|---|---|
| caligo-model | 共享身份/事件模型、IPC v2/v3、帧与文本 wire；[lib.rs](../../crates/caligo-model/src/lib.rs)、[qq_wire/send.rs](../../crates/caligo-model/src/qq_wire/send.rs) |
| caligo-bridge | QQ 进程内 ABI、owner pump、resident 与诊断入口；[lib.rs](../../crates/caligo-bridge/src/lib.rs)、[qq_entry.rs](../../crates/caligo-bridge/src/qq_entry.rs) |
| caligo-core | 进程外 actor、journal、消息索引、OneBot、本机管理 WebUI 与媒体工具；[runtime.rs](../../crates/caligo-core/src/runtime.rs)、[daemon.rs](../../crates/caligo-core/src/daemon.rs)、[management_http.rs](../../crates/caligo-core/src/management_http.rs)、[management_ui/mod.rs](../../crates/caligo-core/src/management_ui/mod.rs)、[media_tool.rs](../../crates/caligo-core/src/media_tool.rs)、[transport/unix.rs](../../crates/caligo-core/src/transport/unix.rs) |
| caligo-cli | 单一 `caligo` 入口（manage/daemon/manager/media）、只读 PE/进程工具、正式 bridge 接入与受门控诊断；[caligo.rs](../../crates/caligo-cli/src/bin/caligo.rs)、[lib.rs](../../crates/caligo-cli/src/lib.rs)、[qqentry.rs](../../crates/caligo-cli/src/qqentry.rs) |
| caligo-linux | Linux 有头登录控制面与 P3 共享 core/OneBot 平台；[lib.rs](../../crates/caligo-linux/src/lib.rs)、[main.rs](../../crates/caligo-linux/src/main.rs)、[p3.rs](../../crates/caligo-linux/src/p3.rs)、[relay.rs](../../crates/caligo-linux/src/relay.rs) |

[Cargo.toml](../../Cargo.toml) 是依赖权威；bridge 同时生成 rlib/cdylib。
`caligo-core/research` 转发诊断 feature，历史探针门控由 [gate.rs](../../crates/caligo-bridge/src/gate.rs) 决定。
正式 bridge 在两种构建中共用精确版本的 owner pump 与 IPC 实现。
各源文件头中的 K1/K4 说明记录其起源；当前行为须读取实现与最新台账。

## 常驻发送路径

生产路线（默认构建唯一创建常驻链路的入口）：

1. [caligod](../../crates/caligo-core/src/commands/daemon.rs)/`caligo.exe daemon`/`manage` 启动 core；
   Linux P3 由 [caligo-linux](../../crates/caligo-linux/src/p3.rs) 启动同一共享 core；
   [daemon](../../crates/caligo-core/src/daemon.rs) 管理 control/bridge IPC（Unix domain socket 实现见 [transport/unix.rs](../../crates/caligo-core/src/transport/unix.rs)）。
2. [runtime](../../crates/caligo-core/src/runtime.rs) 维护账号 actor、请求代次及持久状态。
3. [resident](../../crates/caligo-bridge/src/resident.rs) 接收 IPC，驱动 adapter。
4. [qq_entry](../../crates/caligo-bridge/src/qq_entry.rs) 的 `QqOwnerAdapter` 在 QQ owner 线程执行
   V8 脚本：[qq_v8](../../crates/caligo-bridge/src/qq_v8.rs) 的 wrapper `sendMsg`/`multiForwardMsgWithComment`、
   [qq_rich_send.js](../../crates/caligo-bridge/src/qq_rich_send.js) 等富文本/语音/图片/文件/视频脚本、Promise 与精确回读；
   查询由 [qq_query](../../crates/caligo-bridge/src/qq_query.rs) 的固定 wrapper 动作执行。
5. resident 把结果上行 core，由 [journal](../../crates/caligo-core/src/journal.rs) 持久化，
   [message_store](../../crates/caligo-core/src/message_store.rs) 投影为 OneBot `get_msg` 数据。

历史原生路线（研究资产，非生产依赖）：
[native_msf](../../crates/caligo-bridge/src/native_msf.rs)、
[native_session](../../crates/caligo-bridge/src/native_session.rs)、
[g3_ops](../../crates/caligo-bridge/src/g3_ops.rs)、
[consumer_probe](../../crates/caligo-bridge/src/consumer_probe.rs)、
[native_response](../../crates/caligo-bridge/src/native_response.rs)、
[native_resident](../../crates/caligo-bridge/src/native_resident.rs) 组成 MSFService 提交与 consumer 响应路线。
普通构建由 [gate.rs](../../crates/caligo-bridge/src/gate.rs) 拒绝其入口；只有 research 构建保留。
`QqOwnerAdapter` 与 `Resident` 之间的缝是共用部分，但两条路线的原生对象、回调与未知合同不同，证据不可互换；
适用关系见 [feat-005 路线适用性](../acceptance/2026-11-21-feat-005-scope.md)。

## 原生登录观察（observer）

预登录或登录窗口阶段，bridge owner pump 通过 [login_observer.rs](../../crates/caligo-bridge/src/login_observer.rs)
在 `NodeIKernelLoginService` 上注册 Proxy listener，状态机由 `login_observer.js` 维护；
默认只观察，不调用 `initConfig`/`connect`/`getQRCodePicture`。现场验证显式刷新无冲突后，
管理端点可经 core -> `CoreToBridgeMsg::LoginRefresh` -> worker/resident -> owner pump 请求一次
`getQRCodePicture()`；新二维码仍只通过 `onQRCodeGetPicture` 回调进入内存，不自动刷新或快速登录。
状态经 [resident](../../crates/caligo-bridge/src/resident.rs) 与 worker 以新增的
`BridgeMsg::LoginState` 上行，[daemon](../../crates/caligo-core/src/daemon.rs) 仅在内存保存并
在连接断开时清除，不写 journal/日志/配置。二维码只在「等待/已扫描」阶段存在，
通过已鉴权的管理端点返回；登录确认后按现有 `LoginInfo` 核验流程绑定。
`onQRCodeLoginSucceed` 的账号核对失败不绑定；已确认登录后的断开/失败按既有撤权边界输入，
未知回调只记有界审计，不自动重连或重发。2026-12-26 现场观察到正常扫码登录后官方 shell 也会发出
`onLogoutSucceed`（主窗口仍保持登录），因此 `confirmed` 阶段该回调只做固定审计，不转换为离线或
撤权输入；未确认阶段 observer 清除待扫二维码并进入 `offline(logout)`。owner 停止在移除 listener
的同时清除 bridge resident 登录快照与刷新请求，避免短暂保留二维码。

现场验收范围查 progress 和对应台账。
`Queued`、`NativeStarted`、`BusinessAccepted` 与带稳定身份的业务成功是不同证据。
consumer、会话、core 状态和 OneBot 输出都要分别核对，不能凭某个类型名推断端到端语义。

## Linux 登录控制面与 P3 桥接平台

[caligo-linux](../../crates/caligo-linux/src/lib.rs) 提供最小 Linux 登录控制面并装配 P3 bridge 平台，
不修改 Windows 命名管道/daemon 合同：复用 `caligo-model::login` 状态模型与共享
`login_observer.js`（由 [scripts/linux-login/](../../scripts/linux-login/README.md) 的 loader 注入官方
Linux QQ 进程），通过私有 Unix domain socket + 每轮 token 的 NDJSON 协议交换内存登录状态/二维码与显式
`refresh`/`verify`/`rebind`/`stop` 命令。管理 HTTP 只监听容器回环（Bearer、Host/Origin、CSP、no-store、
无外网资源/浏览器存储），Docker 浏览器访问经受审计反向代理且只接受回环 `public-authority`。
二维码只在内存并由鉴权登录端点返回，生命周期账本只记固定标签。

P3 将共享 [caligo-core](../../crates/caligo-core/src/daemon.rs) 迁移到 Unix domain socket transport
（[transport/unix.rs](../../crates/caligo-core/src/transport/unix.rs)，Windows 命名管道实现保留），由
`caligo-linux manage` 启动 core daemon 与 OneBot HTTP/WS/SSE/MCP；[bridge-agent.js](../../scripts/linux-login/bridge-agent.js)
在准入通过且登录确认后连接 v3 bridge IPC，声明登录/资料、好友/群/群资料/成员/UID 映射、精确消息/语音/图片/转发
查询，以及文本/富文本/语音/四格式图片/文件/视频/合并转发收发与精确回读（`getMultiMsg` 逐节点校验，未确认归
`Unknown` 不自动重发，markdown 出站关闭，入站视频/文件拒绝）；`P3Runtime` 按 `CALIGO_MEDIA_CONFIG` 加载
voice/video media tool（镜像内 vendored rust-silk 与 ffmpeg/ffprobe 生成 `/opt/caligo/voice-media.json`）；
[relay.rs](../../crates/caligo-linux/src/relay.rs) 提供容器 OneBot 公开端口到回环组件的受控 TCP 中继。
固定构建现场证据与未闭合边界（非管理员 @all 原生 121、含媒体转发 1404、128 KiB 下载上限、长期运行/掉线换号/
Debian apt 快照）见 [issue #43 P3 验收](../acceptance/2027-01-01-issue43-linux-p3-bridge.md) 与
[媒体/SILK 现场记录](../acceptance/2027-01-01-issue43-linux-media-rich-port.md)。

## 接收与 OneBot

- 原生捕获/规范化入口：[native_receive](../../crates/caligo-bridge/src/native_receive.rs)、
  [native_resident](../../crates/caligo-bridge/src/native_resident.rs)；核对每条记录身份、正文、时间来源。
- bridge 以 `wrapper_message` envelope 经 IPC 进入 daemon/actor 和
  [journal](../../crates/caligo-core/src/journal.rs)；[message_store](../../crates/caligo-core/src/message_store.rs)
  校验 envelope 后派生 `OneBotMessageProjection` 并写入 append-only JSONL，
  [Daemon](../../crates/caligo-core/src/daemon.rs) 将 store 暴露为 OneBot `StoreReader`，
  事件、`get_msg` 与 `get_forward_msg` 共用同一本地 `message_id`（入站 reply 按同会话
  `replayMsgId`/`replaySeq` 解析）。投影缺失或核对不一致时不会从 opaque UID、接收序号或
  观察时间合成身份/时间。固定构建入站事件、回复引用、跨 QQ 重启恢复与 24 小时记录见
  [文本验收](../acceptance/2026-11-24-feat-006-text-mvp.md) 与
  [持续运行验收](../acceptance/2026-11-25-feat-007-n5-release.md)。
- [onebot](../../crates/caligo-core/src/onebot.rs) 以共享 `ACTION_REGISTRY` 管理动作解析、
  权限标签与响应，[onebot_events](../../crates/caligo-core/src/onebot_events.rs) 转换事件，
  [onebot_http](../../crates/caligo-core/src/onebot_http.rs)、[onebot_transport](../../crates/caligo-core/src/onebot_transport.rs)、
  [onebot_sse](../../crates/caligo-core/src/onebot_sse.rs) 与 [onebot_mcp](../../crates/caligo-core/src/onebot_mcp.rs)
  提供 HTTP/WS/SSE/MCP 入口；[sdk](../../crates/caligo-core/src/sdk.rs) 提供复用同一 registry 的
  loopback HTTP 客户端；普通 `caligo.exe daemon`/`manage` 与 Linux P3 使用同一动作层与
  `StoreReader`。发送仅在强回执与持久 OneBot ID 同时具备时成功，异步别名与 `Unknown` 规则见
  [协议入口](onebot-app-entries.md)；产品整体完成门、未闭合边界与现场证据仍以
  [progress](../../progress.md) 与 [feature_list](../../feature_list.json) 为准。

## 改动前核对

- 身份：账号、宿主代次、会话代次、request/cookie/native ID 的作用域。
- 顺序：发送前预登记，回调终结一次，journal 持久化后才推进 ACK。
- 所有权：回调捕获 owned 数据、异步持有与停止排空按固定 ABI 合同执行。
- Wire：普通文本共享编码以 model 为入口，研究 @ 分支有独立支持边界。
- 版本：新增 payload/字段同时检查 IPC reader、journal 恢复与兼容拒绝路径。

具体场景与测试矩阵见
[N 阶段计划](../plans/2026-10-09-gitnexus-plan-caligo-snowluma-capability-parity.md) §8；
该计划的历史代码行号须重新定位，不能直接视为当前源码锚点。
