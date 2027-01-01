# Issue #42 Linux 有头登录 Docker 控制面（P2）

日期：2027-01-01。目标：把 issue #41 验证过的固定 Linux QQNT 有头登录链路打包为可重复 Docker
运行单元，并交付 Caligo Linux 登录控制面（管理 HTTP/WebUI、终端入口、二维码/账号核对/绑定/
状态管理、最小 Linux agent IPC 与配置面）。**仅 P2 登录控制面**；消息桥接、OneBot 动作、发送
路径与未确认发送账本属于 #43/P3，本记录不声称这些能力。

## 结论与证据边界

- **现场通过（固定构建 `3.2.36-55723`，最终镜像 `sha256:430ee33e…63ee76`）**：
  - 新容器冷启动后管理页（经宿主 `127.0.0.1:57600` → 容器内受审计反向代理 → 回环管理
    HTTP）显示真实二维码（147×147 PNG，`waiting_qr` 修订 #3），约 117s 后真实
    `onQRCodeSessionFailed(1,3)` 进入 `expired/qr_expired` 并清空二维码；UI「刷新二维码」与
    `POST /login-refresh` 均可再取新码。
  - 操作者使用测试账号手机 QQ 扫码并确认后，状态 `scanned` → `confirmed`（修订 #9）、
    `bound=true`；UI 自动 `verify-login` 通过同一 Electron 进程只读 profile/LoginInfo 核验返回
    `verified=true` 且存在昵称（昵称原文不写入仓库/账本/日志）；手动 `verify-login` 仍 `200 verified`；
    确认后 `login-refresh` 返回 `409 登录已确认，无需刷新二维码`。
  - **不匹配现场拒绝**：gen3 配置期望账号 `10001`，操作者用真实测试账号 `1694717255` 扫码确认后
    `onQRCodeLoginSucceed` 映射 `failed/account_mismatch`（修订 #7），`bound=false`、
    `verified=false`、`need_relogin=true`、二维码清空；账本记录 `binding_rejected`，UI 显示
    「需要重新登录 · 失败 / 登录账号与配置账号不一致，未绑定」；未绑定或核验错误账号。
  - **撤回/重绑**：`POST /rebind` 清空绑定/核验并重置观察代次，返回 `connecting` 修订 #1
    (`bound=false`, `verified=false`, `verification_detail=rebind_required`)，约 2s 后由显式
    请求得到新二维码 `waiting_qr` 修订 #2；账本记录 `binding_revoked`、`rebind_requested`、`saved_login_observed`。
  - **卷/固定身份持久化**：同容器 restart 与新容器 gen2（同 hostname/卷）均健康；管理凭据文件
    SHA-256 `45cc4e57…f2f4f` 与 `config.json` SHA-256 `ba386f06…8fe3f` 保持不变；生命周期账本
    前缀 2,868 bytes 逐字节保留（重启后续写至 3,447 bytes）；QQ 历史登录列表经 agent 只读上报仍为
    1 项且匹配配置账号；设备 GUID 摘要登录后稳定为 `cc282c3b…bf923`（重启/重建一致；首轮登录前 UI
    曾显示不同前缀 `1786571dbf06…`，沿用 #41 的首次变化观察）；冷启动进入 `waiting_qr` 且二维码
    未自动生成，UI 明确提示「发现历史登录记录，仍需重新扫码登录」，操作者显式刷新后重新登录即重登流程。
  - **停止顺序与账本**：`docker stop` 后 `lifecycle.log` 记录 `stop_manager_requested` →
    `manager_stopped` → `stop_qq_requested` → `qq_stopped` → `stop_display_stack` →
    `entrypoint_stopped`，容器 `Exited (0)`；P2 无发送路径，不会产生或吞掉未知发送状态；登录生命周期
    账本为追加 JSONL（固定标签/revision，无二维码/身份/昵称/凭据），消息账本与未确认请求规则由 P3 承接。
- **管理面安全现场证据**：无凭据/错凭据 `401`；错误 `Host`、跨源 `Origin`、`Sec-Fetch-Site: cross-site`
  均 `403`；合法同源 `Origin` `200`；响应含 CSP（`img-src data:`）、`Cache-Control: no-store`、
  `X-Frame-Options: DENY`、`Referrer-Policy: no-referrer`；二维码只在已鉴权 `GET /v1/accounts/{id}/login`
  的 `waiting_qr`/`scanned` 阶段出现，`overview`/`accounts`/详情不含 `qr_png_base64` 或二维码原文；
  日志与账本不含管理凭据、二维码字段或昵称；扫码后 UI 无 localStorage/sessionStorage；容器内
  `127.0.0.1:57601`（管理 HTTP）与 `0.0.0.0:57600`（反向代理）监听，Docker 端口映射仅宿主
  `127.0.0.1:57600`；卷内 `config.json`/`management.token`/账本文件 `0600`、目录 `0700`（所有者 `qq`）。
- **镜像与固定构建**：官方 DEB SHA-256 `68da7d61…12f48c`，基础镜像
  `debian:bookworm@sha256:b67460…9e6`，构建阶段
  `rust:1.97.1-bookworm@sha256:0e2bcaef…4a97`；`/opt/QQ` 对运行用户只读，`qq-sha256.txt` 逐项
  与 DEB 解包值一致（见下表）。最终镜像 ID `sha256:430ee33e739cfa5b1a8294dad9e5b12bbde8e350c3a9d1cbf6f392d8ad63ee76`。
- **未闭合/明确边界**：P2 一容器一 QQ 账号，多账号容器与消息桥接/查询/收发送由 P3 交付；不引入第三方
  QQ 后端、不复制 anti-detection/napi2native 绕过能力，不保证风控结果；`onLoginDisConnected`/`onLoginFailed`/
  `onLoginConnecting` 仍未现场独立触发（状态机/撤权由离线测试与 P0/P1 边界覆盖）；Debian apt 仓库包
  未做时间点快照固定（基础镜像、DEB、Cargo.lock 与最终镜像 ID/388 包清单已记录，后续重建可能取到
  bookworm 安全更新）。终端入口显示状态与命令但不打印二维码原文（二维码经鉴权管理页查看）。

## 固定文件哈希与镜像

| 文件（`/opt/QQ/`） | SHA-256 |
|---|---|
| `qq` | `92f08900c72ec528122659f61bd91aa30774427a3a52e1686175eb9f369efc6f` |
| `resources/app/wrapper.node` | `5a8a031ed53f591c7a4a9f5adc52f6cc5eff70f3d5dea83e94f30da9c8789513` |
| `resources/app/major.node` | `9201193bc5d3f95e8e5a5edea145050616bff8bf2f2e28d764b5fe5736189c9a` |
| `resources/app/application.asar` | `49614e9542759bd84d5d69239f42382e7aa45d47b05f906026a51b4cf8c6ccda` |
| `resources/app/package.json` | `1b748f5b8acc1d496daf4abf390ee424cd66c67197be415bd2f517bf86e0ded4` |
| `resources/app/app_launcher/index.js` | `1c3f92e9da772b2578803f0e2847d3667363165b7f8a77e4869c060ce21596ab` |
| `resources/app/app_launcher/launcher.js` | `73fead6127b61333019a68c07a148b7760d1d26f4408512a740be38fd6934404` |

容器固定：hostname `caligo-qq-login`、用户 `qq`（uid/gid 1000）、`TZ=UTC`、`DISPLAY=:99`。
卷：`/home/qq`（QQ 数据）与 `/var/lib/caligo`（配置、持久管理凭据、登录生命周期账本、日志）。
启动顺序（`logs/lifecycle.log`）：`entrypoint_start` → `display_ready` → `qq_started` →
`agent_loaded_marker=1` → `manager_started`；健康检查为已鉴权 `/v1/overview` 且要求 agent 已连接。

## 现场轮次（原始证据在本机 ignored `local-evidence/linux-login-issue42-20270101/`）

| 轮次 | 容器 / 镜像 | 结果摘要 |
|---|---|---|
| gen1（新卷 `caligo-issue42-qq-20270101` + `caligo-issue42-data-20270101`，image `430ee33e…`，container `85f6604c…`） | `caligo-linux-login-gen1` | 冷启动 healthcheck `healthy`；管理页显示真实 147×147 二维码（修订 #3）并截图确认；真实过期（约 117.4s→`expired/qr_expired` 修订 #4，`qr_png_base64=null`、`need_relogin=true`）；UI 刷新得到修订 #5；测试账号扫码确认（`scanned`→`confirmed` 修订 #9，`bound=true`），UI 自动 `verify-login` 成功（`verified=true`，有昵称）；确认后 refresh `409`；`rebind` `200` 并回到 `connecting` 修订 #1/新码 `waiting_qr` 修订 #2；停止顺序与 `Exited (0)` 已记录。 |
| gen1 restart（同容器 `docker start`） | `caligo-linux-login-gen1` | X lock 清理后再次 `healthy`；凭据/配置 SHA-256 不变；账本前缀保留；`saved_login={count:1,matches_expected:true}`；设备摘要 `cc282c3b…bf923`；`waiting_qr` 无自动二维码，需显式刷新。 |
| gen2（同卷同 hostname 新容器 `8fa71da9…`） | `caligo-linux-login-gen2` | `healthy`；凭据/配置 SHA-256 同 gen1；账本前缀 2,868 bytes 逐字节保留并续写至 3,447 bytes；`saved_login={count:1,matches_expected:true}`；设备摘要 `cc282c3b…bf923` 与 restart 一致；`waiting_qr`、`qr_present=false`，明确重登流程。 |
| gen3-mismatch（新卷 `caligo-issue42-qq-mismatch-20270101` + data，image `430ee33e…`，container `ed06bd6b…`，期望账号 `10001`） | `caligo-linux-login-gen3-mismatch` | 操作者用 `1694717255` 扫码确认触发真实 `onQRCodeLoginSucceed` 账号不匹配：`failed/account_mismatch` 修订 #7，`bound=false`、`verified=false`、`need_relogin=true`、二维码清空；账本 `binding_rejected`；UI 显示未绑定/不一致；停止 `Exited (0)`。 |
| 终端入口（一次性容器，image `430ee33e…`） | `docker run --rm --entrypoint /bin/bash … manage --terminal` | 打印终端状态行与命令提示，输入 `q` 正常退出 0；不打印二维码原文。 |

所有容器已停止（`Exited (0)`）；`evidence` 仅复制日志、生命周期账本与健康 JSON，不复制管理凭据/
配置；临时二维码 PNG 在扫码后已清理，不进仓库或镜像层。

## Done criteria 状态

| # | 条目 | 状态 | 证据 |
|---|---|---|---|
| 1 | 新容器冷启动后，Caligo 管理页能拿到真实二维码，测试账号扫码登录成功 | **现场通过** | gen1 管理页/UI 显示真实 147×147 PNG 二维码、真实过期/刷新、扫码确认 `confirmed` 修订 #9；API 与 UI 均记录 |
| 2 | 账号核对/绑定正确；不匹配或失败不绑定、不启动错误账号 | **现场通过** | gen1 匹配绑定并 LoginInfo/profile 核验成功；gen3 真实扫码不匹配进入 `failed/account_mismatch`、`bound=false`、`verified=false`、`binding_rejected`；离线 Node/Rust 测试另覆盖 `invalid_identity`/失败/断连 |
| 3 | 保留卷和固定身份重启/重建容器后，登录状态与数据按预期恢复或给出明确重登流程 | **现场通过** | 同容器 restart 与新容器 gen2：凭据/配置 SHA-256 一致、账本前缀逐字节保留、历史登录列表 1 项匹配、设备摘要稳定；进入 `waiting_qr` 无自动二维码并提示仍需重新扫码（显式刷新重登） |
| 4 | 管理面鉴权、Host/Origin、二维码不泄露有离线/现场证据 | **现场通过** | 现场 401/403/200 矩阵、CSP/no-store/headers、二维码仅鉴权登录端点且过期/确认/失败/断连清除、overview/accounts/日志/账本无二维码/凭据/昵称；离线 Rust `caligo-linux` 管理/代理/IPC/状态测试 |
| 5 | 镜像、配置、命令与现场证据可复现，边界和未闭合项如实记录，不虚报消息桥接能力 | **通过（含边界）** | 固定基础镜像/DEB/模块哈希/Cargo.lock/构建命令，镜像 ID 与 dpkg 包清单、卷/端口/启动停止/健康检查与准入步骤已文档化；明确 Debian apt 非时间点快照、P3 消息桥接未包含、断开三类回调仍属未独立现场触发边界 |

## 实现位置

| 层 | 文件 | 行为 |
|---|---|---|
| Linux 控制面 | [crates/caligo-linux/](../../crates/caligo-linux/src/lib.rs) | `config`（单一配置/私有文件/0600 凭据/随机 token）、`control`（登录状态机、绑定、LoginInfo 核验缓存、显式刷新冷却/重绑/撤权、二维码仅内存）、`journal`（登录生命周期追加账本）、`management`（回环 HTTP/API/UI，Bearer/Host/Origin/CSP/no-store）、`proxy`（受审计回环 public-authority 反向代理）、`ipc`（Unix socket + token NDJSON 协议）、`ui`（嵌入白名单 WebUI，无外部资源/存储/innerHTML）、CLI（`init`/`manage`/`terminal`/`healthcheck`） |
| 容器脚本 | [scripts/linux-login/](../../scripts/linux-login/README.md) | `Dockerfile`（pinned builder/base/QQ DEB、只读 `/opt/QQ`、HEALTHCHECK）、`caligo_loader.c`（issue #41 同源 shim + 绝对 `/opt` main 归一）、`login-loader.js`/`login-agent.js`（复用共享 `login_observer.js`；hello/configure/state/inventory/command；显式 refresh/verify/rebind/stop；不写二维码/身份日志）、`entrypoint.sh`（显示环境→QQ→agent marker→manager，反向停止，生命周期日志）、`run.sh`/`compose.yaml`（构建/启动/状态/凭据/日志/证据/停止/清理，宿主端口仅回环） |
| 离线合同 | `crates/caligo-linux/src/**` 单元测试、[scripts/linux-login/login-agent.test.mjs](../../scripts/linux-login/login-agent.test.mjs)、[管理/代理/IPC 测试](../../crates/caligo-linux/src/management.rs) | Windows 16 项（Linux 20 项含 Unix socket IPC）、Node agent 测试 1 项；覆盖状态机/绑定额定/撤权/重绑、QR 生命周期、管理 Bearer/Host/Origin/CSP/headers/静态资源、代理 Host/Origin/跨站/上游回环/大小边界、Unix IPC token/状态/命令/断连、配置/凭据/账本 |
| 文档 | [指南](../../docs/guides/linux-login-docker.md)、[脚本 README](../../scripts/linux-login/README.md) | 镜像/卷/端口/浏览器安全访问/状态机/IPC/持久边界/现场准入步骤 |

## 现场中发现并修复

1. **loader main 路径**：Electron 相对 `resources/app` 解析 `package.json` 的 `main`，Dockerfile
   的绝对 `CALIGO_LOADER_MAIN=/opt/caligo/login-loader.js` 被拼成 `resources/app/opt/...` 找不到
   模块（首次 gen1 冷启动失败，未计入通过）。`scripts/linux-login/caligo_loader.c` 归一 `/opt/`
   路径为 `../../../…` 相对形式后修复，镜像重建成功。
2. **管理页 hidden 属性**：`.auth-view { display: grid }` 覆盖了 `hidden`，登录后认证卡片仍覆盖
   控制台；`app.css` 增加 `[hidden] { display: none !important; }` 并在静态合同测试断言。
3. **轮询忙标记**：前端原以共享 `busy` 表示 2s 轮询，导致「刷新二维码」按钮在轮询期间被禁用；
   改为独立 `polling` 状态后，现场点击刷新成功（修订 #5）并继续后续扫码流程。

## 验证命令与结果

- `cargo test -p caligo-linux --locked --offline --target-dir target-harness`（Windows 宿主）：
  **16 passed / 0 failed**；`cargo test -p caligo-linux --locked --offline` 于
  `rust:1.97.1-bookworm@sha256:0e2bcaef…4a97` 容器：**20 passed / 0 failed**（含 Unix socket IPC）。
- `node --test scripts/linux-login/login-agent.test.mjs`：**1 passed / 0 failed**（真实 observer +
  mock Electron/Unix socket；覆盖 QR/扫描/匹配确认/不匹配失败/verify/rebind/stop、无日志/凭据泄露）。
- `node --check scripts/linux-login/login-loader.js`、`node --check scripts/linux-login/login-agent.js`、
  `bash -n scripts/linux-login/entrypoint.sh`、`bash -n scripts/linux-login/run.sh`：通过。
- 镜像：`bash scripts/linux-login/run.sh build <QQ deb>` → 最终
  `image_id=sha256:430ee33e…63ee76`；现场启动/健康/停止/卷持久/安全/二维码/绑定/不匹配/重绑证据见上表与
  ignored `local-evidence/linux-login-issue42-20270101/`（`gen1/`、`gen2/`、`gen3-mismatch/`、
  `terminal-entry.log`、`image-dpkg-packages.txt`）。
- 文档：`./init.sh -Mode docs`（见 progress）；`git diff --check`。
