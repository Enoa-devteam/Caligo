# Linux 有头登录 Docker 控制面（P2/P3）

适用：固定 Linux x86_64 QQNT 有头运行、登录控制面（P2）与共享 Rust core/OneBot 桥接平台（P3）；
固定构建文本/查询与富文本/媒体/文件/视频/转发、SILK 编解码转码现场已通过（边界见验收记录）。
边界见 [issue #43 P3 验收](../acceptance/2027-01-01-issue43-linux-p3-bridge.md) 与
[媒体/SILK 移植与现场记录](../acceptance/2027-01-01-issue43-linux-media-rich-port.md)；Windows 命名管道与管理页合同不变，见 [管理 UI](management-ui.md) 与 [账号管理](account-management.md)；命令见 [scripts/linux-login/README.md](../../scripts/linux-login/README.md)。

## 固定构建与镜像
- 官方 Linux QQNT `3.2.36-55723`（`QQ_3.2.36_261216_amd64_01.deb`，SHA-256
  `68da7d61a0798f79e65788fb8c07497e1800954c3b7110e510a576d21312f48c`）；运行前后核对
  `qq`/`wrapper.node`/`major.node`/`application.asar`/`package.json`/`app_launcher/*`
  哈希，`/opt/QQ` 对运行用户只读。
- 基础镜像 `debian:bookworm@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6`；
  构建阶段 `rust:1.101.0-bookworm@sha256:2c873f08f668851095c2df73442a1a3097ba696d5a3ad46b05b52b69cf6b2e19`。
- `run.sh build <deb>` 在 ignored `local-evidence/` 组装上下文并拒绝哈希不匹配的 DEB；
  产物 `caligo-docker-package:3.2.36-55723`，DEB 不入库。可选 `CALIGO_APT_MIRROR=<host>`
  仅替换 APT 镜像主机（默认 `deb.debian.org`），不改变固定 DEB/基础镜像/Cargo.lock；
  Debian apt 包未做时间点快照固定。发布镜像：`ghcr.io/enoa-devteam/caligo-docker-package:0.6.0`
  （同源标签 `3.2.36-55723`、`latest`；0.5.0 及更早为 `caligo-linux-login`）；`docker pull` 后可按需 tag 为上面的本地镜像名。
- loader 使用 issue #41 的 `LD_PRELOAD` 内存 `package.json` 入口链，不改官方磁盘文件；
  `login-loader.js` 先 `require` 官方主入口，再加载 `login-agent.js` 与 `bridge-agent.js`。

## 精确版本准入（P3 起步）
- 固定清单 [linux-qq-3.2.36-55723.manifest.json](../contracts/linux-qq-3.2.36-55723.manifest.json)
  记录 `qq`/`wrapper.node`/`major.node`/`application.asar`/`package.json`/`app_launcher/index.js`/
  `app_launcher/launcher.js` 的精确 SHA-256 与大小，以及
  `baseline_id=qq-linux-3.2.36-55723`、`platform=linux-x64`；不套用 Windows 清单或偏移。
- `login-agent.js` 在任何 `process._linkedBinding('QQNT')`、监听、查询或发送前同步核对
  清单与 `/opt/QQ` 文件；缺失、非普通文件、大小或摘要不匹配时只上报 `admission.ok=false`
  与固定 `reason`/角色名，拒绝 `configure`/`refresh`/`verify`/`rebind` 且不加载观察者。
  管理面 `agent.admission` 显示 `baseline_id`/`trusted`/`reason`/`files_checked`/
  `mismatch_roles`；登录账本只追加 `admission_verified`/`admission_rejected`。
- 只读工具：`caligo-linux verify-qq [--root /opt/QQ]` 校验清单文件（0 准入/2 拒绝）；
  `caligo-linux inspect-qq --pid <pid> [--root /opt/QQ]` 读取 `/proc/<pid>` 报告 exe、
  命令行、uid、启动 tick/UTC、`process_generation`（`pid@start_unix_ms`）、映射
  `wrapper.node`/`major.node` 实际哈希与 `allowed`/`reason`。只读、不调用 QQ 函数；
  记录见 [issue #43 准入片段](../acceptance/2027-01-01-issue43-linux-manifest-admission.md)。

## P3 bridge / OneBot 装配
- `caligo-linux manage` 同时启动共享 `caligo-core` daemon：私有 Unix socket
  `/run/caligo/core-bridge`、`/run/caligo/core-control`（0600），以 P2 每轮 `agent.token`
  认证 v3 bridge Hello；core 用 `/var/lib/caligo/core/`（0700）保存 journal/message store，
  并在回环端口启动 OneBot HTTP/WS/SSE/MCP。Windows named pipe/`caligod` 合同不变。
- `bridge-agent.js` 与登录 agent 共用准入结果；仅在 P2 observer `confirmed` 后注册
  `NodeIKernelMsgListener` 并连接 core。声明全部查询与会话发送 capability（登录/资料/好友/群/
  成员/映射/消息/语音/图片/转发查询；文本/语音/图片/回复/提及/表情/JSON/转发/视频/文件及图片格式）；
  `sendMsg`/`multiForwardMsgWithComment` + add/update + `getMsgsByMsgId`/`getMultiMsg` 精确回读后
  上报 self-sent wrapper 事件与 `SendResult`；入站富文本/图片/语音归一化、入站视频/文件拒绝；未确认归
  `Unknown` 不自动重发，markdown 出站保持关闭；core 重连保留 listener，显式停止才移除。
- 容器内部 OneBot 只监听回环 5710/6710/6711/6712；entrypoint 启动公开中继绑定容器
  `0.0.0.0:5700/6700/6701/6702`，`run.sh --onebot-{http,ws,sse,mcp}-port <端口>` 仅发布
  宿主 `127.0.0.1`。OneBot 使用持久 `management.token` 作为 Bearer；中继不改协议字节，
  鉴权与大小/格式边界仍在 OneBot 组件。
- 管理 overview 报告 `linux_p3`/`message_bridge`/`onebot_actions`/`send_path`；P2 凭据/二维码/账本边界不变。
  登录离开 `confirmed` 时 bridge 先发送 offline 登录状态（core 撤权/降级）再优雅断开，不自动重放未知请求。
  镜像含 vendored rust-silk（`7d4fd9e`，`silk-sdk 1.0.9.6`）、`caligo-media` 与 `ffmpeg`/`ffprobe`，构建时生成
`/opt/caligo/voice-media.json`（0444，`CALIGO_MEDIA_CONFIG`），P3 runtime 加载 voice/video media tool 与 SILK
编解码器（`/var/lib/caligo/media-jobs`）。最终镜像现场已通过查询/文本/富文本/图片/语音/文件/视频/转发与停止；
边界（@all 管理员现场通过/非管理员原生 121、含媒体转发 1404、markdown 关闭、128KiB 下载上限）见 [媒体/SILK 现场记录](../acceptance/2027-01-01-issue43-linux-media-rich-port.md)。

## 容器进程、启动与停止
1. 显示栈：`Xvfb :99` → session DBus → Openbox；可选 noVNC/x11vnc 默认关闭，`--vnc` 时
   只发布会话宿主 `127.0.0.1:6080`。
2. 官方有头 QQ：`/opt/QQ/qq --no-sandbox`（用户 `qq` uid 1000、hostname `caligo-qq-login`、
   `TZ=UTC`）。
3. 自有 loader/agent 在 QQ Electron 主进程内：登录 agent 复用共享
   [`login_observer.js`](../../crates/caligo-bridge/src/login_observer.js)，bridge agent
   仅在准入通过且登录确认后连接 P3 core；entrypoint 等 `/run/caligo/agent-loaded`（≤30s）
   后启动 manager。
4. manager/core：`caligo-linux manage` 提供登录 agent IPC、回环管理 HTTP+受审计反向代理、
   core bridge/control socket 与 OneBot 回环监听/可选中继；启动/停止写入
   `logs/lifecycle.log`。
5. 停止顺序：manager（向登录/bridge agent 发 stop，移除原生 listener、清内存二维码、优雅
   结束桥接）→ core/OneBot 停止 → QQ（TERM，超时 KILL）→ VNC → Openbox → DBus → Xvfb；
   同容器重启清理陈旧 X lock/socket/IPC。健康检查用鉴权 `/v1/overview` 且要求 agent 已连接。

## 卷、端口与固定标识
| 项 | 合同 |
|---|---|
| `/home/qq` | QQ 用户数据与历史登录列表；命名卷 `caligo-qq-home` 或宿主目录 |
| `/var/lib/caligo` | `config.json`、持久 `management.token`、登录账本 `journal/login-events.jsonl`、P3 `core/`（journal/message store，0700/0600）、`logs/`；每轮临时 `agent.token` 启动生成、停止移除 |
| 宿主端口 | `127.0.0.1:${PUBLIC_PORT:-57600}` → 容器 `57600`（管理代理）；可选 `--onebot-{http,ws,sse,mcp}-port` 只映射宿主 `127.0.0.1` 到容器 `5700/6700/6701/6702`（中继转到回环 OneBot 5710/6710–6712）；管理 HTTP 仅容器 `127.0.0.1:57601` |
| 固定身份 | hostname、用户 `qq`/1000、`TZ=UTC`；QQ 设备标识摘要由 agent 只读上报 SHA-256 |
| 凭据 | `management.token` 64 位十六进制、0600，不出现在日志/输出/仓库；`run.sh token <run-dir>` 显式读取；同一 Bearer 用于 OneBot 回环 API |

命名卷由镜像内目录初始化并保持 0700/0600；宿主绑定目录须由容器内 uid 1000 可写且私有。
重建卷后若 QQ 不能快速登录，控制台显示「等待二维码」/「需要重新登录」，由操作者显式刷新扫码。

## 浏览器访问与管理面安全
容器管理 HTTP 只绑定 `127.0.0.1:57601`。浏览器经容器反向代理访问：宿主
`127.0.0.1:57600` → 代理 `0.0.0.0:57600`，代理仅接受规范回环 `--public-authority`
（默认 `127.0.0.1:57600`）作为 `Host`、同源 `Origin`、`Sec-Fetch-Site: same-origin|none`，
并把 `Host`/`Origin` 改写为回环上游；非回环 Host/Origin、跨站 metadata、非 JSON 写请求、
超限请求拒绝，代理不记录请求头/凭据/路径。所有 `/v1/*` 需 `Authorization: Bearer
<management.token>`；`GET /` 与白名单 `/assets/*` 免凭据；CSP
`default-src 'none'; script-src 'self'; style-src 'self'; img-src data:; connect-src 'self'`
（`data:` 仅当前二维码）；`Cache-Control: no-store`、`nosniff`、`X-Frame-Options: DENY`、
no-referrer、同源 COOP/CORP；无 CORS/外网资源/`localStorage`/`sessionStorage`/内联脚本；
页面凭据只存内存。

## 登录控制面与状态机

- 端点：`GET /v1/overview`、`/v1/accounts`、`/v1/accounts/{id}`、
  `/v1/accounts/{id}/login`（仅此端点可能含 `qr_png_base64`）、
  `POST /v1/accounts/{id}/login-refresh`（`{}`，2s 冷却/单飞/已确认拒绝）、`verify-login`、
  `rebind`、`POST /v1/shutdown`。
- 状态：`connecting`/`waiting_qr`/`scanned`/`confirmed`/`expired`/`failed`/`offline`；
  过期/失败/离线时 `need_relogin=true`。
- 二维码只在内存 `LoginStateSnapshot`，仅 `waiting_qr`/`scanned` 经鉴权登录端点返回；
  其他阶段及失败/过期/离线/确认/断开/重绑后清除，不写日志、卷、镜像层或仓库。
- 账号绑定：observer 按 manager 下发账号核对 `onQRCodeLoginSucceed` 的 `uin/uid`；
  不匹配/无效进入 `failed(account_mismatch|invalid_identity)`、`bound=false` 且不启动错误
  账号核验。确认后 UI 自动尝试最多 3 次 LoginInfo 核验，也可手动核验；绑定当前 agent
  代次/登录代次，状态变化或断连清除。
- 失败/断开：`onQRCodeSessionFailed(1,3)` → `expired(qr_expired)`，其余 →
  `failed(qr_session_failed)`；`onLoginDisConnected` → `offline(disconnected)` 并撤销绑定；
  `onLoginState` 保守映射（`0` 仅 confirmed→offline/logout，`1` 仅 offline/failed/expired→
  connecting，`2`→failed/login_failed，`3/4`/未知仅审计；等待扫描中的 `0/1` 不变更）；
  `onLogoutSucceed` 固定审计。`rebind` 显式撤权/重登；不自动无限重试，`getQRCodePicture()`
  仅在显式刷新/重绑时调用一次。

## Agent IPC 与持久边界

登录 agent 与 manager 使用私有 Unix socket `/run/caligo/login.sock`（目录 0700）与每轮
64 位十六进制 `agent.token`（0600）的 NDJSON 协议（`hello`/`configure`/`state`/
`inventory`/`command`/`command_result`）；单消息 ≤256 KiB，只采纳通过
`LoginStateSnapshot::validate` 的单调 revision；未知/畸形消息断开并离线清二维码。
`/var/lib/caligo/journal/login-events.jsonl` 只记状态/绑定/核验固定标签与 revision，无
二维码/身份/昵称/凭据，重启保留前缀。`bridge-agent.js` 使用独立 `/run/caligo/core-bridge`
的二进制 CLG1 v3 帧（Hello 携带 account/host_nonce/UTC 创建时间/`session_generation`/
固定 `qq-linux-3.2.36-55723` 基线与 capabilities）；core 账本/消息索引在
`/var/lib/caligo/core/`，停止/重启不清卷；`Unknown` 只落一次，不自动重发。

## 现场准入步骤

1. 核实指定测试账号与新鲜容器/卷；`run.sh build <deb>` 核对 DEB 哈希并记录镜像 ID。
2. `run.sh start <run-dir> --account <uin> --confirm-designated-test-instance`；等 healthcheck
   为 healthy；记录 hostname、卷、镜像/模块哈希与 `lifecycle.log`。
3. `run.sh token <run-dir>` 仅在操作者终端显示管理凭据；浏览器打开
   `http://127.0.0.1:57600/`（仅宿主回环），确认无凭据/错误 Host/Origin 被拒。
4. 等二维码或点「刷新二维码」；手机 QQ 扫码确认；核对页面「已确认」、绑定配置账号并执行
   LoginInfo 核验（不可用时如实显示边界）。
5. 验证过期/刷新、断连/重登与 `rebind`；`run.sh evidence <run-dir>` 复制日志、登录账本和
   健康状态到 ignored `local-evidence/`，不复制凭据/配置，不把二维码/身份原文写入仓库文档。
6. `run.sh stop <run-dir>` 验证停止顺序与卷保留；同卷重建后核对凭据持久、登录列表摘要与
   明确重登流程。
7. P3 现场（需指定登录与测试对端）：`run.sh start ... --onebot-http-port <宿主回环端口>` 等可选映射；
   扫码确认后经宿主回环 OneBot 或 `docker exec` 调用查询/上传/发送动作，与对端核对文本/富文本/
   图片/语音/文件/视频/转发、SSE/WS/MCP、`get_msg`/账本并记录哈希/镜像/容器 ID/样本与边界。
