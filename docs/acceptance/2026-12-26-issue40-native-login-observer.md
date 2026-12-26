# Issue #40 原生登录接管：监听、二维码与管理页

日期：2026-12-26。目标：在固定 Windows QQ 9.9.36-53644 构建上，通过
`NodeIKernelLoginService` 观察官方 QQ 登录流程，把二维码和状态显示在本机管理页/终端，
并在手机确认后核对账号、接入现有 `LoginInfo` 核验与撤权边界。

## 结论与证据边界

- **2026-12-26 现场验收已执行（固定 9.9.36-53644，新鲜 QQ 主根）**：
  - 登录窗口阶段成功注册 Proxy listener、收到真实 `onQRCodeGetPicture`（显式刷新路径）、
   `onQRCodeSessionUserScaned`、`onQRCodeLoginSucceed`、`onQRCodeSessionFailed`（过期）、
   `onLoginState`(0/1/3)、`onLoginRecordUpdate`、`onQRCodeLoginPollingStarted`、`onLogoutSucceed`；
  - 产品管理页显示真实 147×147 PNG 二维码；手机扫码确认后账号核对通过，页面自动
    `verify-login` 成功显示「登录已核验」；真实二维码过期后进入「过期」并清除二维码，
    再次刷新恢复；保存的 owner report 未包含二维码原文；
  - 停止流程：管理页停止账号、`qq-entry-stop` 调用后记录 `login_observer_stop stopped` 与
    `shutdown closed via owner pump`，QQ 进程仍响应、bridge 按边界保留；全程零 Caligo 消息发送。
- **现场发现并已修正**：
  1. `addKernelLoginListener` 实际返回 `undefined`（不是参考类型里的数字），`removeKernelLoginListener`
     接收同一单值参数后正常移除；实现记录返回形状并原样回传，不再假设 ID 类型。
  2. 登录窗口 attach 时二维码已经存在，仅加 listener 不会补发 `onQRCodeGetPicture`；
     显式 `getQRCodePicture()` 返回 boolean `true` 并产生有效二维码回调，扫码登录仍成功。
     现场验证无冲突后，产品管理页增加用户点击的「刷新二维码」受控端点，默认仍不自动主动调用。
  3. 正常扫码登录后官方 headed shell 也会发出 `onLogoutSucceed`，而主 QQ 窗口仍保持登录；
     该回调已改为仅固定审计，不转换为离线或撤权输入（此前误映射会破坏正常登录）。
  4. `onQRCodeSessionFailed` 的过期样本确认 `(errType=1, errCode=3)` 映射 `expired/qr_expired`。
- **追加边界核验（2026-12-26）**：
  - 手机扫码后在手机端取消/拒绝登录：真实 `onQRCodeSessionFailed(1, 5, "")`，状态进入
    `failed/qr_session_failed` 并清空二维码；随后官方 shell 自动 `onQRCodeLoginPollingStarted(120, 2)`
    与 `onQRCodeGetPicture`，状态回到 `waiting_qr`（失败状态与恢复均现场核对）。
  - 主动 `abortPolling()`：返回 `true`，产生真实 `onQRCodeSessionFailed(7, 4, "")`，映射
    `failed/qr_session_failed`，listener 正常移除。
  - 主动 `connect()`：`getMsfStatus` 前后均为 `1`，返回 `true`，捕获真实 `onLoginConnected`；
    `cancel()` 返回 `undefined`、无回调；`destroy()` 返回 `undefined`，只产生 `onLogoutSucceed` 审计事件。
  - 官方“退出登录”会启动 `QQ.exe --relaunch` 新进程并结束旧进程；旧进程结束前未捕获
    `onLoginDisConnected`。系统断网由操作者明确拒绝；`session.offLine()` 0 参调用返回 `ERR:Error`
    （固定构建断言需 1 参，参数语义未证，未盲试）。
- **剩余现场边界**：`onLoginFailed`、`onLoginDisConnected`、`onLoginConnecting` 未在现场独立触发；
  其状态机/清理/撤权边界由离线 VM 与 core 集成测试覆盖。`onLoginState` 观察到数值 `0/1/3`，
  未据此猜测语义，保持固定回调名审计；未知码不自动重连/重发。
- 探针和产品默认路径默认 observer；只有经现场验证安全的显式 `getQRCodePicture` 通过管理端点按需调用，
  默认不调用 `initConfig`/`connect`、快速登录或 `passwordLogin`。research 探针的 `-Call`/`-LogoutTest`
  仅用于一次性实例边界实验，不进入产品默认路径。

## 实现位置

| 层 | 文件 | 行为 |
|---|---|---|
| 模型 | [login.rs](../../crates/caligo-model/src/login.rs) | `LoginStateSnapshot`/`LoginPhase`/`LoginDetail`；PNG base64 长度/字符集/PNG 签名前缀校验；阶段与 QR 清理约束 |
| IPC | [ipc_v3.rs](../../crates/caligo-model/src/ipc_v3.rs) | `BridgeMsg::LoginState { scope, state }`、`CoreToBridgeMsg::LoginRefresh { scope }`；不写 journal；错误 scope/过期 revision 拒绝 |
| bridge JS | [login_observer.js](../../crates/caligo-bridge/src/login_observer.js) | Proxy listener；有界方法表/回调形状/线程/顺序；observer 状态机；停止移除与停止后合成回调探针；显式刷新动作仅用于已请求路径 |
| bridge Rust | [login_observer.rs](../../crates/caligo-bridge/src/login_observer.rs) | 固定脚本入口、JSON 有界解析/白名单清洗、QR/身份字段校验、armed 旗标 |
| research 探针 | [login_probe.rs](../../crates/caligo-bridge/src/login_probe.rs)、[run.ps1](../../scripts/login-probe/run.ps1) | 一次 owner pump 会话窗口；记录事件/线程/顺序/方法表；只写有界局部结果，不写 QR/身份原文 |
| 上行/停止/刷新 | [resident.rs](../../crates/caligo-bridge/src/resident.rs)、[daemon_client.rs](../../crates/caligo-bridge/src/daemon_client.rs)、[qq_entry.rs](../../crates/caligo-bridge/src/qq_entry.rs)、[lib.rs](../../crates/caligo-bridge/src/lib.rs) | resident 内存快照与快速轮询；worker 修订推送/重连重放；刷新请求经 worker → resident → owner pump；owner 停止时先移除 login listener，失败隔离保留根 |
| core | [daemon.rs](../../crates/caligo-core/src/daemon.rs) | 仅内存缓存；scope/revision 校验；bridge 断连/停止清理；已确认后状态变化映射现有撤权；刷新请求仅接受当前 Active bridge |
| 管理面 | [management_http.rs](../../crates/caligo-core/src/management_http.rs)、[management_ui.html](../../crates/caligo-core/src/management_ui.html)、[manager.rs](../../crates/caligo-core/src/commands/manager.rs) | `GET /v1/accounts/{id}/login`、`POST /v1/accounts/{id}/login-refresh`（Bearer/Host/Origin/CSP/no-store）；登录面板/刷新按钮与终端状态行；确认后自动 `verify-login`（页面最多重试 3 次等待 QQ 会话就绪） |

## 回调与状态映射（含现场结果）

| 回调 | 状态/细节 | 现场/行为 |
|---|---|---|
| `onQRCodeGetPicture` | `waiting_qr`（`revision++`） | 现场确认键 `pngBase64QrcodeData`/`qrcodeUrl`/`expireTime`/`pollTimeInterval`；PNG data-URI 有效、`qrcodeUrl` https；只接受 PNG base64（最长 128 KiB，去 data-URI 前缀，校验 PNG 签名），原始 QR 只存内存 |
| `onQRCodeSessionUserScaned` | `scanned` | 现场参数 `[number 0, string(length≈154)]`；仅在 `waiting_qr`/`scanned` 生效；不从失败态复活 |
| `onQRCodeLoginSucceed` | `confirmed` 或 `failed` | 现场键 `account/mainAccount/uin/uid/nickName/gender/age/faceUrl`；uin 与配置账号一致、uid 为 `u_*` 形状即确认；不匹配/无效 -> `failed(account_mismatch\|invalid_identity)`，清 QR、不绑定 |
| `onQRCodeSessionFailed` | `expired`/`failed` | 现场确认 `(1,3,"")` -> `expired(qr_expired)`；`(1,5,"")`（手机取消）与 `(7,4,"")`（`abortPolling()`）-> `failed(qr_session_failed)` 并清 QR；随后官方 shell 可自动发新二维码回到 `waiting_qr` |
| `onLoginFailed` | `failed(login_failed)` | 清 QR；离线覆盖，现场未独立触发（QR 失败路径实际回调为 `onQRCodeSessionFailed`） |
| `onLoginDisConnected` | `offline(disconnected)` | 清 QR；已确认登录后的转换 -> `NetworkChanged`；离线覆盖；现场未独立触发（系统断网未执行，官方注销直接重启进程） |
| `onLogoutSucceed` | 仅固定回调审计 | **不改阶段、不清已确认状态、不触发撤权**；现场正常登录后与 `destroy()` 后均出现，主窗口保持登录 |
| `onLoginConnected` | 非等待/扫描/确认阶段 -> `connecting(connected)` | 现场由显式 research `connect()` 捕获（`getMsfStatus` 前后 1，返回 `true`）；`waiting_qr` 阶段保持阶段不变，仅记录事件；默认产品不主动调用 |
| `onLoginState` | 仅固定回调名审计 | 现场数值 `0/1/3`；语义未证实，不映射为离线/撤权，不自动重连/重发 |
| `onLoginRecordUpdate` / `onQRCodeLoginPollingStarted` / `onLoginConnecting` | Proxy 记录固定回调审计 | `onLoginRecordUpdate`/`onQRCodeLoginPollingStarted` 现场已观察；`onLoginConnecting` 现场未触发 |

撤权输入沿用 [登录会话撤权验收合同](2026-11-14-session-revocation.md) 的边界：
只有曾到达 `confirmed` 的同一 bridge scope，后续身份不符/无效映射 `IdentityChanged`，
`disconnected`/`login_failed` 映射 `NetworkChanged`；预登录阶段不撤销观察绑定。
进入非等待/已扫描阶段、确认、失败、过期、离线或 bridge 断开时，QR 在 bridge/core 两侧均清除。

## 现场证据（2026-12-26）

所有现场包均位于本机 ignored `local-evidence/`，含私有原始报告；仓库只保留脱敏摘要。
固定 manifest `local-evidence/n4-r2-r3-closure-20261107/manifest-qq-9.9.36-53644-pilot.json`
SHA-256 `a40f7746196b0414f4d153ec9ee3d9ce0512cc6991e40aa8a8785f062242ea8c`，加载模块
`QQNT.dll`/`major.node`/`wrapper.node` 精确 hash 与 manifest 一致；PE/backend 审计
`PASS_KNOWN_BACKEND_AND_TEMP_MODULE_GATE`；envscan 唯一命中、0 读取失败。

| 轮次 | PID / 创建时间（UTC） | 构建 | 结果 |
|---|---|---|---|
| 探针 gen1/gen2 | 39096 / 16820 | research r1/r2 | 启动阶段误判 listener 返回值（实为 `undefined`）；未注册成功，代次消耗不重试。证据在 `issue40-login-probe-20261226-gen1/gen2` |
| 探针 gen3 | 17976 / `2026-12-26T02:20:05.1787247Z` | research r3（EXE `108DFB23…A6302832`，bridge `30981E1F…E3872365`） | 仅 listener：未收到既有二维码的 `onQRCodeGetPicture`；真实 `onQRCodeSessionUserScaned`、`onLoginState`(0/1/3)、`onQRCodeLoginSucceed`(账号匹配)、`onLoginRecordUpdate`、`onLogoutSucceed`；`stop_probe=pass`，移除成功。证据 `issue40-login-probe-20261226-gen3/` |
| 探针 gen4（显式刷新） | 20476 / `2026-12-26T02:22:24.9265819Z` | research r4（EXE `3313A2FB…42922AFC`，bridge `718D6B4D…52271699`） | 干净单主根；`getQRCodePicture()` 返回 `true`；真实 `onQRCodeGetPicture`（PNG data-URI 814 字符、签名有效、`qrcodeUrl` https）；随后扫描确认、`onLoginState`/`onLogoutSucceed`；最终 `confirmed`，`stop_probe=pass`，零发送。证据 `issue40-login-probe-20261226-gen4-request-qr/` |
| 产品 gen1 | 34968 / `2026-12-26T02:28:09.5588750Z` | product r5 | 管理页真实刷新与 `onQRCodeGetPicture`/`waiting_qr` 已通过；临时管理器被测试 shell 的 30 秒后台期限终止，未完成扫码（测试方式问题）。证据 `issue40-product-field-20261226/` |
| 产品 gen2 | 38500 / `2026-12-26T02:30:40.1038795Z` | product r5（EXE `C472C655…FC4E1B15`，bridge `0D6D237E…0F44EC48`） | 管理页刷新显示 147×147 QR（`waiting_qr #2`）→ 约 106s 后真实 `expired(qr_expired #3)` 并清 QR → 再刷新 `waiting_qr #4` → 扫码 `scanned #5` → 确认 `confirmed #6`，D8 `listener_armed`，自动 `verify-login` 返回昵称并显示「登录已核验」→ 管理页停止账号、`qq-entry-stop` 记录 `login_observer_stop stopped` 与 `shutdown`，QQ 存活且 bridge 保留；零 Caligo 发送。证据 `issue40-product-field-20261226-gen2/`（`metadata.private.json`、`owner-report.jsonl` 等） |
| 探针 gen5/gen5b（准备失败，未 attach） | 28660 | research r6 | 测试命令路径转义导致加载后快照校验失败/后续发现 bridge 已映射，按已消耗处理；0 回调，不重试。证据 `issue40-login-probe-20261226-gen5*` |
| 探针 gen6（手机取消） | 37532 / `2026-12-26T02:46:00.3767243Z` | research r6 | 显式刷新后扫码并在手机取消：`onQRCodeSessionFailed(1,5,"")` → `failed/qr_session_failed` → 官方自动新 QR 回到 `waiting_qr`；`failed_observed`，`stop_probe=pass`。证据 `issue40-login-probe-20261226-gen6-phone-cancel/` |
| 探针 gen7（connect） | 23856 / `2026-12-26T02:49:00.2606640Z` | research r7（EXE `83E05DA9…6E110C93`，bridge `E34D0CDF…C08263E9`） | 二维码刷新后调用 `connect()`：status `1→1`、返回 `true`，捕获真实 `onLoginConnected`；`control_observed`，`stop_probe=pass`。证据 `issue40-login-probe-20261226-gen7-connect/` |
| 探针 gen8（cancel） | 16024 / `2026-12-26T02:51:56.9806627Z` | research r7 | `cancel()` 返回 `undefined`，status `1→1`，无回调，`control_observed`/`stop_probe=pass`。证据 `issue40-login-probe-20261226-gen8-cancel/` |
| 探针 gen9（destroy） | 21248 / `2026-12-26T02:53:20.7021897Z` | research r7 | `destroy()` 返回 `undefined`，只产生 `onLogoutSucceed` 审计事件，listener 仍可移除；`control_observed`/`stop_probe=pass`。证据 `issue40-login-probe-20261226-gen9-destroy/` |
| 探针 gen10（注销观察） | 19600 / `2026-12-26T03:04:57.4146112Z` | research r9（EXE `B1A29C2A…2CD0DCF9`，bridge `FE2EB41C…ADC1B41A`） | 确认后保留 30s 观察；用户官方退出登录使 QQ 启动新 `--relaunch` 进程并结束旧进程；增量结果文件捕获 11 个回调（含 `(1,3)` 自动刷新、扫码、确认、`onLogoutSucceed`），未出现 `onLoginDisConnected`，旧进程退出导致最终 stop 未执行（`status=running`）。证据 `issue40-login-probe-20261226-gen10-logout/` |
| 探针 gen11（abort-polling） | 28856 / `2026-12-26T03:08:11.2806717Z` | research r9 | `abortPolling()` 返回 `true`，真实 `onQRCodeSessionFailed(7,4,"")` → `failed/qr_session_failed`；`failed_observed`，`stop_probe=pass`。证据 `issue40-login-probe-20261226-gen11-abort-polling/` |
| 产品 gen3（默认构建） | 15292 / `2026-12-26T02:55:15.0916535Z` | product r8（EXE `CFA1042B…CB2215F3`，bridge `F9164CDD…E43814E4`） | 管理页刷新 147×147 QR、扫码确认、自动 `verify-login` 成功；默认 bridge 的 `qq-net-offline` 返回 `0x2`（research-only 导出关闭）；随后正常停止账号/owner stop/manager。证据 `issue40-product-field-20261226-gen3-session-offline/` |
| 产品 gen4（research 栈） | 24268 / `2026-12-26T03:00:15.6566742Z` | research r7 管理栈（EXE `83E05DA9…6E110C93`，bridge `E34D0CDF…C08263E9`） | 管理页刷新/扫码/自动核验成功；`qq-net-offline` 记录 `network_toggle ok=false ERR:Error`（`session.offLine()` 0 参，固定构建需 1 参）；用户官方退出后 QQ 重启为新进程，旧进程未捕获 `onLoginDisConnected`。证据 `issue40-product-field-20261226-gen4-network-toggle/` |

现场探针方法表关键结果（research gen4）：`NodeIKernelLoginService` 为 function，
`get` 为静态 function（JS `.length=0`），实例方法表含 `addKernelLoginListener`、
`removeKernelLoginListener`、`getQRCodePicture`、`getLoginList`、`initConfig`、`connect` 等
（绑定层上报 `.length=0`，wrapper 断言另证 1 参数）；`NodeIKernelLoginListener` 未导出（Proxy 对象）。
所有现场回调均运行在 owner tid，顺序单调；探针结果不含原始二维码/身份值，清理检查通过。
owner report/管理页日志未写入二维码或管理凭据；现场包内未发现 QR data URI/base64 原文。

## Done criteria 状态

| # | 条目 | 离线证据 | 现场状态 |
|---|---|---|---|
| 1 | 登录前/窗口注册监听并收到真实 `onQRCodeGetPicture` | Node VM、probe/CLI | **现场通过（显式刷新）**：登录窗口 attach 注册成功；已存在二维码不会自动补发，显式 `getQRCodePicture()` 后收到真实回调；产品按需刷新按钮已接入 |
| 2 | 管理页显示真实二维码，扫码确认 `onQRCodeLoginSucceed` 并核对配置账号 | VM、management HTTP/UI | **现场通过**：147×147 QR 显示；扫码确认、uin 匹配、`confirmed` 与自动 `LoginInfo` 核验成功 |
| 3 | 过期/失败/断开/刷新可核对；listener 移除；停止边界 | VM 状态机/停止后回调、core 撤权/断连、bridge stop | **部分现场通过**：真实过期 `(1,3)`、手机取消失败 `(1,5)`、`abortPolling` 失败 `(7,4)`、刷新、停止移除（`login_observer_stop stopped`）已现场；`onLoginDisConnected` 真实回调未现场触发（系统断网未执行，`offLine()` 需未证参数，官方注销直接重启进程）；`onLoginFailed`/`onLoginConnecting` 未独立触发，离线合同覆盖 |
| 4 | 登录成功后现有 `LoginInfo` 核验成功；QR/凭据不泄露 | 管理端点 no-store、仅内存、日志无原文、QR 清理单测 | **现场通过**：自动 `verify-login` 返回昵称；QR 未进入 owner report/日志/配置/仓库；零 Caligo 发送 |
| 5 | 证据记录精确模块 hash、PID/创建时间、本地证据目录与命令 | 探针/产品脚本记录 CLI/bridge/manifest SHA-256、PID/时间于 `local-evidence` | **现场通过**：gen3/gen4/gen6..gen11/product gen2/gen3/gen4 现场包与 `metadata.private.json` 含精确 hash、PID/创建时间、envscan/audit 与结果摘要 |

## 离线验证记录

- 2026-12-26 最终离线验证（`RUST_TEST_THREADS=1 CARGO_PROFILE_DEV_DEBUG=0`，普通完整性临时
  `--target-dir`）：
  - `cargo test --workspace --locked --offline`：**596 passed / 0 failed / 1 ignored**；
  - `cargo test --workspace --features caligo-core/research,caligo-cli/research --locked --offline`：
    **656 passed / 0 failed / 1 ignored**。
- 覆盖 `caligo-model` 登录模型、`caligo-bridge` observer Node VM/清洗/probe、`caligo-core` worker 修订推送/
  `LoginRefresh` 转发、daemon 状态与撤权、management HTTP 登录/刷新端点与 UI 静态合同。
- 说明：本机工作区/`target-harness` 继承沙箱 Low Mandatory Level；Rust 测试使用普通完整性临时 target
  或 `CARGO_PROFILE_DEV_DEBUG=0` 规避 MSVC `/Z7` 限制，不修改仓库脚本、DACL 或产品行为。

## 后续现场可选补证

- 剩余未独立触发的回调为 `onLoginFailed`、`onLoginDisConnected`、`onLoginConnecting` 与
  `onLoginState` 精确语义；`onQRCodeSessionFailed` 非过期码、`onLoginConnected` 已在边界轮次取得真实样本。
  `onLoginDisConnected` 需要一次真实网络中断（或在后续独立研究中证明 `offLine()` 1 参语义），当前操作者
  明确未授权系统级断网。
- 已消耗的现场 QQ 代次（PID 39096/16820/17976/20476/34968/38500/37532/23856/16024/21248/15292/24268/19600/28856）
  不得重接或热卸载；下一次现场必须使用新启动且未映射 bridge 的 QQ 主根。
