# 登录/网络持续通知面（固定 9.9.36-53644，2026-11-21 静态补充）

本文是 [登录会话撤权与重连验收合同](../acceptance/2026-11-14-session-revocation.md) R2/R3 阻塞项的第一步：
在固定构建上核对可用的**持续身份/网络通知源**。只读磁盘模块字符串，不加载、不调用、不接入 QQ。
模块 hash 与 pilot manifest 一致：QQNT.dll `75B19E58…`、major.node `4564E402…`、wrapper.node `0D8B9444…`。

## 1. 已定位的通知面

### 1.1 登录/身份（R3）

- JS 侧存在 `NodeIKernelLoginService`，方法 `addKernelLoginListener` / `removeKernelLoginListener`
  均为 **1 参数**（wrapper.node 的断言字符串明确 `needs 1 arguments`）。
- `nodeIKernelLoginListener` 的回调集合（major.node 字符串）：
  `onQRCodeGetPicture`、`onQRCodeSessionFailed`、`onQRCodeSessionQuickLoginFailed`、
  `onQRCodeSessionUserScaned`、`onQRCodeLoginSucceed`、`onLoginState`、`onLoginFailed`、
  `onPasswordLoginFailed`、`onLoginConnected`、`onLoginDisConnected`。
- `onLoginState`、`onLoginConnected/onLoginDisConnected`、`onQRCodeLoginSucceed` 是身份/登录态变化的
  连续来源候选；`getLoginList` 可作当前登录列表的只读核对。

### 1.2 网络/在线状态（R2）

- wrapper 侧存在 `NodeIQQNTWrapperNetwork`，方法 `getNetworkStatus`、`startGetNetworkStatus`、
  `stopGetNetworkStatus`（均 0 参数）；监听器类 `nodeIQQNTWrapperNetworkListener`，
  回调 `onNetworkStatusChanged`（字符串邻接 `oldStatus`，完整参数形状未证）。
- JS kernel 侧另有 `addNetworkListener` 事件名 `networkConnect`、`onLine`、`offLine`、
  `addMsfStatusChangeListener`，以及 `nodeIKernelSessionListener/onNTSessionCreate`。
- `getNetworkStatus` 是同步返回还是 Promise、状态枚举值、回调参数与线程均**未证**。

### 1.3 会话访问器（待现场探针）

wrapper.node 明确存在 `NodeIQQNTWrapperSession::getProfileService`、`getMsgService` 等 0 参数 getter，
但**未找到** `getLoginService` / `getNetworkService` 的方法名字符串；登录服务可能挂在
`NodeIKernelLoginService` 的另一层或由 kernel 对象提供。因此“从会话对象怎样拿到登录/网络服务”
仍需在固定构建上做一次**只读表面探针**（见 §3），不能靠静态猜测接线。

## 2. 对 R2/R3 的含义

| 需求 | 候选来源 | 仍缺 |
|---|---|---|
| R2 网络状态变化全路径撤权 | `NodeIQQNTWrapperNetwork.onNetworkStatusChanged` 或 `addNetworkListener` 的 `onLine/offLine` | 枚举值、参数、线程、移除返回值、与 owner/broker 的接线 |
| R3 换号身份失效 | `nodeIKernelLoginListener.onLoginState` / `onLoginConnected/DisConnected` + `getLoginList`/self 查询 | 状态码语义、旧事件归属、旧请求终结、新代次显式绑定 |
| 共同 | 事件必须进入 owner 泵并可审计 | 监听器注册/移除 API 的宿主对象与生命周期；未知状态不得静默恢复 |

保守语义（拟）：只对**可识别**的 disconnected/离线/身份不符状态触发撤权；未知码只记审计并保持
unknown，不自动重连、不重发；恢复后必须重新核实身份并显式重绑，旧请求保持其账号/代次/unknown。

## 3. 下一步：只读表面探针（零发送）

在新鲜实例上 attach 后，由 owner 执行固定脚本（不发送、不改业务状态），枚举：

1. `getNTWrapperSession('nt_1')` 的自有属性/原型属性名（有界，最多 64 项）；
2. `getLoginService`、`getNetworkService`、`getNetwork`、`getProfileService`、`getMsgService`、
   `getNTWrapperNetwork` 的 `typeof`、返回对象的属性名/原型名（有界）；
3. 登录服务与网络对象的 listener 注册方法名与 `length`（不注册）；
4. 若存在 `getNetworkStatus`，只记录 `typeof` 与返回值类型（不强制等待 Promise）。

探针输出写入入口 report 的 `surface_probe` 阶段行，便于离线审计；随后一次 1000 ms 观察停止，零发送。
探针不注册任何 listener，避免在 R2/R3 合同未定前引入新的回调面。

## 4. 关闭条件

探针结果 + 本静态面一起确定：宿主对象获取路径、回调参数/枚举、线程与移除合同。之后才可设计
“通知 → 撤权 → 恢复重绑”的接线与 LAB；R2/R3 现场仍需用户执行断网/换号干预，不能由本页替代。

## 5. 只读探针已实现（离线，2026-11-21）

- bridge 研究导出 `caligo_qq_surface_probe`（导出序号 27，RVA `0x60470`）：置一次性标志并 `wake_owner_pump`，
  由 owner 泵在 `OWNER_INIT` 完成后执行 `D8_SURFACE_PROBE_JS`，把有界 JSON 写入入口 report 的
  `surface_probe` 阶段行；默认构建返回 2，不执行。
- CLI `qq-surface`：沿用 `qq-status` 的准入/已映射 bridge 校验，远程调用该导出并打印 report 中的
  `surface_probe` 行；只读、零发送、不注册 listener。
- 脚本只输出会话/服务的属性名与 `typeof`（有界：会话 64 项、服务 48 项、类 48 项），错误只保留
  `Error` 名称；不输出消息、身份、函数源码或错误文本。Node VM 夹具
  `crates/caligo-bridge/tests/surface_probe.rs` 验证有界性与无泄漏。
- 构建（源码 `d2b981e`）：EXE `83342968…`、bridge `73476CA8…`、caligod `D02B07AA…`；
  现场包见 ignored `local-evidence/feat005-surface-probe-20261121-unbound/`（未绑定、零发送）。
- 在线执行顺序：preflight → `python -B run-field.py`（attach + self 查询 + `qq-surface` + 观察停止）。
  探针结果只用于确定接线；R2/R3 仍未准入、未执行。
- 首次在线尝试（PID `54416`，旧构建 `a422aa9`）返回 `surface_probe unavailable`，当时未细分原因；据此改为
  **仅在同一个 poll 成功的 tick 上执行**，并由 CLI 有界重试 30 次，失败写入具体码
  （`no_symbols`/`no_context`/`run_empty`/`compile_failed`/`bad_json` 等）。该实例已停止、bridge 保留，未重跑；
  新构建 `d2b981e`（EXE `83342968…`、bridge `73476CA8…`、caligod `D02B07AA…`）待下一次现场。
- 第二次在线尝试（PID 56396，构建 0e58fbf）证明 tick gating 生效、探针实际执行，但返回 bad_json：3 KiB 预截断破坏了 JSON；已改为先校验（64 KiB 上限）再序列化。该实例已停止、bridge 保留，未重跑；构建 d2b981e 待下一次现场。

## 6. 第三次在线探针结果（2026-11-21，成功）

实例 `6544`（创建 `2026-11-21T14:30:27.0613801Z`），构建 `d2b981e`（EXE `83342968…`、bridge `73476CA8…`、caligod `D02B07AA…`），
准入 PASS、一次 attach、self 查询通过；`surface_probe` 返回 64 项会话原型与两个服务原型：

- 会话对象**没有** `getLoginService` / `getNetworkService` / `getNetwork` / `getNTWrapperNetwork`（均为 `undefined`）。
- 通知面在 **session 原型**上：`setOnNetworkChanged`、`setOnMsfStatusChanged`、`setOnWeakNetChanged`、
  `onLine`、`offLine`、`offLineSync`、`onNetReply`、`onMsfPush`。
- `getMsgService()` 原型含 `getOnLineDev`、`kickOffLine`、`setStatus`、`fetchStatusMgrInfo`、
  `fetchStatusUnitedConfigInfo`、`sendMsg`、`addSendMsg`、`cancelSendMsg`、`resendMsg` 等。
- `getProfileService()` 原型含 `startStatusPolling`、`getSelfStatus`、`getStatus`、`getStatusInfo`、
  `getCoreInfo`、`getCoreAndBaseInfo`、`getUinByUid`/`getUidByUin` 等。

含意：R2 的连续来源是 session 的 `setOnNetworkChanged`/`setOnMsfStatusChanged`（注册回调），不需要不存在的
network service getter；R3 可用 `ProfileService.startStatusPolling` + `getSelfStatus`/`getStatusInfo` 作为
持续身份/状态源，并用会话 `getSessionId` 与会话身份查询核对。

仍未证：setter 回调的参数形状/状态枚举、触发时机与线程、移除方式（传空回调还是单独 remove）、
以及“状态变化 → 撤权 → 恢复重绑”的接线。下一步应先做研究型 observer（只注册 session setter 与
ProfileService 轮询，未知码只审计、不自动恢复），用 Node VM 夹具锁定保守语义，再执行 R2/R3 现场。

### 6.1 研究型网络观察者（离线实现，2026-11-21）

- 启用：research 构建、带 account 的 attach 时，`D8_START_JS` 收到 `caligoNetworkObserverReady=true`，在 session 上注册
  `setOnNetworkChanged`/`setOnMsfStatusChanged`/`setOnWeakNetChanged`。
- 记录：回调只写有界形状——最多 4 个参数；数字/布尔保留值；字符串只写长度；对象只写最多 16 个键名；最多 32 行并带溢出标记。
  字符串内容、身份与错误文本都不入库。
- 取数：`D8_NETWORK_EVENTS_JS` 在 poll 成功后的 owner tick 由 `network_state` 阶段行取走并清空；`R.stopped` 后回调 no-op。
- 夹具：`crates/caligo-bridge/tests/network_observer.rs` 验证注册、sanitize、无泄漏、停止后不再追加。
- 限制与风险：setter 可能覆盖 QQ 自身网络处理器，仅研究构建启用；本轮除已有点击监听器外不注册 message listener、不发送消息；
  尚未接入撤权/重绑动作，也未调用 ProfileService 轮询。
- 构建：源码 `02c15b0`，EXE `4303D964…`、bridge `DAD17EEE…`、caligod `5837BAE7…`。R2 现场需安装该构建后断网/恢复。

### 6.2 R2 网络观察现场包（离线准备，2026-11-22）

- 构建：源码 `52d05a1`，EXE `AE301239…`、bridge `6822935E…`、caligod `E017BCF0…`；观察者由 `qq-surface` 的 `network_observer` 字段确认（不再在 attach 时新增执行，避免破坏 lab 的 last-script 合同）。
- 现场包：ignored `local-evidence/feat005-r2-network-20261122-unbound/`（6 文件，清单 SHA-256 `BAEF5400…4634`），未绑定、零发送。
- 流程：一次准入/attach → 等待 `listener_armed` → `qq-surface` 确认 `network_observer` 含三个 setter → self 查询 → 打印 `READY_NETWORK` →
  操作员对测试 QQ 做一次网络状态变化（回环 IPC 保持可用，QQ 不退出）→ 采集有界 `network_state` 行（最多 600 秒）→
  1000 ms 观察停止。
- 失败语义：observer 未 armed 直接失败；600 秒无事件超时失败；停止非零保根；全程不重发、不重试干预。
- 未执行：R2 现场需操作员干预；`network_state` 的实际参数形状与触发条件仍待首次样本。

### 6.3 R2 首次在线尝试（无干预）与注册诊断（2026-11-22）

- 实例 `8036`（创建 `2026-11-22T01:30:07.8931547Z`），构建 `c87c7f2`：准入 PASS、一次 attach、self 查询通过；
  `qq-surface` 显示观察者只注册了 `setOnNetworkChanged`/`setOnWeakNetChanged`（`setOnMsfStatusChanged` 缺失）。
- 操作员确认 600 秒窗口内**没有执行网络断开**，因此 `network_state` 行为 0、runner 超时失败；观察停止仍全阶段通过、
  exit 0、无 reason；零发送。该样本**不构成**对观察者的负结论。
- 诊断增强（构建 `00dbc7f`）：观察者记录每个 setter 的注册错误类名（`missing` 或异常类名）与声明 arity，并通过
  `qq-surface` 的 `network_observer_errors`/`network_observer_arity` 字段输出；R2 runner 把它们记入 summary。
- 现场包更新：pins `C928D9BC…`/`40CBD258…`/`7F8C1BE1…`，清单 `EE7F4266…8BFF`；首次尝试证据归档在包内
  `attempt1-pid8036-nointervention/`。重跑需新 QQ 代次并在 `READY_NETWORK` 后真正断网 20–60 秒再恢复。

### 6.4 R2 第二次在线尝试（完整断网，仍无回调）与调用计数（2026-11-22）

- 实例 `31808`（创建 `2026-11-22T02:43:33.0342589Z`），构建 `ce0d0cd` 前的 `00dbc7f`：准入 PASS、attach、self 查询通过；
  `qq-surface` 显示 `setOnNetworkChanged`/`setOnWeakNetChanged` 注册、`setOnMsfStatusChanged` 抛错；操作员确认
  **完全断开 Wi-Fi+以太网 20–60 秒**且 QQ 显示离线/重连，但 600 秒窗口内 `network_state` 仍为 0。
- 诊断增强（构建 `ce0d0cd`）：观察者新增 `networkObserverCalls` 计数；`qq-surface` 输出
  `network_observer_calls`、绑定类名与 `NodeIQQNTWrapperNetwork`/`NodeIKernelLoginService` 类型；
  R2 runner 在网络窗口结束后再读一次 surface，区分“回调从未触发”与“采集/排空问题”。
- 现场包更新：pins `F432CD20…`/`42A1EFFD…`/`A20CBEB2…`，清单 `B0DBCE31…6EA3`；两次尝试分别归档为
  `attempt1-pid8036-nointervention/`、`attempt2-pid31808-full-disconnect/`。
- 目前判断：session 的 `setOnNetworkChanged`/`setOnWeakNetChanged` 在完整断网下没有可观测回调（或注册被 QQ 覆盖）；
  `setOnMsfStatusChanged` 需要 3 个参数。下一步优先看绑定层是否暴露 `NodeIQQNTWrapperNetwork`
  （`addNetworkListener`），或改用拉取式状态源（`getMsgService().getOnLineDev`、`ProfileService.getSelfStatus`）。

### 6.5 探测 v2：绑定层与拉取式状态源（离线准备，2026-11-22）

- `qq-surface` 新增：`binding_classes`（`NodeIQQNTWrapperNetwork`/`NodeIKernelLoginService`/`NodeIKernelLoginListener` 的
  keys/proto，若绑定层网络类有 `getNetworkStatus` 则记录其返回形状）；`status_probe`（`ProfileService.getSelfStatus`
  的返回类型/数值、`getStatusInfo`/`getCoreInfo`/`getOnLineDev` 的 arity）；保留 `network_observer_calls`。
- R2 runner 新增 `--probe-only`：完成准入、attach、self 查询与 surface 后直接观察停止，不等待网络干预、零发送。
- 构建：源码 `52d05a1`，EXE `AE301239…`、bridge `6822935E…`、caligod `E017BCF0…`；现场包清单 `BAEF5400…4634`。
- 下一步现场（一次）：`python -B run-field.py --probe-only`，读取绑定层是否存在网络类及其方法、`getSelfStatus` 形状；
  据此决定 R2/R3 的观察源（绑定 listener 或周期拉取），再实现撤权/重绑。

### 6.6 探测 v2 现场结果与网络服务监听（2026-11-22）

- 实例 `7036`（创建 `2026-11-22T04:03:37.8628779Z`），构建 `52d05a1`，`--probe-only` 零发送：
  - 绑定层暴露 `NodeIQQNTWrapperNetwork`（静态 `openNetworkService`，0 参）与 `NodeIKernelLoginService`（静态 `get`）；
    `NodeIKernelLoginListener` 为 `undefined`；
  - `status_probe.self_status` 返回 **Promise**（异步），`getStatusInfo`/`getCoreInfo`/`getOnLineDev` 均为 0 参函数；
  - 观察者 `network_observer_calls=0`（本次无网络干预，符合预期）。
- 据此构建 `5527c68`：arm 时调用 `NodeIQQNTWrapperNetwork.openNetworkService()`，在返回对象上注册
  `addNetworkServiceListener`（1 参）并复用同一有界采集；surface 输出 `network_service` 的 keys/proto 与
  `getNetworkStatus` 形状；`--probe-only` 仍为零发送。
- 构建 pin：EXE `1DDB9123…`、bridge `39111BAB…`、caligod `69C1E2FE…`；现场包清单 `7CC648DF…4D56`。
- 下一步：新代次上重跑 R2（真正断网 20–60 秒），观察 `addNetworkServiceListener` 是否产生 `network_state`；
  若仍无事件，则改用 `getNetworkStatus`/`getSelfStatus` 周期拉取。

### 6.7 合成会话网络切换（离线实现，2026-11-22）

物理断网会中断操作员的流式传输，因此新增**会话层合成切换**作为 R2 的折中干预：

- bridge 研究导出 `caligo_qq_net_offline` / `caligo_qq_net_online`：置一次性模式并唤醒 owner 泵；
  owner 在 poll 成功的 tick 上调用 `session.offLine()` / `session.onLine()`，把结果写入 `network_toggle` 阶段行。
- CLI `qq-net-offline` / `qq-net-online`：沿用状态命令的准入与已映射 bridge 校验，只发一次请求并打印该行。
- R2 runner 新增 `--synthetic-toggle`：attach → 确认观察者 → self 查询 → `qq-net-offline` → 等待
  `network_state`（≤120 秒）→ `qq-net-online` → 再等 30 秒 → 观察停止；零发送。
- 构建：源码 `e3328b1`，EXE `ED1990DE…`、bridge `E629A73E…`、caligod `EC486513…`；现场包清单 `CE3BB394…854C`；
  Node VM 夹具覆盖 offLine/onLine 成功、无会话与抛错路径。
- 语义边界：这是**合成状态注入**，验证“网络状态通知 → 观察者”的链路，不是真实丢包或 OS 断网；
  等流式传输结束后仍应补一次真实断网样本。

### 6.8 合成切换尝试与异步 self-status 探测（2026-11-22）

- 实例 `34040`，构建 `e3328b1`，`--synthetic-toggle`：`session.offLine()` / `onLine()` 以 0 参调用均返回
  `ERR:Error`；固定构建断言这两个方法**需要 1 个参数**，因此合成切换暂不可用，`network_state` 为 0；
  观察停止仍通过、零发送。证据归档 `attempt4-pid34040-synthetic-toggle/`。
- 静态补注：`NodeIQQNTWrapperSession::offLine/onLine/offLineSync` 均 `needs 1 arguments`；参数语义待定，
  不再盲试。
- 转向 R3 的拉取源：`qq-surface` 现在调用 `ProfileService.getSelfStatus()`（Promise）并把解析后的
  有界形状存入 `self_status_result`/`self_status_error`；`--probe-only` 会二次读取。
- 构建：源码 `293267c`，EXE `4891BCB3…`、bridge `80C5724D…`、caligod `98BB27F1…`；现场包清单 `E6D06C78…0839`。
- 下一步（一次零发送）：`python -B run-field.py --probe-only`，读取 `self_status_result` 与 `network_service`
  形状，作为 R3 身份观察的输入；R2 真实断网样本等流式传输结束后补。

### 6.9 网络服务状态拉取与 self-status 探针修正（2026-11-22）

- 实例 `47988` 的首次 `--probe-only` 在 runner 解析阶段失败（报告 detail 为单引号 JSON，`ast.literal_eval`
  无法处理 `null`）；已改为单引号→双引号后走 `json.loads`。该次 attach 已捕获关键 surface：
  - `network_service.proto` 含 `startGetNetworkStatus`、`stopGetNetworkStatus`、`getNetworkStatus`、
    `addNetworkServiceListener`、`removedNetworkServiceListener`；
  - `getNetworkStatus()` 同步返回 **number=1**；`self_status` 仍为 Promise（首次调用未结算）。
- 新构建 `1cb3954`：owner 泵每 tick 拉取一次 `networkService.getNetworkStatus()`，仅当值变化时写
  `network_status` 行（`{previous,current}`，有界）；`self_status_result` 由第二次 surface 读取。
- 构建 pin：EXE `C32A5701…`、bridge `2F2D6724…`、caligod `B42C1715…`；现场包清单 `EC7F602D…D86C`。
- 下一步（零发送）：`--probe-only` 读取 `network_status`（初始值）、`self_status_result`、`network_service`；
  之后实现 R3 身份核对与 R2 状态变化 → 撤权接线。

### 6.10 状态拉取现场结果（2026-11-22）

- 实例 `55444`，构建 `1cb3954`，`--probe-only`：`network_status` 行 `{previous:null,current:1}`（拉取生效）；
  `network_service.status` 为 number=1；第二次 surface 的 `self_status_result` 为
  `{type:'object', keys:['result','errMsg']}`；观察者 calls=0（无干预）；停止通过、零发送。
- 已补：runner 把每次成功 surface 写入 `surface.private.json`；`valueShape` 额外记录对象内 `result`
  的数值/长度，便于读取身份状态码。
- 构建：源码 `314539c`，EXE `0371397D…`、bridge `D32C258B…`、caligod `615D5AC3…`；现场包清单 `970380D9…0FB3`。
- 下一步（一次零发送）：读取 `self_status_result.result` 的实际数值与 `network_status` 初始值；
  之后实现 R3 周期身份核对（`getSelfStatus().result` / `getSessionId`）与 R2 状态变化撤权。

### 6.11 身份状态值与 R3 拉取观察者（2026-11-22）

- 实例 `50040`，构建 `314539c`，`--probe-only`：`self_status_result` 为
  `{type:'object', keys:['result','errMsg'], result:0}`（身份状态码 0）；`network_status` 为
  `{previous:null,current:1}`；`network_service.status` number=1；停止通过、零发送。
- 新构建 `adfd0e8`：研究型身份观察者每 20 个 owner tick 拉取一次：
  `session.getSessionId()`（变化才记录）与 `ProfileService.getSelfStatus()`（`result` 数值或 rejected，
  首次记录 `previous:'unset'`），事件写入 `identity_state`（≤16 行 + 溢出标记），不触发任何账号操作。
- 构建 pin：EXE `8F46208A…`、bridge `0BB81AEF…`、caligod `3A2F6E64…`；现场包清单 `77C26C23…D711`；
  Node VM 夹具覆盖 session_id/self_status 变化与行数上限。
- 下一步（一次零发送）：`--probe-only` 观察 `identity_state` 基线行；R3 换号现场仍需用户操作另一测试身份。

### 6.12 身份基线首次未触发与首 tick 修正（2026-11-22）

- 实例 `28952`，构建 `adfd0e8`，`--probe-only`：`self_status_result.result=0`、`network_status current=1`，
  但 `identity_state` 行为 0——身份轮询只在第 20 个 owner tick 执行，短窗口内没等到。
- 修正（构建 `2171360`）：第 **1** 个 tick 先采样一次（记录 `self_status` 初始 `unset→0`），之后每 20 tick；
  Node VM 夹具覆盖首 tick 行与后续 session_id/self_status 变化。
- 构建 pin：EXE `B03F3EF5…`、bridge `AA6A0432…`、caligod `D7B8E2E8…`；现场包清单 `D1AF7001…20DB`。
- 下一步（一次零发送）：`--probe-only` 读取 `identity_state` 基线行；之后 R3 换号现场需另一测试身份。

### 6.13 身份行仍为 0 与“随时排空”修正（2026-11-22）

- 实例 `19996`，构建 `2171360`，`--probe-only`：`identity_state` 仍为 0。原因是首 tick 只**调度**了
  `getSelfStatus()` 的 Promise，而排空脚本在非采样 tick 提前返回，已解析的行要等第 20 tick 才被读出。
- 修正（构建 `8439a45`）：采样仍为第 1 与每 20 tick，但**每个 tick 都排空**已入队的身份行。
- 构建 pin：EXE `2E643C6F…`、bridge `EF52E979…`、caligod `0D0218AF…`；现场包清单 `B329A9FC…EEC3`。
- 下一步（一次零发送）：`--probe-only` 确认 `identity_state` 基线行出现；之后 R3 换号现场。

### 6.14 身份基线现场确认（2026-11-22）

- 实例 `17472`，构建 `8439a45`，`--probe-only`：`identity_state` 出现基线行
  `{events:[{kind:'self_status', previous:'unset', current:0}], overflow:false}`；`IDENTITY_STATE 1`；
  `self_status_result.result=0`、`network_status current=1`；停止通过、零发送。
- 观察者语义：`session_id` 只在变化时记录（arm 时取初值），`self_status` 首次记录 `unset→0`；
  行数上限 16 + 溢出标记。
- 现场包清单更新为 `8AEDCBE1…A05D`（同源码 `8439a45` 与 pins）。
- 下一步：R3 换号现场需要操作员退出当前测试号并登录**另一测试身份**；建议新增 `--identity-watch`
  模式（保持 attach 等待 `identity_state` 变化后停止），再执行该现场。

### 6.15 会话撤权原语与契约测试（离线，2026-11-22）

- `caligo-core::runtime::AccountActor::revoke_session(RevokeReason)`：
  - `NetworkChanged`：进入 `Detached`；`Queued/Accepted` → `CancelledUnsent`，`DispatchIntent/NativeStarted`
    → `DeliveryUnknown`；连接清空、写 `SessionRevoked` 审计；下一次 `attach_session` 必须同宿主、同账号、同代次。
  - `IdentityChanged`：同样撤权，但下一次 `attach_session` 必须使用**更新的** `session_generation`（旧代次返回
    `SessionStale`）；旧代次事件仍走审计、不入业务队列。
  - 撤权不重发任何请求，`pending_queries` 不因恢复而重新排队。
- 新增契约测试 `crates/caligo-core/tests/session_revocation_contract.rs`（2 条）：网络撤权后的取消/未知/同身份重绑；
  身份撤权后的旧代次拒绝、新代次绑定、旧事件审计。
- 离线验证：串行全仓 default 500 / research 560，0 failed。
- **接线缺口（未完成）**：观察者行目前只写研究报告 JSONL，core 控制面（`ControlMsg`）还没有撤权消息；
  下一步需新增控制消息/CLI 动作，并由 runner 在 `network_status`/`identity_state` 变化时触发撤权，
  然后重新核实身份（`qq-self`/`qq-login`）并显式重绑，才能进入 R2/R3 现场。

### 6.16 控制面撤权接线（离线，2026-11-22）

- 协议：`ControlMsg::RevokeSession { reason }`（`network_changed` / `identity_changed`）与
  `CoreToControlMsg::RevokeAck { accepted, cancelled_unsent, delivery_unknown, session_generation, reject_reason }`。
- daemon：`serve_control` 将原因映射到 `AccountActor::revoke_session`，返回取消/未知计数；未知原因拒绝。
- CLI：`caligo-cli daemon-control --pipe ... --auth ... revoke-network|revoke-identity`，
  拒绝的 ack 以 exit 2 失败；成功打印完整 JSON。
- 验证：模型 serde 往返 1 条；串行全仓 default **501** / research **561**，0 failed。
- **剩余缺口**：runner 还没有把 `network_status`/`identity_state` 行自动映射为撤权调用；
  现场可由操作员在观察到行后手动执行 CLI 动作，或下一块加自动触发（含防抖与单次语义）。

### 6.17 自动撤权触发与 R2n 现场包（离线，2026-11-22）

- R2 runner 新增 `--watch-revoke identity|network`：attach 后监听 report 行；
  `identity_state` 的 `session_id`/`self_status` 变化或 `network_status` 偏离 1（或任意 `network_state`）
  触发对应 `daemon-control revoke-network|revoke-identity`，记录 `RevokeAck` 后停止；零发送，无变化即失败。
- 新增 `--classify-test`：离线校验分类逻辑（无需 preflight/QQ），输出 `CLASSIFY_TEST_OK`。
- 现场包重建为 R2n：源码 `8439a45`（含控制面撤权 CLI），EXE `A40A81E5…`、bridge `4A25B810…`、
  caligod `CDCF8A79…`；包清单 `8AEDCBE1…A05D`。
- 剩余：撤权后的**重新核实/重绑**未自动化；R3 换号与 R2 真实断网现场仍需在该模式执行后处理恢复。

### 6.18 R3 现场中止与桌面 QQ 限制（2026-11-22）

- 实例 `31800`（创建 `2026-11-22T14:25:57.9185900Z`），构建 `8439a45`：preflight PASS、attach、观察者与
  `READY_WATCH identity` 均通过；操作员随后说明**桌面 QQ 不支持在同一实例内退出并登录另一账号**，
  因此该窗口无法产生 `identity_state` 换号事件。按操作员要求中止，未发生身份变化、零发送。
- 中止时进程被直接结束，**未执行观察停止**；QQ `31800` 仍加载 `caligo_bridge.dll`，按合同保留、不热卸载、
  不再重接；该实例消耗。
- 结论：R3 的“同一实例换号”在桌面 QQ 上不可执行。R3 需要改为**跨进程新代次**验证：新实例登录另一测试身份、
  显式新 `session_generation` 绑定，验证旧代次被拒、旧事件只审计、旧请求不重放（cancelled/unknown 不重发）；
  现有 `session_revocation_contract` 与 `core` 代次隔离测试覆盖其离线契约，现场需在新实例上做显式重绑。
- 自动撤权链路（`identity_state`/`network_status` → `daemon-control revoke-*`）未在本实例触发；可通过 R2
  网络变化现场或合成测试继续验证。

### 6.19 R3 跨进程新代次与账本隔离契约（离线，2026-11-22）

- daemon 的 bridge Hello 会拒绝与配置不符的账号（单账号 daemon 设计），因此“同一 daemon 内换身份”不可行；
  R3 的跨身份验证应以**新 daemon + 新 journal** 进行。
- 新增契约测试（`session_revocation_contract` 第 3 条）：旧 actor 绑定代次 1、提交请求并写入事件后，
  新 actor 绑定代次 2 使用**独立 journal**——旧请求不可见、旧事件不在队列、旧 journal 字节不变。
- 离线验证：`session_revocation_contract` 3/3；串行全仓 default **502** / research **562**，0 failed。
- R3 现场计划（新实例登录第二身份）：新 core/journal 显式以新代次绑定；旧实例保留旧 journal；
  验证旧代次/旧请求不进入新账本，再执行显式重绑后的可查询/发送准入。

### 6.20 R3 跨进程现场：显式新代次与账本隔离（2026-11-24）

- 两个 QQ 窗口：`21844`（创建 `2026-11-24T11:33:24.5363966Z`，第二测试身份）与 `20304`（另一账号）。
  `21844` preflight PASS；`20304` 因命令行带多登录标记（非 designated main root）被 preflight 拒绝，不可 attach。
- 在 `21844` 上以**显式 `session_generation=2`** 完成一次 attach（预检、观察者、self 查询、1000 ms 观察停止全通过，
  零发送）；新 core/journal 只含 `session_generation:2` 的事件，无 generation 1 行。
- 旧代次样本 journal（`attempt1` 的 generation 1，SHA-256 `87B4E8A9…D6D6A`）未被写入；新旧 native ID 集合无交集
  （旧 13、新 1）。现场包 `feat005-r3-rebind-20261124-unbound/`，6 文件，清单 `74190B92…CE31`。
- 限制：同一桌面无法在可 attach 的两个主根间切换身份（`20304` 为多登录实例）；R3 的“旧身份失效”仍只能由
  旧实例停止 + 新实例新代次绑定间接体现，现场未覆盖同一 daemon 内的换身份（daemon 单账号设计本身拒绝）。

### 6.21 缺口转 issue（2026-11-24）

- 生产链路已打通，R2/R3 现场缺口不再阻塞 feat-005；按项目决定转为 issue 跟踪：
  - R2 网络状态通知撤权现场：issue #13
  - R3 身份切换现场（桌面 QQ 限制）：issue #14
- feat-006–feat-010 也拆为独立 issue（#15–#19），避免单个 PR 过大；本 PR #12 保持 feat-005 已交付范围。

### 6.22 Issue #40 原生登录 observer 与研究探针（离线，2026-12-26）

- 研究探针：新增 research-only `login_probe`（bridge `uid_map_probe` 入口 mode 5/6 + CLI
  `qq-entry --login-probe --uid-map-result <local-evidence.json> [--login-probe-account <uin>]
  [--login-probe-request-qr]`），在新鲜预登录 QQ 主根上注册 `NodeIKernelLoginService` 的 JS Proxy
  listener，记录有界方法表/arity、回调参数形状、顺序与可用 TID；不写二维码/身份原文。
  停止时调用 `removeKernelLoginListener` 并检查停止后合成回调不改变状态；移除失败返回非零且不重试。
  默认 observer 不调用 `initConfig`/`connect`/`getQRCodePicture`；`request-qr` 分支仅在显式 flag 下
  于窗口内无二维码回调时调用一次 `getQRCodePicture()` 并记录返回值形状。
  运行手册见 [scripts/login-probe/README.md](../../scripts/login-probe/README.md)。
- 产品接线（默认构建）：bridge owner pump 在登录前/窗口阶段运行 `login_observer.js` 状态机，
  经 `BridgeMsg::LoginState` 把内存快照交给 core；core 仅在内存保存并在 bridge 断开/停止时清除，
  不写 journal/配置/日志。管理页 `GET /v1/accounts/{id}/login` 与登录面板显示连接中/等待二维码/
  已扫描/已确认/过期/失败/离线；二维码仅在等待/已扫描阶段通过已鉴权端点返回，过期/失败/离线/
  确认或断开后清除。`onQRCodeLoginSucceed` 先核对 uin 与配置账号、校验 uid 形状，不匹配/无效
  时不绑定；确认后由页面/终端触发现有 `LoginInfo` 核验。已确认登录后的断开/失败/身份不符分别
  映射现有 `NetworkChanged`/`IdentityChanged` 撤权输入，预登录状态不撤销观察绑定。
- 离线验证：Node VM、bridge Rust 清洗、core daemon/worker 与 management HTTP 集成测试通过；
  详见 [Issue #40 验收记录](../acceptance/2026-12-26-issue40-native-login-observer.md) 与 progress。
- **现场剩余**：新 QQ 主根上真实 `onQRCodeGetPicture`/`onQRCodeLoginSucceed` 回调、二维码显示与
  手机确认、`onLoginState` 参数语义、`onQRCodeSessionFailed` 过期码 `(1,3)` 复核、停止后行为及
  `LoginInfo` 现场核验尚未执行；在上述现场证据闭合前不提升 issue #40 产品状态。

### 6.23 Issue #40 现场结果（2026-12-26，固定 9.9.36-53644）

- 准入：每次均核对固定 manifest/已加载 `QQNT.dll`/`major.node`/`wrapper.node` hash、PE/backend
  审计与唯一 envscan；现场包在 ignored `local-evidence/issue40-login-probe-20261226-*` 与
  `local-evidence/issue40-product-field-20261226*`，含 `metadata.private.json`、audit/envscan、
  owner report 与有界结果；不写二维码/身份原文。
- 方法表（research gen4，PID 20476）：`NodeIKernelLoginService` 为 function；静态 `get` 为
  function（JS `.length=0`）；实例方法含 `addKernelLoginListener`/`removeKernelLoginListener`/
  `getQRCodePicture`/`getLoginList`/`initConfig`/`connect`/`startPolling` 等，绑定层上报 `.length=0`；
  `NodeIKernelLoginListener` 未导出，使用 JS Proxy 对象。
- listener 返回值：`addKernelLoginListener(proxy)` 实际返回 `undefined`；`removeKernelLoginListener`
  接收同一单参数（undefined）后移除成功，停止后合成回调探针 `stop_probe=pass`。早期按数字/字符串
  ID 假设的 gen1/gen2 被拒绝后已修正并重新构建；代次消耗不重试。
- 回调现场形状（gen3/gen4）：
  - `onQRCodeSessionUserScaned`：参数 `[number 0, string(length≈153/154)]`；先于登录成功到达。
  - `onLoginState`：数值 `0`、`1`、`3` 依次出现；语义未证实，仅作固定回调名审计，不据值映射离线/撤权。
  - `onQRCodeLoginSucceed`：对象键 `account/mainAccount/uin/uid/nickName/gender/age/faceUrl`；
    `uin` 与配置账号匹配，`uid` 为 `u_*` 形状；到达后核心状态进入 `confirmed`。
  - `onLoginRecordUpdate`、`onQRCodeLoginPollingStarted` 在成功/刷新前后出现，均按固定审计记录。
  - `onQRCodeGetPicture`：仅显式刷新时收到；键 `pngBase64QrcodeData/qrcodeUrl/expireTime/
    pollTimeInterval`，PNG data-URI 含有效签名（现场样例 data-URI 长度 814、raw base64 792），
    `qrcodeUrl` 为 https；未写原文。
  - `onQRCodeSessionFailed`：现场真实二维码约 107 秒后过期，回调映射为 `expired/qr_expired` 并清 QR；
    确认 `(errType=1, errCode=3)` 分类。
  - `onLogoutSucceed`：**正常扫码登录成功后官方 headed shell 也会发出**，但主 QQ 窗口保持登录；
    已从「离线/撤权」映射改为仅固定回调审计，不改变 `confirmed`，避免正常登录被误判离线。
  - 所有现场回调均在 owner tid、顺序单调；未观察到 `onLoginFailed`/`onLoginDisConnected`/
    `onLoginConnected` 真实样本，保留离线合同覆盖。
- 显式刷新：登录窗口 attach 时二维码已存在，仅注册 listener 不会补发 `onQRCodeGetPicture`
  （gen3）；显式调用 `getQRCodePicture()` 返回 boolean `true`，产生真实 `onQRCodeGetPicture`，
  随后扫码确认/登录仍成功（gen4）。据此产品管理页增加用户触发的「刷新二维码」受控端点
  （core→bridge `LoginRefresh`），默认不自动调用、不调用 `initConfig`/`connect`/快速登录。
- 产品现场（gen2，PID 38500，product r5）：管理页显示 147×147 PNG 二维码（waiting_qr #2）→
  真实约 106s 后过期（expired qr_expired #3，QR 清空、刷新按钮重现）→ 再次刷新 waiting_qr #4 →
  扫码 scanned #5 → 确认 confirmed #6，D8 `listener_armed`，页面自动 `verify-login` 成功显示昵称；
  管理页停止账号 + `qq-entry-stop` 后记录 `login_observer_stop stopped`/`shutdown`，QQ 存活、
  bridge 保留；全程零 Caligo 发送，owner report/日志/配置/仓库不含二维码或管理凭据。
- 证据边界：done criteria 1/2/4/5 现场通过；criterion 3 的过期、刷新、停止移除已现场，
  `failed`/`disconnected` 真实回调未在现场独立触发，仅离线合同覆盖。

### 6.24 Issue #40 剩余回调边界现场（2026-12-26，固定 9.9.36-53644）

- 手机扫码后在手机端取消/拒绝登录（research gen6，PID 37532）：真实
  `onQRCodeSessionFailed(1,5,"")`，映射 `failed/qr_session_failed` 并清 QR；随后官方 shell
  自动 `onQRCodeLoginPollingStarted(120,2)` + `onQRCodeGetPicture`，状态回到 `waiting_qr`。
  `failed_observed`，`stop_probe=pass`，零 Caligo 发送。
- 主动方法实验（research gen7/8/9/11，一次性实例）：
  - `connect()`：`getMsfStatus` 前后均 `1`，返回 `true`，捕获真实 `onLoginConnected`；
  - `cancel()`：返回 `undefined`，status `1→1`，无回调；
  - `destroy()`：返回 `undefined`，产生 `onLogoutSucceed` 审计事件，listener 仍可移除；
  - `abortPolling()`：返回 `true`，产生真实 `onQRCodeSessionFailed(7,4,"")` →
    `failed/qr_session_failed`；`failed_observed`，`stop_probe=pass`。
- 官方退出登录与 `onLoginDisConnected`（research gen10，PID 19600，`-LogoutTest`）：
  确认后 30 秒观察窗口 + 事件增量落盘；用户官方“退出登录”使 QQ 启动新 `QQ.exe --relaunch`
  进程并结束旧进程，增量结果捕获 11 个回调（含过期自动刷新、扫码、确认、`onLogoutSucceed`），
  未出现 `onLoginDisConnected`；旧进程退出导致最终 stop 无法执行（结果保留最近一次增量，
  `status=running`，代次消耗不重试）。
- 产品/research 栈会话网络切换尝试：
  - 默认产品构建的 `qq-net-offline` 导出返回 `0x2`（research-only）；
  - research 构建 `qq-net-offline` 记录 `network_toggle ok=false ERR:Error`：`session.offLine()`
    0 参调用（既有研究 §6.8 已记固定构建断言需 1 参、参数语义未证，不盲试）；
  - 操作者明确拒绝系统级断网，因此 `onLoginDisConnected` 仍未取得真实触发样本。
- 当前未独立触发的回调：`onLoginFailed`（QR 失败路径实际走 `onQRCodeSessionFailed`）、
  `onLoginDisConnected`（需真实断网或后续证明 `offLine()` 1 参语义）、`onLoginConnecting`；
  `onLoginState` 仍只观察到 `0/1/3` 且保持审计-only。对应状态机/清理/撤权由离线 VM 与 core
  集成测试覆盖。
- 探针新增研究专用能力：`--login-probe-call`（`connect|cancel|abort-polling|msf-status|destroy`）
  与 `--login-probe-logout-test`（确认后 30s linger + 增量落盘）；仅在 research 构建/显式参数下启用，
  产品默认路径不调用。
  2027-01-01 离线补丁：observer 未确认阶段 `onLogoutSucceed` 清空二维码并映射 `offline(logout)`，
  `confirmed` 与 probe 模式保持上文审计-only；owner 停止同时清除 resident 登录快照。未新增现场样本。

### 6.25 Issue #40 预登录控制补证与 `onLoginState` 保守映射（2027-01-01，固定 9.9.36-53644）

- 准入与构建：以全新 `--user-data-dir` 启动一次性预登录 QQ 主根；每个实例核对固定 manifest
  `a40f7746…242ea8c`、已加载 `QQNT.dll`/`major.node`/`wrapper.node` 精确 hash、PE/backend 审计
  `PASS_KNOWN_BACKEND_AND_TEMP_MODULE_GATE` 与唯一零失败 envscan；probe 结束 `stop_probe=pass` 后
  由 runner 终止该一次性进程。research CLI/bridge SHA-256 为
  `b390c24d…1e75175` / `dde58cf0…61246f4`；证据包 `local-evidence/issue40-boundary-20270101-gen*`。
  Low 完整性 `target-harness` 中的首次运行 `gen1` 因 `OpenProcess` 被拒未 attach（未注入），
  改用 `local-evidence` 中普通完整性副本后重跑 `gen1b`。
- 新探针控制（`login_probe.rs` mode 13..34 + `login_observer.js`）以 `--login-probe-call` 单方法或
  逗号序列（最多 3 项、间隔 3 秒、最后一项后 8 秒停止）执行，结果新增 `control_results` 数组与
  `control_promise`（仅 `op/status/error` 标签）及各控制前后的登录服务/MSF status 形状。
- 现场结果（均为 `control_observed`、`stop_probe=pass`、零发送）：
  - `session.offLineSync(true/false)`（gen1b/gen3）：返回 `false`，`getMsfStatus` 与
    `session.getMSFService().getMsfStatus()` 均 `1→1`，无回调；
  - `session.offLine({deviceInfo})`（gen2/gen16/在线后 gen14）：返回 `Promise` 且 `resolved`，
    status `1→1`，无 `onLoginDisConnected`；随后 `connect()` 只产生 `onLoginConnected`（gen6/gen13）；
  - `session.onLine({userTrigger:true, deviceInfo, onLineBusinessInfo:{}})`（gen12/gen13/gen14/gen18）：
    返回 `undefined` 并捕获真实 `onLoginConnected`；其后 `session.offLine` 或 MSF `offline`/`online`
    均无断开/重连回调；
  - `session.getMSFService().offline()/online()`（gen7/gen10/gen18）：均返回 `false`，双 status `1→1`，
    无回调；
  - `destroy,connect`（gen4）：仅 `onLogoutSucceed` + `onLoginConnected`；`cancel,connect`（gen5）：
    仅 `onLoginConnected`；
  - `quickLoginWithUin('1')`（gen8/gen17）：返回 `Promise` 并 `resolved`，无回调；
  - `passwordLogin({})`（gen9，返回 `Promise`）与 `initConfig({})`（gen11，返回 `undefined`）：
    窗口内均无回调。
- 边界：固定 53644 的新鲜预登录实例上，上述公开服务/会话/MSF 控制均未触发
  `onLoginFailed`/`onLoginDisConnected`/`onLoginConnecting`；`session.onLine` 可触发
  `onLoginConnected`，但 `offLine`/`offLineSync`/`msf.offline` 不产生对应断开事件。三者现场触发
  仍需已登录会话或真实网络故障；系统级断网未执行。另有一次 `session-online-offline-sync-true`
  启动样本（PID 13616）在 attach 前退出，未形成 probe pack，不作为回调样本。
- `onLoginState` 语义与映射：固定 53644 `major.node` 含五个 WTLogin 标签
  `kWTLoginStateNotLoggedIn/LoggingIn/LoginAbort/LoginSucceeded/OneClickVerify` 及对应处理日志；
  52230 V8 字节码枚举函数给出 `0..4` 顺序，现场 53644 观察到 `0/1/3`（扫码阶段 `0→1`，确认后 `3`）。
  observer 采用保守映射：`0` 仅已确认时 -> `offline(logout)`；`1` 仅离线/失败/过期时 ->
  `connecting(null)`；`2` -> 清 QR + `failed(login_failed)`；`3`/`4`/未知码只审计，不凭状态绑定身份；
  等待/扫描中的 `0/1` 不清 QR、不改阶段。`onLoginConnecting` 在非等待/扫描/确认阶段 ->
  `connecting(null)`，不清已确认绑定。对应 VM 断言已加入 `crates/caligo-bridge/tests/login_observer.rs`。
