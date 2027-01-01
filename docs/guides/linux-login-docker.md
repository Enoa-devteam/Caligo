# Linux 有头登录 Docker 控制面（P2）

适用：在 Linux x86_64 容器中固定官方 QQNT 有头运行，并通过 Caligo Linux
登录控制面观察二维码、核对/绑定账号和显式刷新/重绑。**P2 范围仅登录控制面**：
消息桥接、OneBot 动作、发送路径与未确认发送账本属于 P3，本页不声称这些能力。
命令见 [scripts/linux-login/README.md](../../scripts/linux-login/README.md)。
Windows 命名管道与管理页合同保持不变，见 [管理 UI](management-ui.md) 与
[账号管理](account-management.md)。

## 固定构建与镜像

- 官方 Linux QQNT：`3.2.36-55723`（`QQ_3.2.36_261216_amd64_01.deb`，SHA-256
  `68da7d61a0798f79e65788fb8c07497e1800954c3b7110e510a576d21312f48c`），运行前/后
  核对 `qq`、`wrapper.node`、`major.node`、`application.asar`、`package.json` 与
  `app_launcher/*` 哈希，`/opt/QQ` 对运行用户只读且不执行自动更新。
- 基础镜像：`debian:bookworm@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6`；
  构建阶段：`rust:1.97.1-bookworm@sha256:0e2bcaef56d041a486784e54104a81aebe0da44bd03019bd70bc0401e42e4a97`。
- 构建上下文由 `run.sh build <deb>` 在 ignored `local-evidence/` 中组装，固定 DEB 哈希
  不匹配直接拒绝；产物镜像 `caligo-linux-login:3.2.36-55723`。DEB 不入库。
- loader 使用 issue #41 的同一 `LD_PRELOAD` 内存 `package.json` 入口链，只改内存读取，
  不改官方磁盘文件；`login-loader.js` 先 `require` 官方主入口，再加载 `login-agent.js`。

## 容器进程、启动与停止

1. 显示环境：`Xvfb :99` → session DBus → Openbox；可选 noVNC/x11vnc 默认关闭，
   `--vnc` 时只发布会话宿主 `127.0.0.1:6080`。
2. 官方有头 QQ：`/opt/QQ/qq --no-sandbox`（固定用户 `qq` uid 1000、hostname
   `caligo-qq-login`、`TZ=UTC`）。
3. 自有 loader/登录 agent：运行在 QQ Electron 主进程内，复用共享
   [`login_observer.js`](../../crates/caligo-bridge/src/login_observer.js) 状态机；
   `entrypoint.sh` 等待 `/run/caligo/agent-loaded`（最多 30s）后再启动 manager。
4. Caligo manager/core：`caligo-linux manage` 提供 agent IPC、回环管理 HTTP 与
   受审计反向代理；启动/停止顺序写入卷内 `logs/lifecycle.log`。
5. 停止顺序：manager（向 agent 发送 `stop` 移除原生 listener 并清理内存二维码）→
   QQ（TERM，超时 KILL）→ VNC → Openbox → DBus → Xvfb；同容器重启清理陈旧 X
   lock/socket 与陈旧 IPC 文件。健康检查用已鉴权 `/v1/overview` 并要求 agent 已连接。

## 卷、端口与固定标识

| 项 | 合同 |
|---|---|
| `/home/qq` | QQ 用户数据与历史登录列表；命名卷 `caligo-qq-home` 或宿主目录 |
| `/var/lib/caligo` | `config.json`、持久 `management.token`、登录生命周期 `journal/login-events.jsonl`、`logs/`；每轮临时 `agent.token` 启动生成、停止移除 |
| 宿主端口 | 仅 `127.0.0.1:${PUBLIC_PORT:-57600}` → 容器 `57600`（反向代理）；管理 HTTP 只监听容器内 `127.0.0.1:57601` |
| 固定身份 | 容器 hostname、用户 `qq`/1000、`TZ=UTC`；QQ 设备标识摘要由 agent 只读上报 SHA-256 |
| 凭据 | `management.token` 64 位十六进制、0600、日志/输出/仓库均不出现；用 `run.sh token <run-dir>` 显式读取 |

Docker 命名卷由镜像内目录初始化并保持 0700/0600；若用宿主绑定目录，目录必须由
容器内 uid 1000 可写且保持私有权限。重建卷后若 QQ 不能快速登录，控制台显示
「等待二维码」/「需要重新登录」并由操作者显式刷新扫码，即为明确重登流程。

## 浏览器访问与管理面安全

容器内管理 HTTP 只绑定 `127.0.0.1:57601`。浏览器经容器内反向代理访问：宿主
`127.0.0.1:57600` 映射到代理 `0.0.0.0:57600`，代理只接受规范化的回环
`--public-authority`（默认 `127.0.0.1:57600`）作为 `Host`、同源 `Origin` 与
`Sec-Fetch-Site: same-origin|none`，并把 `Host`/`Origin` 改写为回环上游；非回环
Host/Origin、跨站 metadata、非 JSON 写请求、超限请求均拒绝。代理不记录请求头、
凭据或路径。

管理面沿用 P0 合同：所有 `/v1/*` 需 `Authorization: Bearer <management.token>`；
精确 `Host`/同源 `Origin`；`GET /` 与白名单 `/assets/*` 免凭据；CSP
`default-src 'none'; script-src 'self'; style-src 'self'; img-src data:; connect-src 'self'`
（`data:` 仅用于当前二维码）；`Cache-Control: no-store`、`nosniff`、`X-Frame-Options: DENY`、
no-referrer、同源 COOP/CORP；无 CORS、无外网资源、无 `localStorage`/`sessionStorage`、
无 `innerHTML`/内联脚本。页面凭据只存内存，刷新/锁定后重新输入。

## 登录控制面与状态机

- 端点（账号 ID 为配置的唯一 QQ 号）：
  `GET /v1/overview`、`GET /v1/accounts`、`GET /v1/accounts/{id}`、
  `GET /v1/accounts/{id}/login`（仅此端点可能包含 `qr_png_base64`）、
  `POST /v1/accounts/{id}/login-refresh`（空 JSON `{}`，2s 冷却、单飞、已确认拒绝）、
  `POST /v1/accounts/{id}/verify-login`、`POST /v1/accounts/{id}/rebind`、
  `POST /v1/shutdown`。
- 状态：`connecting` / `waiting_qr` / `scanned` / `confirmed` / `expired` / `failed` /
  `offline`；`need_relogin` 在过期/失败/离线时为真，UI 显示「需要重新登录」。
- 二维码：仅在内存 `LoginStateSnapshot` 中存在，只在 `waiting_qr`/`scanned` 阶段经鉴权
  登录端点返回；其他阶段、失败/过期/离线/确认/断开/重绑后清除，不写日志、卷、镜像层或仓库。
- 账号绑定：observer 以 manager 下发的配置账号为准核对 `onQRCodeLoginSucceed` 的
  `uin/uid` 形状与匹配；不匹配/无效进入 `failed(account_mismatch|invalid_identity)`，
  `bound=false` 且不启动错误账号核验。确认后 UI 自动尝试最多 3 次 LoginInfo 核验，
  也可手动核验；核验绑定当前 agent 代次/登录代次，状态变化或断连即清除。
- 失败/断开：`onQRCodeSessionFailed(1,3)` → `expired(qr_expired)`，其余 → `failed(qr_session_failed)`；
  `onLoginDisConnected` → `offline(disconnected)` 并撤销已确认绑定；
  `onLoginState` 保守映射（`0` 仅 confirmed→offline/logout，`1` 仅 offline/failed/expired→connecting，
  `2`→failed/login_failed，`3/4`/未知/等待扫描中的 `0/1` 仅审计不变更）；`onLogoutSucceed` 固定审计。
  已确认后的状态变化/断连撤销绑定与核验缓存；`rebind` 是显式撤权/重新登录入口。
  不自动无限重试、不高速刷新二维码；`getQRCodePicture()` 仅在显式刷新/重绑时调用一次。

## Agent IPC 与持久边界

agent 与 manager 之间使用私有 Unix domain socket（`/run/caligo/login.sock`，目录 0700）
和每轮 64 位十六进制 `agent.token`（0600）的 NDJSON 协议（`hello`/`configure`/
`state`/`inventory`/`command`/`command_result`）。单次消息上限 256 KiB，只采用经过
`LoginStateSnapshot::validate` 的单调 revision 快照；未知/畸形消息断开连接并进入离线、
清除二维码。不修改 Windows named pipe 合同。

`/var/lib/caligo/journal/login-events.jsonl` 是 P2 登录生命周期追加账本（状态/绑定/
核验固定标签与 revision，无二维码/身份/昵称/凭据），重启保留前缀。P2 不含发送路径，
因此不会产生或吞掉未知发送状态；消息账本与未确认请求规则由 P3 承接，停止/重启不清空卷。

## 现场准入步骤

1. 核实指定测试账号与新鲜容器/卷；`run.sh build <deb>` 核对 DEB 哈希并记录镜像 ID。
2. `run.sh start <run-dir> --account <uin> --confirm-designated-test-instance`；
   等待 healthcheck 为 healthy；记录 hostname、卷、镜像/模块哈希与 `lifecycle.log`。
3. `run.sh token <run-dir>` 仅在操作者终端显示管理凭据；浏览器打开
   `http://127.0.0.1:57600/`（仅宿主回环），确认无凭据/错误 Host/Origin 被拒。
4. 等待二维码或点击「刷新二维码」；手机 QQ 扫码并确认；核对页面进入「已确认」、绑定
   配置账号并执行 LoginInfo 核验（不可用时如实显示边界）。
5. 验证过期/刷新、断连/重登与 `rebind`；用 `run.sh evidence <run-dir>` 复制日志、
   生命周期账本和健康状态到 ignored `local-evidence/`，不复制凭据/配置，不将二维码或
   身份原文写入仓库文档。
6. `run.sh stop <run-dir>` 验证停止顺序与卷保留；同卷重建后核对管理凭据持久、登录列表
   摘要与明确重登流程；不把 P2 证据外推为 P3 消息桥接能力。
