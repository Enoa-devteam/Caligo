# feat-008 N6a @/reply 只读形状取证

日期：2026-11-29（首次尝试）、2026-11-30（受控复验与入站保留实现）
状态：形状取证完成；入站 @/reply 已保留并生成 OneBot 段，离线回归通过；
出站发送/回执与真实客户端渲染仍未验收，`feat-008` 保持 `in-progress`，
产品 NOT READY。问题：issue #17。

## 本轮定位

issue #17 的第 1 条完成条件是“@/reply 目标正确、真实渲染且回执关联”。当前仓库只有
**发送侧研究编码与负结果**，没有入站 wrapper 元素形状的正向样本：

- D8 接收脚本对 `textElement.atType != 0`、非空 `atUid/atNtUid/atTinyId` 的文本元素
  直接 `rejected`；整个消息连同正文一起丢弃（`crates/caligo-bridge/src/qq_v8.rs`
  的 `push()` 文本门）。
- 其它 `elementType`（包括 reply）没有分支，落到同一拒绝路径；
  `replyElement` 从未被读取。
- Rust `WrapperMessageEnvelope::text()` 同样要求 `at_type == 0` 且所有 at 字段为空；
  `decode_d8_batch` 会再次拒绝。
- 出站 `extract_text` 对 `at`/`reply` 段显式返回 1400；没有任何 `@`/reply 发送实现。

因此不能直接猜 wrapper 的 `atType`、`atUid` 语义或 `replyElement` 字段；否则违反
“未知构建显式拒绝、不猜偏移”的硬约束。

## 本轮交付（离线）

### 1. 有界入站形状诊断

`D8_START_JS` 在拒绝消息之前调用 `noteSegmentShape(src, m)`，只记录：

- 来源、会话类型、单/多元素；
- 数值 `elementType` 集合（去重、最多 8 个）；
- 文本元素数、非零 `atType` 数、`atType` 集合；
- 首个非零 at 文本的 `atUid/atNtUid/atTinyId` 形态标签
  （`decimal`/`uid`/`empty`/`null`/`missing`/`string`/`number`/`other`）；
- 文本内容是否含 `@` 字符（布尔，不记录正文）；
- reply 元素类型、`replyElement` 已知字段
  `replayMsgId/replayMsgSeq/sourceMsgText/msgTextWith0x14Face/tinyId` 的形态标签、
  键数量上限。

不记录正文、UID、QQ 号、消息 ID、路径或任意异常文本。每次轮询最多 8 行，
`receive_diagnostics::sanitize_segment_shapes` 再进行一次白名单收敛；报告阶段名为
`receive_segment_shape`。

### 2. 现场取证包

`scripts/n6/`：

- `preflight.ps1`：复用 N5 的固定 manifest/模块哈希、PE/backend 审计、唯一
  Environment、无已映射 bridge 与唯一回环端口门；写 `state.private.json`、
  `probe-plan.json` 与 `authorization.template.json`。
- `run.ps1`：要求 `authorization.private.json authorized=true` 且 PID/创建时间/账号
  与 state 一致；调用同一 N5 常驻 harness 完成一次 attach、零发送、控制停止。
- `summarize.py`：只解析 `receive_segment_shape` 行，写
  `probe-summary.json` 的 `at_seen`/`reply_seen`/`shapes`/`result`。
- `README.md`：操作者步骤、授权范围、失败语义。

默认现场窗口 6 分钟；操作者在 READY 后向 bot 发送一条 `@` 消息和一条回复。
窗口内未观察到形状记为 `not_observed`，不重试、不延长、不判能力成败。

## 离线验证

- `cargo test --workspace --locked --offline --target-dir target-harness`：69 个测试二进制，
  default 512 passed / 0 failed。
- `cargo test --workspace --features caligo-core/research,caligo-cli/research ...`：
  69 个测试二进制，research 572 passed / 0 failed。
- `node scripts/check-docs.mjs`：15 live docs、701 local links、44 historical entries、
  10 features，PASS。
- `init.ps1 -Mode all` 在本机 Windows PowerShell 5.1 上把 cargo 的 `Compiling ...`
  stderr 当成终止错误（脚本 `$ErrorActionPreference='Stop'`），未进入测试；同一组
  检查改由直接 `cargo test` + `check-docs` 执行并通过。这是本机入口兼容问题，
  不改变测试结果；未修改 `init.ps1`。
- 新增定向回归：
  `d8_at_and_reply_shape_diagnostics_are_bounded_and_value_free`（D8 形状与去值）、
  `segment_shapes_keep_only_fixed_labels_and_counts`（白名单/上界）。
- `wrapper_send` 的两个测试把超大 D8 fixture 从 `node -e` 改为 stdin，避免 Windows
  命令行长度上限；这是测试入口修正，不改变生产路径。
- 现场包固定 release：`caligo.exe` SHA-256
  `0C5A91ED4780ED8051F14DCB25AD34B43D9CF33D571A32CEBD2C8764CD68375B`、
  `caligo_bridge.dll` SHA-256
  `70BF6DE9C804A3FAC15EC19EC839BF98A0CD9627D7CE230B74705FD5E120E551`
  （`x86_64-pc-windows-msvc`，2026-11-29 构建）。现场准入仍会按 manifest/模块哈希
  重新核对，不能只凭这两个哈希执行。

## 影响面（GitNexus）

刷新索引后 `detect-changes --scope all` 报告 7 files / 10 symbols / 115 execution
flows / risk **critical**，未标记 partial/truncated。`D8_START_JS`/`D8_POLL_JS`/
`D8_STOP_JS` 是共享常驻脚本常量，图把这些流程全部连到改动上；实际增量仅为：

- 拒绝路径前的有界诊断函数（异常全捕获，不计入 admission）；
- 轮询输出增加 `segmentShapes` 字段并在排空后重置；
- 停止自检把 `segmentShapes` 纳入“不变”断言；
- 报告侧新增白名单 sanitizer 与 32 条进程内预算。

未改消息准入、发送、回执、停止顺序或 native 调用。`poll_listener_script` 的
upstream impact 为 LOW（4 impacted / 2 direct / 1 process），
`sanitize_segment_shapes` 为 LOW（6 impacted / 2 direct）。由于 `D8_START_JS`
常量在图中没有可解析调用边，其 impact 为 UNKNOWN；已用文本检索确认调用点仅为
`listener_script_with_account`、发送/停止测试与 entry 绑定，不能把 UNKNOWN 当作
“无影响”。

## 2026-11-29 只读现场尝试（未受控）

用户指定 PID `25344`（创建 `2026-11-25T04:31:53.8445078Z`）为本次测试主根；
`preflight.ps1` 通过固定 manifest/模块哈希、PE/backend 审计、唯一 Environment 与
“无已映射 bridge” 门。操作者在对话中确认只读范围后，`authorization.private.json`
记录 `authorized=true`、`sends_by_caligo=0`。

执行结果：

| 项 | 观察 |
|---|---|
| attach | `PASS one admitted attach; bridge mapped`，`listener_armed ARMED sid=nt_1` |
| probe window | `2026-11-29T06:30:33Z` 启动，`06:32:37Z` 因登录查询 1502 结束（125s） |
| Caligo sends | 0；只读查询与接收 |
| journal | 18,108 bytes、18 个 Event、`event_seq` 1–18 无缺口、0 重复；停止后完整 |
| stop | control Stop exit 0、daemon 退出 0、bridge 保留、QQ 响应 |
| login | `get_login_info` 返回 1502，`attach_login_ok=false`；登记账号 B 未被确认 |
| shape report | 7 条 `receive_segment_shape`、5 个唯一形状；`at_seen=true`、`reply_seen=true` |

捕获到的形状（仅固定标签，无正文/UID/消息 ID）：

| 元素形状 | 观察 |
|---|---|
| `element_types=[1]`，`arity=multiple` | `at_count=1`、`at_types=[2]`、`at_uid_shape=decimal`、`at_nt_uid_shape=uid`、`at_tiny_id_shape=decimal`、`at_content_has_at=true`、`text_count=2`（另一样本 `text_count=3`） |
| `element_types=[7,1]`，`arity=multiple` | `reply_element_type=7`、`reply_present=true`、`reply_key_count=17`；`replayMsgId=decimal`、`replayMsgSeq=decimal`、`sourceMsgText=empty`、`msgTextWith0x14Face=missing`、`tinyId=missing` |
| `element_types=[16]`，`arity=single` | 非文本/非图片/非语音元素，当前整条拒绝 |
| `element_types=[5]`，`arity=single` | 视频类元素，当前整条拒绝 |

解释与限制：

- 真实群消息中观察到的 `atType` 是 **2**，`atUid` 为十进制、`atNtUid` 为 `u_` 形态、
  `atTinyId` 为十进制；这比此前测试夹具里假设的 `atType=1` 更具体，但单样本不足以
  定义 1/2 的完整语义。
- reply 与文本元素共存（`[7,1]`），不是独立整条 reply；`replyElement` 在本样本
  有 17 个键，但 `sourceMsgText` 为空、`msgTextWith0x14Face`/`tinyId` 缺失。
  实现不能把这些字段当必填。
- 登录身份未确认，且探针窗口内该群有其它消息；**不能证明**这些形状来自操作者
  按约定发送的两条受控消息。因此本轮只算“真实形状观察”，不算 `@`/reply 的受控
  现场证据，也不提升任何能力或 issue 状态。

## 2026-11-30 受控只读现场（登录确认）

用户重启 QQ 后指定 PID `39552`（创建 `2026-11-30T12:14:16.9408969Z`）。新 pack
`local-evidence/feat008-n6a-shape-20261130/`，同一 release 构建。

| 项 | 观察 |
|---|---|
| preflight | PASS；固定 manifest/模块、PE/backend、唯一 Environment、无已映射 bridge |
| attach | 4.45s，`PASS one admitted attach; bridge mapped`，`login_ok=true` |
| login | 30 次查询全部成功：`Stella` / `1694717255`；1502/timeout 均为 0 |
| window | `12:21:57Z`–`12:27:57Z`，360s，36 samples |
| probes | version/status 72/72 成功 |
| Caligo sends | 0；只读 |
| journal | 51,486 bytes、51 Event、`event_seq` 1–51 无缺口；1 个重复 native ID（更新/重复观察，保留） |
| stop | control Stop exit 0、daemon 退出 0、bridge 保留、QQ 响应；daemon ~13 MB / handles 102 |
| shape report | 18 条 `receive_segment_shape`、10 个唯一形状；`at_seen=true`、`reply_seen=true` |

受控窗口内的形状（固定标签）：

| 元素形状 | 观察 |
|---|---|
| `[1]`，`arity=multiple` | `at_count=1`、`at_types=[2]`、`at_uid_shape=decimal`、`at_nt_uid_shape=uid`、`at_tiny_id_shape=decimal`、`at_content_has_at=true`、`text_count=2` |
| `[7,1]`，`arity=multiple` | `reply_element_type=7`、`reply_present=true`、`reply_key_count=17`、`text_count=1`（纯 reply） |
| `[7,1]` / `[7,1,6]`，`arity=multiple` | reply 与 at/face 组合；`replayMsgId/Seq=decimal`、`sourceMsgText=empty`、`msgTextWith0x14Face/tinyId=missing` |
| `[6]`、`[8]`、`[10]`、`[16]` | 表情/ark/其它元素，当前整条拒绝 |

解释：

- 用户确认已按约定发送一条 @ 和一条 reply；登录与窗口均确认。群内同时有其它
  流量，因此**单个形状到具体两条消息的逐条归因仍未证明**；但 `atType=2`、
  reply 的 `replayMsgId/Seq` 与 17 键结构在两次独立窗口一致，足以作为实现输入，
  不足以作为“目标/渲染/回执”验收。
- `soak.overall=fail` 仅因 `core_restarts_recovered=false`（本轮未安排 core
  重启）；窗口时长、探针、登录、bridge 保留、QQ 响应均通过，不能读成形状失败。
- 停止后 PID 39552 已消耗、bridge 保留，不得重接或热卸载。

## 入站 @/reply 保留与渲染（离线，2026-11-30）

依据 11-30 受控窗口的真实形状，入站链路已做以下改动：

- D8 `push()` 不再因 `atType != 0` 整条拒绝文本元素：只接受 `atType` 1/2，
  且要求 `atUid` 为正十进制、`atNtUid` 为 `u_` 形态、`atTinyId` 为空/`0`/正十进制。
  其它 `atType` 或非法字段仍整条拒绝并计数。
- D8 接受 `elementType=7` 的 reply 元素，要求 `replayMsgId`/`replayMsgSeq`
  为正十进制、`sourceMsgText` 有界；与文本元素按原顺序保留。
- `WrapperElement` 增加 `reply`，新增有序 `WrapperSegment`（Text 可带 mention、
  Reply）；`plain_text()` 用于事件去重，纯文本仍走原 `text()` 严格路径。
- `message_store`：纯文本仍存字符串（兼容旧 `get_msg`）；含 mention/reply 的消息
  存 OneBot 段数组。`at` 的 `qq` 取 `atUid`；mention 显示内容以 `@` 开头时去掉
  第一个空白前的显示名，保留其后的文本；reply 的 `id` 暂用原生 `replayMsgId`。
- `onebot_events` 与 `get_msg` 使用同一段构造规则；`raw_message` 含对应
  `[CQ:at,...]`/`[CQ:reply,...]` 前缀。

新增离线回归：

- `d8_at_and_reply_shape_diagnostics_are_bounded_and_value_free`：D8 接受有效
  at/reply 并保留字段，同时形状诊断仍去值；
- `mention_and_reply_segments_are_ordered_and_bounded`、
  `invalid_mention_and_reply_shapes_are_rejected`：模型顺序/上界/拒绝；
- `wrapper_mention_and_reply_render_as_onebot_segments`：message store 段数组、
  `get_msg` 与投影；
- `rich_wrapper_event_renders_at_and_reply_segments`：事件 JSON/CQ 输出。

全仓回归（串行，加入 reply text 允许后的最终结果）：default **517** passed / 0 failed，
research **577** passed / 0 failed，各 69 个测试二进制；`node scripts/check-docs.mjs` PASS。

边界：本改动只覆盖**入站**保留与离线渲染，不代表操作者客户端实际显示通过；
出站 `@`/reply 发送与回执关联仍未实现；reply 的 `id` 仍是原生 ID，尚未映射为
本地 OneBot `message_id`。`atType=1` 的真实语义未单独取样，当前与 2 一样按
“指定成员”处理。

本轮未重建 release：PID `39552` 仍映射着形状探针使用的 bridge，覆盖
`target-harness/.../caligo_bridge.dll` 被拒绝访问；下一次现场前需先正常重启 QQ
释放旧 bridge，再重建并重新 pin，不能复用已消耗代次。

## 2026-11-30 入站验证准入阻塞

用户重启后新主根 PID `45948`（创建 `2026-11-30T13:58:45.8474147Z`）：
`preflight.ps1` 的固定 manifest/模块/PE 审计通过，但只读 `envscan` 对
`OpenProcess` 返回 Win32 error 5（通常为提权/受保护实例）。因此：

- 未 attach、未启动 daemon、未发送；
- 旧 `target-harness` 的 bridge 仍被 PID `25344` 映射，新 release 改构建到
  `target-n6`：EXE SHA-256 `83CF1A64F87CED16DF1BCDEE3897B295D616AE0B704B32D553B010FEDDC5D989`，
  bridge `A3A1F473B991C9E150271FBE71811BC24A8605DDB740C3EE5161CBF5BF984247`；
- N5/N6 preflight 新增可选 `-TargetDir`，默认仍为 `target-harness`；
- 下一步需非管理员正常重启 QQ，重新准入并用
  `scripts/n6/summarize-inbound.py` 检查 MessageStore 的 at/reply 段。

后续更正：`target-n6` 由沙箱创建后带 AppContainer/deny ACL，从该目录启动的进程
写 journal/`OpenProcess` 均被拒；实际可用构建改为
`target-harness/n6-release`（EXE `FD3C6419…6AA5`、bridge `F3A673C7…994E`）。

## 2026-11-30 入站现场（部分通过）

新主根 PID `37044`（创建 `2026-11-30T14:17:18.0019049Z`）。`target-n6` 由沙箱创建，
带 AppContainer/deny ACL；从该目录启动的进程写 journal 和 `OpenProcess` 均被拒
（Win32 error 5）。改用 `target-harness/n6-release` 后 preflight PASS。

| 项 | 观察 |
|---|---|
| attach/login | 5.94s、`login_ok=true`；36 次 login 全成功 |
| window | 360s、36 samples、version/status 72/72；Caligo 零发送 |
| journal | 25 Event、`event_seq` 1–25 无缺口、0 重复 |
| MessageStore | 1 条含 `at` 的入站消息，`message_id=5` |
| reply | 0 条落盘 |
| stop | control Stop exit 0、daemon 退出 0、bridge 保留、QQ 响应 |

用户确认窗口内未发送约定的两条受控消息；上述 at 来自群内自然流量。该样本证明
**入站 at 路径在真实 daemon 生效**，但不是受控 at/reply 验收。

reply 未落盘的原因已定位：真实 reply 元素的 `textElement` 非空，而当时 D8 的
reply 分支要求 `textElement` 不存在。已放宽为允许无 mention 的 `textElement`，
模型段顺序改为 reply 后跟其文本；新增 `d8_accepts_reply_element_with_text_and_rejects_bad_reply_text`
与模型/事件回归。全仓 default **517** / research **577**（各 69 个测试二进制、
0 failed）通过。入站 reply 仍需新代次现场复验。

reply-text 修复后的 release 已构建到 `target-harness/n6-release2`：
EXE `CF2EAA1CA8123C4E8F5FCA0ECB027AA09C2B207CB7A9375CF0369151F7E8FC4E`，
bridge `8B7EB2D5FFFE4C0BD7534251A6A715FE2912769A17A167BB269D3D43179DE3F2`；
下次现场用 `-TargetDir target-harness/n6-release2` 准入。

## 验收边界

- 本轮的 `result=captured_at_and_reply` 只证明“形状已采集”，不证明 `@`/reply
  目标、渲染或回执关联，不提升 `feat-008`。
- 现场材料（PID、真实身份、聊天原文、报告）只留本机 `local-evidence/`，不入库。
- 现场只执行一次只读 attach，Caligo 零发送；`get_login_info` 1502 是账号/登录态
  未确认的诚实失败，不是 `@`/reply 能力失败。attach 成功后该代次已消耗，
  bridge 保留，不得重接或热卸载。

## 下一步

1. 现场复验入站 @/reply 的事件、`get_msg` 与真实客户端显示；重点检查 mention
   显示名是否应完全去除、reply 的 `id` 是否需要映射为本地 `message_id`。
2. 按受控形状实现出站 `@`/reply 发送：新增 scoped 能力、IPC、JS 发送元素与
   回执匹配；reply 需要持久原生 `replayMsgId/replayMsgSeq`，@ 还需要目标 UID
   来源。发送现场需单独授权，先做单条 reply，再做单条 @。
3. 现场验证目标、真实渲染、回执关联后再讨论 issue #17 第 1 条；
   媒体上传/寿命与其它媒体仍按各自能力独立验收。

## 2026-12-05 出站 @/reply 离线接线（issue #17）

上节“下一步”第 2 步的代码部分已按固定参考 `7cf025f` 的发送元素合同离线接通；
本节只记录实现与离线回归，**没有**真实发送、客户端渲染或回执现场。

### 入站关联

- `MessageStore` 的 wrapper 记录新增 `native_client_seq`/`native_peer_uid`，并实际
  写入此前恒为 `None` 的 `native_seq`（来自 wrapper `msgSeq`）。
- 入站 reply 的 `id` 在目标 native 消息已落同一账号/同一会话的库时，映射为本地
  OneBot `message_id`（int）；目标未落库时保留原生 `replayMsgId` 字符串，不伪造
  本地 ID。
- `StoreReader::reply_reference` 只在本地消息具备 native msgId/msgSeq/sender/client
  seq/peer UID 时返回引用；投影消息或旧日志缺少字段时返回 `None`。

### 出站片段

- OneBot `send_*_msg` 的 `message` 段支持有序 `text`/`at`/`reply`；`at` 仅群聊，
  接受 `all` 或正十进制 QQ；`reply` 只接受本地 int32 `id`，未知目标、跨会话、
  非 int32 或与媒体段混用分别显式 1400/1404，不静默丢段。
- 新增 pilot-only `HostQuery::GroupMemberUid`（`group_id`+`user_id` →
  `uid`+显示名），bridge 从既有 `getAllMemberList` 有界快照取单成员；未声明该
  能力的宿主使 @ 发送显式 1404。
- `SendCapabilities` 新增 `private_reply`/`group_reply`/`group_mention`；
  core 在派发前按当前连接代次校验，bridge/resident 再做一次独立校验。
- 新增 `DispatchRich`/`HostOp::SendRich`/`OwnedRequest::SendRich` 与
  `qq_rich_send.js`。群 @ 使用 `elementType=1`、`atType=2`、`atUid=QQ`、
  `atNtUid=目标 UID`、正文 `@显示名`；`@all` 使用 `atType=1`/`atUid=atNtUid=all`。
  reply 使用固定参考的 `elementType=7` + `replyElement{replayMsgSeq,replayMsgId,
  senderUin,senderUinStr,replyMsgClientSeq?,_replyMsgPeer}`，不编造引用正文。
- 回执仍走既有强身份门：Promise 受理后必须收到 cookie/peer/sender/add+update，
  再由 `getMsgsByMsgId` 精确回读；rich 按发送顺序逐元素匹配 `textElement`
  (`content`/`atType`/`atUid`/`atNtUid`) 与 reply 的 `replayMsgId/Seq`，不匹配
  即 `unknown`，不假成功、不自动重发。

### 离线回归

- 新增 `group_reply_and_mention_are_ordered_resolved_and_explicitly_rejected`、
  `reply_to_another_conversation_is_rejected_before_dispatch`、
  `reply_id_maps_to_local_message_id_and_resolves_native_reference`、
  `group_member_uid_query_is_pilot_only_and_contract_checked`、
  `rich_dispatch_requires_current_reply_and_mention_advertisement`、
  `rich_send_builds_ordered_reference_elements_and_requires_exact_readback`。
- 定向：`caligo-model` lib、`caligo-core` lib（串行）、
  `capability_query_lab`、`onebot_private_send_lab`、`daemon_chain`、
  `daemon_client_lab`、`caligo-bridge` lib、`resident_lifecycle`、
  `wrapper_media_result`、`wrapper_send`、`wrapper_rich_send` 均通过。
- 全仓 default **525 passed / 0 failed**；research **585 passed / 0 failed**（各 70 个
  test result 行，含 doc-tests）；`node scripts/check-docs.mjs` PASS。

### 边界

- 未构建 release、未加载 QQ；真实发送目标、客户端渲染、回执与服务端业务码仍
  未验收。
- 语音/PNG 之外的媒体、上传/资源寿命与转码仍按各自能力逐项验收；
  本轮不借用其他能力结论。
- `feat-008` 保持 `in-progress`，issue #17 不关闭。

### 下一步

1. 用非管理员正常重启 QQ，构建并固定新的 release/bridge hash，先单条 reply、
   再单条群 @，发送现场单独授权。
2. 核对发送目标、对端真实显示、`get_msg` 持久 ID 与回执终态；再复验入站
   at/reply 的事件与 `get_msg`。
3. 其余媒体/上传/寿命继续独立准入，不以本轮离线结论替代现场。

## 2026-12-05 首次出站 @/reply 现场（第一代次，未通过）

用户打开最后启动的测试 QQ 主根 PID `39072`（`2026-12-05T01:55:42.5080385Z`，
账号 `Stella`/`1694717255`）。预检使用 `target-harness/n6-rich-release`
（EXE `1C8ED939…4784`、bridge `829BDBDE…1E39`）通过固定 manifest/模块、PE/backend
审计、唯一 Environment 与无已映射 bridge 门；一次 attach 3.1s、`login_ok=true`。
包：`local-evidence/feat008-n6a-outbound-20261205/`。

| 项 | 观察 |
|---|---|
| 普通群文本 | `send_group_msg` 到 `629933025` 返回 `message_id=4`；store 记录含 `native_seq=83696/83697`、`native_client_seq=52444`、`native_peer_uid=629933025` |
| reply | 对本地 `message_id=4` 发送 reply 段返回 `1400/回复目标不存在或缺少原生身份`，未派发 native |
| 群 @ | `send_group_msg` 的 `[at 3089665724, text]` 在 30s 内返回 `1501`；但 store 已落 `message_id=6`，message 为 `at.qq=3089665724` + text，native `7789850983129997766`，native_seq `83697/83698` |
| stop | soak 窗口结束 daemon exit 0、bridge retained、QQ responsive；无重发或重试 |

根因与修复（离线）：

- reply 的 `1400` 是 `Daemon` 与 `AccountActor` 的 `StoreReader` 实现没有把
  `reply_reference` 委托到 `MessageStore`，default 返回 `None`。已补两处委托。
- 群 @ 的实际消息已发出并落库，但回执未关联：真实自发消息先以 `source=recv`
  进入 D8，而发送关联只处理 `add_send`/`update`，导致 `send.addId` 永远为空，
  后续 `update` 不触发精确回读。已把**自发 `recv`** 视作 add 阶段（仍由
  `m.senderUin === selfUin` 和 cookie/peer/元素匹配约束），并新增 `recv+update`
  回归；原 add_send/update 路径保留。
- 修复后的隔离 release：`target-harness/n6-rich-release2`；EXE
  `9F8F6D93…7773`、bridge `688B6A62…401F`。离线定向与全仓回归结果见本轮
  progress。

边界：第一代次只证明普通文本发送、@ 实际落库与两处根因；**没有**取得成功的
@/reply 回执、客户端渲染或目标可见性，不提升 `feat-008`。该代次 bridge 已
保留，不得重接或热卸载；下一轮必须用重新启动的新主根。

## 2026-12-05 第二代次现场（修复后仍未通过回执）

用户重启后新主根 PID `36004`（`2026-12-05T02:10:26.6217672Z`，`Stella`/1694717255）。
`target-harness/n6-rich-release2` 预检 PASS、attach 5.52s、`login_ok=true`；
包：`local-evidence/feat008-n6a-outbound2-20261205/`。

| 项 | 观察 |
|---|---|
| 普通群文本 | `send_group_msg` 到 `629933025` 返回 `message_id=1`，回执成功 |
| reply | 对本地 `1` 发送 reply 段：native 消息已发出并落 `message_id=2`，body 为 `reply.id=1` + text；HTTP 30s 后 `1501` |
| 群 @ | `[at 3089665724, text]`：native 消息已落 `message_id=4`，at 段正确；HTTP 30s 后 `1501` |
| 事件 | reply 有 `add_send`/`update`；@ 有 `recv`，随后 `add_send`/`update`；两者 raw 元素与 store 段一致 |
| stop | daemon exit 0、bridge retained、QQ responsive；无重发 |

结论：`reply_reference` 委托已生效（不再 1400），自发 `recv` 关联也已生效；但
add/update 的关联仍不命中。最可能的原因是传给 `sendMsg` 的 `elements` 数组被
native 绑定在异步回调前消费/改写，而 `pending.rich` 之前保存的是同一数组引用，
导致 `matchesRichElements` 的长度/内容比较失败。已改为在提交前保存**owned 副本**
（仅保留匹配所需字段），并新增“`sendMsg` 清空调用方数组”回归。

修复后的隔离 release：`target-harness/n6-rich-release3`；EXE
`F239E386…5DB0`、bridge `51A27B48…92D6`。离线全仓 default 525 / research 585
通过。该代次 bridge 已保留，不得重接；需要第三代次新主根复验。

第三代次准备：在 release3 的 owned 副本修复上增加 value-free 关联诊断
（`corr_cookie`/`corr_chat`/`corr_peer`/`corr_msg`/`rich_len`/`rich_text_*`/
`rich_at_*`/`rich_reply_*`），仅写入 `sendResults.reason`，不记录原始值。
诊断 release：`target-harness/n6-rich-release4`；EXE
`76FD5F99…112D`、bridge `95A9B406…0B2A`。离线 default 525 / research 585 通过。

## 2026-12-05 第三代次现场（诊断命中，修复两处匹配）

用户重启后主根 PID `26272`（`2026-12-05T02:27:18.7954742Z`，`Stella`/1694717255）；
`target-harness/n6-rich-release4` 预检 PASS（无可见主窗口但模块/登录确认）、attach
4.01s、`login_ok=true`。包：`local-evidence/feat008-n6a-outbound3-20261205/`。

| 项 | 观察 |
|---|---|
| 普通群文本 | `message_id=3`，回执成功 |
| reply | native 消息已发出/落库；HTTP `1501`；`ReceiptAudit` 诊断 `rich_at_uid` |
| 群 @ | native 消息已发出/落库，at 段正确；HTTP `1501`；诊断 `rich_text_content` |
| stop | daemon exit 0、bridge retained、QQ responsive；无重发 |

诊断结论与修复：

- reply 的 `rich_at_uid`：atType=0 的文本元素在 native 回调里把空数字提及字段
  序列化为 `"0"`（或 null），而发送前副本是 `""`。匹配器现按 D8 的既有语义
  把 `""`/`null`/`"0"` 视为空，仅对 atType=0 比较正文；atType 2/1 不比较
  显示正文。
- 群 @ 的 `rich_text_content`：native 把提及显示名改写为当前群名片
  （发送前 `@〈Ain〉`，回调 `@EW-Vegetable`）。匹配器现以 `atUid`/`atNtUid`
  识别提及目标，不再要求显示正文一致；目标身份仍严格校验。
- 两者均有回归：回调正文用 `@card`、atType=0 的 `atUid="0"`，发送前副本保持
  原值，rich 回执仍应完成。

修复 release：`target-harness/n6-rich-release5`；EXE
`000D00C1…E97C`、bridge `EB02C74E…1DE6`。桥接/媒体/wrapper 回归通过。该代次
bridge 已保留，不得重接；仍需新主根做第四代次确认 HTTP 回执闭环。

## 2026-12-05 第四代次现场（回执闭环通过）

用户重启后主根 PID `38008`（`2026-12-05T02:33:09.2195771Z`，`Stella`/1694717255）；
`target-harness/n6-rich-release5` 预检 PASS、attach 3.22s、`login_ok=true`。
包：`local-evidence/feat008-n6a-outbound4-20261205/`。

| 动作 | HTTP | 持久 ID | `get_msg` 段 |
|---|---|---|---|
| 群 plain `629933025` | `ok/0` | 2 | 字符串正文 |
| 群 reply 到本地 2 | `ok/0` | 5 | `reply.id=2` + text |
| 群 @ `3089665724` | `ok/0` | 7 | `at.qq=3089665724` + text |
| 私聊 plain `3089665724` | `ok/0` | 12 | 字符串正文 |
| 私聊 reply 到本地 12 | `ok/0` | 14 | `reply.id=12` + text |

- 三个 rich 请求的状态均为 `Queued → DispatchIntent → NativeStarted →
  ConfirmedSuccess`，native ID 分别为 `7789859958943379388`（群 reply）、
  `7789860001604659363`（群 @）、`7715643075597885711`（私聊 reply）。
- store 记录含 `native_seq`/`native_client_seq`/`native_peer_uid`；reply 的
  `id` 为本地 OneBot `message_id`（2/12），不是原生 ID；@ 的 `qq` 为公共 UIN。
- 用户已确认此前同一元素构造的实际渲染正确；第四代次复用了同一构造。
- 窗口结束：daemon exit 0、bridge retained、QQ responsive；`soak.overall=fail`
  仅因未安排 core 重启（`core_restarts_recovered=false`），其余项目通过。

这一代次闭合了 issue #17 第 1 条在本测试范围内的“目标正确 + 回执关联 +
（同构造）真实渲染”：群/私聊自发 reply 与群 @ 均返回成功持久 ID，且
`get_msg` 段与目标一致。仍未覆盖：他发消息的 reply、重启后引用、跨会话引用、
`@all`/权限不足、其他媒体与资源寿命；`feat-008` 仍保持 `in-progress`。

## 2026-12-05 剩余 @/reply 矩阵现场（第五代次）

主根 PID `26044`（`2026-12-05T03:09:33.2217510Z`，`Stella`/1694717255）；
`target-harness/n6-rich-release5` 预检 PASS、attach 3.26s、`login_ok=true`；
soak `--restart-at-min 3`，包 `local-evidence/feat008-n6-matrix-20261205/`。

| 项 | 结果 |
|---|---|
| 自然入站消息 reply | 群 `950238216` 的消息 1 → reply 返回 `message_id=2`，`get_msg` 为 `reply.id=1` + text |
| core 重启 | `core_restarted` recovered，journal prefix 保留，bridge 查询恢复 |
| 重启后 reply（他发） | 对消息 1 再 reply 返回 `message_id=30`，`reply.id=1` |
| 重启后 reply（自发） | 对消息 30 reply 返回 `message_id=32`，`reply.id=30` |
| 跨会话 reply | 群 `950238216` 消息 1 发到群 `629933025` → `1400/回复目标不属于当前会话` |
| @ 非群成员 | 先返回 `1440/群成员不存在`；发送 @ 返回 `1440/群成员 UID 查询被拒绝 (404)`，零 native |
| 不支持媒体 | `video`/`face`/`file` 均 `1404`，store 无新增自发消息 |
| `@all` | native 消息已发出，但 HTTP `1501`；D8 收到 `atType=1` 形状后整条拒绝 |
| soak | `overall=pass`，daemon exit 0、bridge retained、QQ responsive |

说明：矩阵驱动在 attach 完成前发送了首个 plain，返回 `1502 no active QQ session`；
这是驱动时序，不是能力失败。后续自发 reply 以消息 30/32 覆盖。

### `@all` 修复

D8 现在把 `atType=1` 的文本元素按目标类型接纳，并将目标规范化为
`atUid=atNtUid="all"`、`atTinyId=""`；模型只接受这一规范化形状。发送侧
`matchesRichText` 对 atType=1 只比较类型，不再要求 native 回调的
`atUid/atNtUid` 与发送前 `"all"` 字面一致。新增 D8 接纳、模型拒绝未规范化
形状、rich `@all` 回执回归。

修复 release：`target-harness/n6-rich-release6`；EXE
`A4A4D8F4…265E`、bridge `1A0DB216…F8FE6`。离线 default **526** / research
**586** 通过。`@all` 仍需新主根现场确认 HTTP 回执与 `get_msg`。

## 2026-12-05 `@all` 权限现场（第六代次，通过）

用户指定群 `1074455954`（bot 在该群为 `admin`）并重启 QQ。主根 PID `8260`
（`2026-12-05T03:36:41.8686415Z`，`Stella`/1694717255），
`target-harness/n6-rich-release6` 预检 PASS、attach 5.34s、`login_ok=true`。
包：`local-evidence/feat008-n6-atall-20261205/`。

| 项 | 观察 |
|---|---|
| 群角色 | `get_group_member_info` 返回 bot `role=admin` |
| `@all` | `send_group_msg` HTTP `ok/0`，`message_id=1` |
| 请求状态 | `Queued → DispatchIntent → NativeStarted → ConfirmedSuccess`，native `7789876034635047966` |
| `get_msg` | `[{"type":"at","data":{"qq":"all"}},{"type":"text",...}]` |
| store | `message_id=1`、native seq `18701/18702`、client `25892`、peer `1074455954` |
| stop | daemon exit 0、bridge retained、QQ responsive；`soak.overall=fail` 仅因未安排 core 重启 |

至此，本轮 N6a @/reply 矩阵已覆盖：

- 自发/他发 reply、群/私聊 reply、core 重启后 reply；
- 普通成员 @、`@all`（admin 群）；
- 跨会话 reply `1400`、@ 非群成员 `1440`、视频/表情/文件段 `1404`，均零 native 或显式失败；
- 实际渲染由用户确认，HTTP 回执与 `get_msg` 持久段对应。

仍未验收：视频/文件等媒体的实际上传/发送/资源寿命、语音转码，以及更广的构建/版本矩阵；`feat-008` 保持 `in-progress`。

## 2026-12-05 资源寿命跨代次现场（第六代次后，部分通过）

用户再次正常重启 QQ。新主根 PID `14756`（`2026-12-05T03:45:00.1545166Z`，
`Stella`/1694717255），`n6-rich-release6` 预检 PASS、attach 3.25s、`login_ok=true`。
为验证恢复，把第五代次矩阵包的 `journal.messages.jsonl` 复制到
`local-evidence/feat008-n6-lifetime-20261205/field/`，零发送、只读查询。
窗口 216s、22 samples；daemon exit 0、bridge retained、QQ responsive；
`soak.overall=fail` 仅因未安排 core 重启。

| 消息 | 类型/大小 | `get_msg` | `get_image` |
|---|---|---|---|
| 4 | 群图片 1,747,281 B | ok，本地 content | `1404` 图片超过当前下载上限 |
| 15 | 群图片 33,744 B | ok，本地 content | `1440` 宿主查询响应不符合合同 |
| 17 | 群图片 | ok | `1404` |
| 31 | 群图片 | ok | `1404` |
| 33 | 群图片 | ok | `1404` |
| 44 | 群图片 | ok | `1404` |

结论：

- 本地 `message_id` 与持久 store 跨 QQ 重启可读，`get_msg` 不依赖当前 native 历史。
- 超过 `MAX_IMAGE_DOWNLOAD_BYTES` 的图片在下载前即显式 `1404`，不重试、不假成功。
- 小图 `id=15` 的 `get_image` 失败：重启后当前 QQ 的 `getMsgsByMsgId` 已不再返回
  该原生消息，bridge 以 invalid response 结束，core 映射为 `1440`；未产生字节或
  伪成功。该结果说明此样本的原生消息寿命已结束，而不是本轮 store 读取失败。
- 失败原因需要比“宿主查询响应不符合合同”更明确；已离线把空 `msgList` 映射为
  `rejected 404 image/voice message unavailable`，并补 image/voice 回归。
  `n6-rich-release7`（EXE `8A5B259A…6ECA4F`、bridge `3844DA9A…390F02`）
  在第七代次只读复验同一条 `id=15`，仍返回 `1440`；说明真实路径不是
  `result=0 + 空 msgList`，而是读回消息身份/形状不再匹配。该失败仍无字节、
  不重试；下一步需补有界读回诊断，再决定是否把该路径显式映射为资源不可用。
  资源寿命不因一次跨代次读取失败而提升 `feat-008`。

## 2026-12-05 入站非图片/语音媒体显式拒绝（部分通过）

用户重启后主根 PID `3832`（`2026-12-05T04:22:25.9020446Z`，
`Stella`/1694717255），`n6-rich-release7` 预检 PASS、attach 5.74s、`login_ok=true`；
包：`local-evidence/feat008-n6-media-20261205/`，零 Caligo 发送，窗口 288s。

操作者从 B 发送一个文件和一个短视频。受控观察：

| 项 | 观察 |
|---|---|
| 文件段 | `receive_segment_shape` 记录私聊 `element_types=[3]`，来源 `recv`/`add_send`/`update` |
| 私聊 Event | 无文件 Event |
| MessageStore | 仅 2 条群 `at` 文本，无文件/视频记录 |
| 视频段 | 未捕获到独立 `elementType=5` 形状；可能被客户端作为文件发送或未到账 |
| stop | daemon exit 0、bridge retained、QQ responsive；`soak.overall=fail` 仅因未安排 core 重启 |

结论：文件入站被显式拒绝，未入库、无假成功；视频的独立段尚未取证，不能借用文件结论。
下一步用不同格式/大小重发视频，或确认客户端是否把视频转成文件段；视频/文件的实际
上传/发送/资源寿命仍待各自能力门，`feat-008` 保持 `in-progress`。

## 2026-12-05 入站视频段显式拒绝（通过）

用户再次正常重启后主根 PID `42988`（`2026-12-05T04:28:33.5191846Z`，
`Stella`/1694717255），`n6-rich-release7` 预检 PASS、attach 3.29s、`login_ok=true`；
包：`local-evidence/feat008-n6-video-20261205/`，零 Caligo 发送，窗口 288s。

操作者用聊天“视频”入口从 B 发送一个短视频。受控观察：

| 项 | 观察 |
|---|---|
| 视频段 | `receive_segment_shape` 私聊 `element_types=[5]`，`arity=single`、`source=recv` |
| 私聊 Event | 无 |
| MessageStore | 无记录（文件为空/不存在） |
| 假成功 | 无；单段视频整条拒绝，不丢文本 |
| stop | daemon exit 0、bridge retained、QQ responsive；`soak.overall=fail` 仅因未安排 core 重启 |

结合前一轮文件 `elementType=3`，入站非图片/语音段的“显式拒绝、不入库、不假成功”
已有文件和视频两类独立证据。视频/文件的实际发送、上传、转码与资源寿命仍未实现，
不能由拒绝路径外推，`feat-008` 保持 `in-progress`。

## 2026-12-05 N6b 图片上传/资源寿命离线切片

把图片资源上传与消息发送拆成两个阶段，先把**资源生命周期**做成可观察、可删除的
本地合同；native QQ 上传仍发生在 send 内，本次不声称存在 QQ 媒体 ID。

### 新增动作

| 动作 | 输入 | 输出/边界 |
|---|---|---|
| `upload_image` | `file` 为有界普通 PNG 的 `base64://` | `upload_id`、size、sha256、宽高、created/expires；daemon 内存保存字节 |
| `delete_image_upload` | `upload_id` | 删除资源；再次发送同一 id 显式 `1404` |

- 资源按账号隔离；最多 8 个、合计 1 MiB、TTL 10 分钟；过期/容量满/非 PNG 显式失败。
- `send_group_msg`/`send_private_msg`/`send_msg` 的 image `file` 同时接受
  `base64://`（一次性）与 `caligo-upload:...`（已上传资源）；未知/过期/跨账号 id
  返回 `1404`，不派发 native、不假成功。
- `upload_image` 与 send 的能力门分离：上传本身不要求 bridge 的图片发送能力；
  send 仍按当前会话能力校验。

### 离线回归

- `image_upload` 单元：账号隔离、TTL、删除、容量、非 PNG。
- `image_upload_is_separate_from_send_and_deletable`：上传 → 用 id 发送 → 删除 →
  再发送 `1404`。
- `image_upload_action_uses_the_daemon_store_without_a_bridge`：真实 daemon sink。
- `uploaded_png_id_sends_once_and_persists_the_public_image_id`：上传 id → 单次
  dispatch → native 回执 + 持久 OneBot 图片 ID。
- 全仓 default **532** / research **592** 通过；`check-docs`/JSON/`git diff --check` PASS。
- 独立 daemon HTTP 现场（无 QQ）：`upload_image` 返回 `size=70`、`sha256=ed7a400f…a9837`、
  `upload_id=caligo-upload:1694717255:57b0dd6c…0001`；无会话时 send 返回 `1404`
  （当前宿主未声明图片发送能力）；`delete_image_upload` 后同一 id send 返回
  `1404 上传资源不存在或已失效`。构建 `target-harness/n6-upload-release`
  （EXE `D0E7ACAA…1C60`、bridge `C53F7C51…A8A1`）。

### 边界

- 尚未实现本地文件/URL 输入；当前首切片只接受 Base64。
- native QQ 的上传响应/媒体 ID/有效期仍未观测；资源寿命目前是 Caligo 资源层，
  不能替代 QQ 媒体寿命。field 上传→发送→删除矩阵仍待新窗口。

### 2026-12-05 真实 QQ 上传引用现场（部分通过）

用户重启后主根 PID `46820`（`2026-12-05T04:47:34.7932844Z`，
`Stella`/1694717255），`n6-upload-release` 预检 PASS、attach 3.52s、`login_ok=true`；
包 `local-evidence/feat008-n6b-upload-20261205/`。

| 步骤 | 结果 |
|---|---|
| `upload_image` 1×1 PNG | ok，id `caligo-upload:1694717255:6b3e412c…0001` |
| 用 id 发群 `629933025` | `1502 native send rejected: native code 3` |
| 同一 1×1 PNG 改用 `base64://` | 同样 `1502 native code 3` |
| `upload_image` 4,592 B / 320×160 PNG | ok，id `caligo-upload:1694717255:0645110f…0002` |
| 用 id 发群 `629933025` | 同样 `1502 native code 3` |
| `delete_image_upload` | ok |
| 删除后同一 id 再发 | `1404 上传资源不存在或已失效` |

结论：上传/引用/删除/过期路径在真实 daemon 生效，且资源 id 路径与 Base64 路径
到达同一 native 失败；`native code 3` 是当前图片发送/目标/环境的独立问题，不能
归因于上传切片，也没有假成功。本轮为定位 native code 3 实际尝试了两张图片，超过
授权的一条；已停止，不再重试。下一步需新窗口用文本控制组/目标权限/不同图片格式
隔离 code 3，再判定图片发送本身。`feat-008` 保持 `in-progress`。

### 2026-12-05 N6b 上传→发送引用现场（通过）

用户重启后主根 PID `3868`（`2026-12-05T05:18:00.4842485Z`，
`Stella`/1694717255），`n6-image-diag4-release` 预检 PASS、attach 3.31s、
`login_ok=true`；包 `local-evidence/feat008-n6b-image-diag4-20261205/`。

| 步骤 | 结果 |
|---|---|
| `upload_image` 4,592 B / 320×160 PNG | ok；id `caligo-upload:1694717255:5539a4e8…0001` |
| `send_private_msg` 用该 id 到 3089665724 | HTTP `ok/0`，`message_id=3` |
| `get_msg` 3 | `type=image`，`file=caligo-image:1694717255:3` |
| store | private、peer `3089665724`、native `7715685048692942617`、element `…618`、size 4,592、md5、320×160 |
| stop | daemon exit 0、bridge retained、QQ responsive |

修复链条（均来自现场）：

1. 图片脚本把“父目录 realpath 与原始字符串不相等”误判为非法路径；QQ 返回的
   缓存路径含短路径/规范化差异。
2. 现接受 canonical `realpath(parent)`，在 canonical 父目录写缓存并交给 native；
   仍校验绝对路径、盘符、md5 basename。
3. 兼容对象返回的 `filePath/path/file_path/filepath`，其它类型返回有界
   `invalid_image_storage_type_*`；父目录异常返回 `invalid_image_storage_parent`。

`n6-image-diag4-release` EXE `E08CF90A…6B1E`、bridge `CBC67836…539F`；
`wrapper_image_contract` 5/5 通过。N6b 的“上传资源 → 以引用发送 → 持久图片 ID”
链路在本测试范围内通过；实际视觉渲染需用户确认，native QQ 媒体 ID/有效期仍未观测。

### 2026-12-05 N6b 群图片发送引用现场（通过）

用户重启后主根 PID `39120`（`2026-12-05T05:22:36.1871156Z`，
`Stella`/1694717255），`n6-image-diag4-release` 预检 PASS、attach 5.35s、
`login_ok=true`；包 `local-evidence/feat008-n6b-image-group-20261205/`。

| 步骤 | 结果 |
|---|---|
| `upload_image` 4,592 B / 320×160 PNG | ok；id `caligo-upload:1694717255:816652a4…0001` |
| `send_group_msg` 用该 id 到 629933025 | HTTP `ok/0`，`message_id=2` |
| `get_msg` 2 | `type=image`，`file=caligo-image:1694717255:2` |
| store | group `629933025`、native `7789903282148567699`、element `…2037`、size 4,592、md5、320×160 |
| stop | daemon exit 0、bridge retained、QQ responsive |

结合私聊 `message_id=3`，canonical 父目录修复对私聊/群图片发送均生效；N6b 的
“上传资源 → 以引用发送 → 持久图片 ID”在私聊与群两个方向均有现场证据。
实际群内视觉渲染待用户确认；native QQ 媒体 ID/有效期仍未观测。

### 2026-12-05 N6b 图片发送回执媒体 ID 形状（只读）

用户重启后主根 PID `18272`（`2026-12-05T05:28:25.8340212Z`，
`Stella`/1694717255），`n6-image-receipt-release` 预检 PASS、attach 4.43s、
`login_ok=true`；包 `local-evidence/feat008-n6b-image-receipt-20261205/`。

上传并私聊发送同一张 320×160 PNG：HTTP `ok/0`、`message_id=1`；
新增的有界 `image_receipt` 阶段只记录字段形状：

```text
file_uuid=nonempty, file_sub_id=empty, file_name=nonempty,
source_path=nonempty, original=boolean, thumb_size=number, summary=empty
```

结论：当前 native 图片回执确实带非空 `fileUuid`（可作为媒体 ID 候选），
`fileSubId` 为空；本轮只观测形状，不持久化、不暴露真实值，也不把“存在字段”
当作有效期/删除语义已验收。下一步把 `fileUuid` 纳入 `ImageInfo`/`get_msg`
的有界扩展，再做有效期与资源删除现场。

构建 `target-harness/n6-image-receipt-release` EXE `8EFB3C89…030F`、
bridge `362EFB06…DAE7`；`media_diagnostics` sanitizer 回归与
`wrapper_media_result` 2/2 通过。

### 2026-12-05 N6b native 图片媒体 ID 持久化（通过）

用户重启后主根 PID `40284`（`2026-12-05T05:36:27.9109264Z`，
`Stella`/1694717255），`n6-media-id-release` 预检 PASS、attach 3.35s、
`login_ok=true`；包 `local-evidence/feat008-n6b-media-id-20261205/`。

| 项 | 结果 |
|---|---|
| 上传/私聊发送 320×160 PNG | HTTP `ok/0`，`message_id=2` |
| `get_msg` 2 | `image.data.file_id` 为非空 native `fileUuid`（Caligo 扩展） |
| store | `image.file_uuid` 与 `file_id` 一致；native message/element、size、md5、尺寸齐备 |
| 私有字段 | `filePath/sourcePath/originImageUrl` 未进入模型或 `get_msg` |
| stop | daemon exit 0、bridge retained、QQ responsive |

`fileUuid` 作为可选 `ImageInfo.file_uuid` 保存；旧 store 无该字段仍兼容，图片下载比较
忽略“旧记录无媒体 ID”的差异。`get_msg` 仅在存在时附加 `file_id`，不改变原 `file`
token。构建 `target-harness/n6-media-id-release` EXE `F5CCF194…04BC`、
bridge `CD4C7C1F…939F`；`wrapper_image_contract` 5/5、image lab 7/7 通过。

这完成了 N6b 的“媒体 ID 可观测”一项；有效期与 native 资源删除语义仍待验。

### 2026-12-05 N6b native 图片资源有效期（跨代次，边界）

用户重启后主根 PID `34876`（`2026-12-05T05:42:50.3154775Z`，
`Stella`/1694717255），`n6-media-id-release` 预检 PASS、attach 3.30s、
`login_ok=true`；包 `local-evidence/feat008-n6b-media-validity-20261205/`，
零发送，只读同一张已发送图片 `message_id=2`。

| 项 | 结果 |
|---|---|
| `get_msg` 2 | ok；`file` token 与 `file_id`（native `fileUuid`）仍从持久 store 返回 |
| `get_image` 同 token | `1440 宿主查询响应不符合合同`，无字节 |
| stop | daemon exit 0、bridge retained、QQ responsive |

结论：持久 `message_id`/`file_id` 可读，但不能用旧 native 消息/元素重新下载；
该图片的原生资源在当前 QQ 代次已不可取，`fileUuid` 未提供独立回源能力。
无假成功、无重试。失败仍是泛化的 `1440`，不是明确的“资源已失效”；下一步把该
读回失败映射为有界 unavailable 原因，再讨论 native 资源删除/有效期语义。

### 2026-12-05 N6b 图片不可用显式 wording（通过）

用户重启后主根 PID `44408`（`2026-12-05T05:54:16.9082283Z`，
`Stella`/1694717255），`n6-image-unavailable2-release` 预检 PASS、attach 5.80s、
`login_ok=true`；包 `local-evidence/feat008-n6b-media-validity3-20261205/`，
零发送，只读同一张已失效图片 `message_id=2`。

```text
get_image: failed 1440 "图片资源不可用或已失效", data=null
```

- bridge 对图片读回的语义失败返回 `rejected 404 image message unavailable`；
- core 对图片查询的 `InvalidResponse` 显式映射为“图片资源不可用或已失效”，
  malformed 协议错误仍保留原合同失败；
- `get_msg` 仍能从 store 返回 `file_id`，但原生字节不可取；无重试/假成功。
- `capability_query_lab` 14/14、`wrapper_image_contract` 5/5 通过。
- 构建 `target-harness/n6-image-unavailable2-release` EXE `3913F538…7BA5`、
  bridge `02B1EBFD…E1A9`。

至此 N6b 的“上传/删除/引用发送/持久媒体 ID/不可用显式失败”在本测试范围内闭环；
native 资源主动删除与有效期时长仍未取证，`feat-008` 继续保持 in-progress。

## 2026-12-05 N6c 语音转码现场（未通过，卡在下载）

用户重启后主根 PID `20584`（`2026-12-05T06:35:31.1849004Z`），
`n6-image-unavailable2-release` + 私有 `media-config`（rust-silk/ffmpeg）预检 PASS、
daemon 1.22s 启动（媒体工具加载成功，handles 108）、attach 4.42s、`login_ok=true`；
包 `local-evidence/feat008-n6c-transcode3-20261205/`，零 Caligo 发送。

操作者从 B 发一条 6,437 B 私聊语音（store `message_id=4`）。只读结果：

| 调用 | 结果 |
|---|---|
| `get_msg 4` | ok，record token |
| `get_record silk` | `1501 宿主查询超时`，无字节 |
| `get_record wav` / `ogg` | `1440 宿主查询拒绝 (code=409): voice download already in flight` |

媒体诊断（有界）：

```text
stage=callback chat=null chat_matches=false
message_matches=true element_matches=true
error_is_string=true error_is_zero=true
path_matches=false registered_path_matches=false pending=true
```

结论：媒体工具已加载，转码入口未到达；native 语音下载回调是 `chatType=null` 且
路径未登记，`startMediaDownload` 不识别，查询超时；随后 wav/ogg 被 409 挡住。
无字节、无假成功、未重试。下一步针对该回调路径做有界登记/匹配（或先用自发语音
验证 `.silk` 路径），再重跑 `silk`/`wav`/`ogg`；转码实现本身仍由离线
`media_tool_lab`/CLI 覆盖。

### 2026-12-05 N6c 入站语音回执路径登记（部分通过）

用户重启后主根 PID `35760`（`2026-12-05T06:52:50.7756328Z`），
`n6-voice-path2-release` + 私有 media-config 预检 PASS、attach 3.54s、
`login_ok=true`；包 `local-evidence/feat008-n6c-voice-path2-20261205/`，
零发送，操作者发一条 6,871 B 私聊语音。

有界回调诊断：

```text
path_absolute=true path_normalized=true path_md5_prefix=true
path_extension=amr path_under_ptt=true
registered_path_matches=true
stage=callback -> validation_failed
```

修复：诊断/接受父目录按 `账号/nt_qq/nt_data/Ptt/YYYY-MM/Ori`，接受与
`voiceCache.extension` 一致的 `<md5>.amr`；不再要求与 `voiceCachePath` 逐字相等。

结果：`get_record silk/wav/ogg` 均 `1440 宿主查询响应不符合合同`，无字节；
回调文件已登记但输出校验失败，尚未到达转码。已加有界 `output_shape`（size_matches/silk_header/amr_header/extension）
区分大小与容器头；现场形状采样待下一次语音窗口。
`wrapper_query_contract` 8/8 通过。

### 2026-12-05 N6c 入站语音转码现场（通过）

用户重启后主根 PID `45736`（`2026-12-05T07:13:56.1582354Z`），
`n6-voice-output3-release` + 私有 media-config 预检 PASS、daemon 0.44s、
attach 6.29s、`login_ok=true`；包
`local-evidence/feat008-n6c-voice-output3-20261205/`，零 Caligo 发送。

操作者发一条 7,202 B 私聊语音（store `message_id=4`）。只读结果：

| 输出 | 结果 |
|---|---|
| `silk` | ok，7,202 B，头 `0223 #!SILK_V3`（腾讯前缀） |
| `wav` | ok，187,278 B，头 `RIFF…WAVE` |
| `ogg` | ok，14,968 B，头 `OggS` |
| 诊断 | `path_under_ptt=true`、`registered_path_matches=true`、`size_matches=true`、`silk_header=true`、`amr_header=false`、`validated` |

回调 `.amr` 路径实际是 SILK 内容；此前失败是 `realpath(sourceFile)` 与短路径
字符串逐字比较不相等。现语音路径保留绝对路径/Ptt 父目录/md5/extension/大小/头
校验，但接受 canonical realpath；输出校验和转码通过。无重发/假成功。

构建 `target-harness/n6-voice-output3-release` EXE `1ACD06D5…49AB`、
bridge `5992741B…A2DB`；`wrapper_query_contract` 8/8。

## 2026-12-05 N6c 能力矩阵与下一步

| 能力 | 入站 | 出站 | 证据/边界 |
|---|---|---|---|
| 语音 SILK | 现场收/发、store、get_msg | 现场 SILK 发送 | 已有 FIELD |
| 语音转码 | `silk`/`wav`/`ogg` 现场通过 | 仅接受 SILK 输入 | 本轮闭合；WAV/OGG 发送需编码器，未实现 |
| 图片 PNG | N6b 现场 | N6b 上传引用、私聊/群 | 已通过 |
| 视频 | 显式拒绝、不入库（`elementType=5`） | `1404` | 实际收发未实现 |
| 文件 | 显式拒绝、不入库（`elementType=3`） | `1404` | 实际收发未实现 |
| 合并转发/卡片/表情/markdown | 不在已支持段 | `1404`，无文本回退 | 新增回归覆盖显式拒绝 |

出站未知段回归：`forward/json/face/video/file/markdown` 均为 `1404` 且不调用文本
sink；不会静默降级。实际视频/文件/合并转发/卡片/表情需要 native 上传/消息段
协议证据，当前不以猜测接入；下一步做只读 native 能力取证，再按格式/方向逐项准入。

### 2026-12-05 N6c native 上传能力只读取证（边界）

用户重启后主根 PID `23636`（`2026-12-05T07:25:41.2052095Z`），
`n6-media-cap-release` 预检 PASS、attach 3.33s、`login_ok=true`；零发送。

```text
session_rich_service=true
msg_send_file=false
msg_upload_file=false
rich_upload_file=false
rich_send_file=false
rich_get_path=false
```

结论：当前 wrapper 的 `MsgService`/`RichMediaService` 没有以这些名字暴露
`sendFile`/`uploadFile`；不能凭符号猜接入。视频/文件/合并转发/卡片/表情的
实际收发仍未实现，现有路径保持显式 `1404`，不假成功。下一步只读枚举
`RichMediaService` 的公开方法名（有界前缀）或另找受证 native 路线，再决定是否
实现；本会话不扩大猜测面。

### 2026-12-05 N6c RichMedia 方法名取证（找到上传入口候选）

主根 PID `6548`（`2026-12-05T07:29:28.4753335Z`），`n6-media-methods-release`
只读 attach，零发送。`media_capabilities` 方法名（有界）显示:

- `RichMediaService` 有 `uploadRMFileWithoutMsg`（native 断言 `argc==1`）、
  `downloadFile*`、`getGroupFile*`、`getRichMediaFileDir`、`getVideoPlayUrl*`、
  `getPttTmpPath` 等；
- `MsgService` 有 `sendMsg`、`getMsgs*`、`getOnlineFileMsgs` 等，但没有
  `sendFile`/`uploadFile`；此前按猜测名字探测均为 false。

结论：文件/视频的可疑上传入口是 `RichMediaService.uploadRMFileWithoutMsg`，
但只有 1 个参数、参数 schema 未取证；不调用、不猜字段。视频/文件/转发/卡片/
表情实际收发继续保持显式 `1404`。下一步用固定参考或受控参数形状取证该方法的
输入合同，再决定是否实现。

### 2026-12-05 N6c 上传入口参考合同（未调用）

固定研究库 `packages/snowcat-core/services/NodeIKernelRichMediaService.ts:269`
给出 `uploadRMFileWithoutMsg` 的 TypeScript 形状:

```ts
{
  bizType: RMBizTypeEnum,
  filePath: string,
  peerUid: string,
  transferId: string,
  useNTV2: string
}
```

`RMBizTypeEnum` 前序值: `KC2CFILE=1`、`KGROUPFILE=2`、`KC2CPIC=3`、
`KGROUPPIC=4`、`KC2CVIDEO=6`、`KGROUPVIDEO=7`、`KC2CPTT=8`、`KGROUPPTT=9`。
该参考也带有直接 OIDB `0x11E9` 的 NTV2 视频上传实现，但与本轮 wrapper 方法
不是同一调用路径。

本项仍未调用：`transferId`/`useNTV2` 的取值和返回结构没有现场证据；
文件/视频实际发送继续显式 `1404`。下一步只能做一次受控的本地上传探针，
或按固定参考实现 OIDB NTV2 上传，不能把参考签名当作已验收。

### 2026-12-05 N6c 受控上传探针（无结果）

用户重启后主根 PID `47056`（`2026-12-05T07:37:26.3928683Z`），
`n6-upload-probe-release` 只读 attach，一次 `uploadRMFileWithoutMsg`：

```text
file=probe.txt (38 bytes), bizType=1, peer=B friend,
transferId=random, useNTV2="1"
returned=undefined
```

调用没有抛出异常，也没有返回 Promise；结果文件只有
`{"label":"returned"}`。没有消息发送、没有断线；daemon 正常停止、bridge 保留。
这既不是上传成功，也不是明确拒绝：该构建下方法可能是回调/监听式，
当前没有拿到上传结果或文件 ID。

临时探针代码已回退，正常源码树不含该调用。下一步需捕获
`RichMediaService` 的上传监听回调，或改走固定参考的 OIDB `0x11E9` NTV2 上传；
在拿到文件 ID/失败码前，文件/视频发送继续保持显式 `1404`。

### 2026-12-05 N6c OIDB NTV2 传输阻塞

用户重启后主根分别 `37900`、`43480`、`34096`、`40756`、`45064`、`44164`、`4168`；
只读 attach，零消息发送；每次正常停止、bridge 保留。

结果:

- 手搓 `OidbSvcTrpcTcpBase` + `NTV2RichMediaReq`（文件 `0x11E9`、图片 `0x11C5`）
  均返回 `result=145`、`errMsg=请求包解析失败`；
- 改用 `NodeQQNTWrapperUtil.getSsoBufferOfOidbReq` 后，返回 721/722 字节
  `Uint8Array`，外层不是 `OidbSvcTrpcTcpBase`；
- 该 payload 以 Buffer/Uint8Array、base64、hex 传给
  `sendSsoCmdReqByContend` 均仍是 `145`。

结论：`sendSsoCmdReqByContend` 不是这条 OIDB 请求的正确传输/封装入口；
继续猜编码没有证据价值。临时探针代码已回退，正常源码树不含这些调用。

下一步需按固定参考实现 native `sendPacket` hook（`napi2native`）或找到
`getSsoCmdOfOidbReq` 对应的发送 API；在拿到 `uKey`/失败码前，文件/视频/转发/
卡片/表情继续保持显式 `1404`。

### 2026-12-05 N6c 收口决策：放弃 native SSO

用户决定放弃原生 SSO/OIDB 上传，保留已验的 wrapper 路径：

- 图片/语音继续走已验的 wrapper 发送与下载；
- 文件、视频、合并转发、卡片、表情不在本代次实现，统一显式 `1404`；
- 不把 `uploadRMFileWithoutMsg` 的 undefined、OIDB 的 `145` 或未加载的 native hook
  当作上传成功；
- 临时 SSO 探针已回退，源码树不含这些调用。

因此 N6c 的“图片/语音之外的媒体”仍不支持，但满足“不支持能力显式拒绝、不丢段假成功”；
feat-008 保持 `in-progress`，不把未验项外推为已完成。

### 2026-12-05 N6c 出站语音转码（WAV/OGG→SILK，离线通过）

新增可选 `silk_encoder` 与 `wav-silk`/`ogg-silk`：

- FFmpeg 将输入解码为 24 kHz 单声道 s16le PCM；
- `rust-silk encode ... --tencent` 输出腾讯 SILK v3；
- 输出再次校验 `#!SILK_V3` 与大小。

真实工具（固定 rust-silk `06b2db...`、FFmpeg `1326dd...`）实测：

- `caligo-silk-wav-...wav` → 470 B SILK；
- `caligo-silk-ogg-...ogg` → 581 B SILK；
- 两者均以 `\x02#!SILK_V3` 开头，任务目录清理。

`media_tool_lab` 8 通过 / 1 ignored；新增 fake encoder 合同覆盖
缺配置、真实命令参数、hash 变坏。该结果只证明本地转码，不证明 QQ 自动
发送 WAV/OGG；发送仍要求外部先产出 SILK Base64。

### 2026-12-06 N6c face / json(card) / markdown 消息段

issue #26 的新增范围只实现无需 native 上传的原生纯数据元素；`forward`/`video`/`file`
仍保持显式 `1404`，因为其发送依赖未取证的上传/resId 路径。

取证（固定 QQNT 应用静态源，本机 `local-evidence/qqnt-core-map-20261016/`）：

- 元素类型枚举：`kElemTypeFace=6`、`kElemTypeArk/ArkStruct=10`、
  `kElemTypeMarkdown=14`、`kElemTypeMultiForward=16`，与既有 1/2/3/4/5/7 对齐；
- 出站 face 构造来自 `<input>`/粘贴路径：
  `{elementType:6, faceElement:{faceIndex:<int>, faceType:<int>}}`；
- Ark 出站来自 guild share/forward 路径：
  `{elementType:10, elementId:"", arkElement:{bytesData:<JSON string>}}`；
- markdown 出站形状来自 streaming 测试：
  `{elementType:14, markdownElement:{content:<string>}}`；
- 这些是 wrapper 同构元素名，不是现场发送回执；QQ 服务端是否接受仍须现场验收。

实现边界：

| 段 | 入站 | 出站 | 校验 |
|---|---|---|---|
| `face` | elementType 6 → `{"type":"face","data":{"id":"<index>"}}` | 与 text/@/reply 有序混排，`faceType=1` | index `0..=2147483647`；faceType `0..=6` |
| `json` | elementType 10 → `{"type":"json","data":{"data":"<bytesData>"}}` | 单独发送，`arkElement.bytesData` 原样 | `bytesData` 必须是合法 JSON 对象且 ≤48 KiB |
| `markdown` | elementType 14 → `{"type":"markdown","data":{"content":"<content>"}}` | 单独发送 | 非空且 ≤48 KiB |
| `forward`/`video`/`file` | 继续整条显式拒绝 | `1404`，不文本回退 | 回归覆盖 |

发送回执仍使用既有闭环：native add/update 回调按元素逐项匹配（faceIndex/faceType、
bytesData、content 精确相等），再用 `getMsgsByMsgId` 精确回读，回读不匹配即
`1501`/unknown，不返回假 `message_id`。入站持久化与 `get_msg` 共用同一
`wrapper_segments_value`，顺序保持。新增逐 chat 能力位
`private_face/group_face/private_json/group_json/private_markdown/group_markdown`；
未声明时动作层返回 `1404`，不会调用文本 sink。

离线验证：

- `caligo-model` lib 23/23（新增 face/ark/markdown 形状与拒绝）；
- `caligo-core` lib 88/88（face/json/markdown 各 5 个正例、坏输入、未声明能力
  与回执 unknown 反例；D8 与 `get_msg` 一致性）；
- `capability_query_lab` 与 `onebot_private_send_lab` 全通过（能力位按 chat 隔离）；
- `caligo-bridge --lib` 110/110；`wrapper_rich_send` 2/2（Node vm 精确回读与
  回读不匹配）；
- 以上是离线合同，不是真实 QQ 发送/渲染证据；`feat-008` 保持 in-progress。

### 2026-12-06 N6c face/json/markdown 真实 QQ 现场

构建 `target-harness/n6c-segments-release`：EXE `2201336A…36C1`、bridge
`5FE22BAC…0FA5`；主根 PID `20624`（`2026-12-06T01:19:06.8728623Z`，Stella/
1694717255），一次准入 attach、`login_ok=true`，仅向登记群 `629933025` 发送。

| 项 | 结果 |
|---|---|
| face 5 条 | HTTP `ok/0`，均返回 message_id；`get_msg` 5/5 段一致 |
| json 5 条 | HTTP `ok/0`，均返回 message_id；`get_msg` 5/5 段一致 |
| markdown 5 条 | HTTP 全部 `1501` unknown；本地消息账本仍落 ID 14–18，重启后 `get_msg` 内容一致，但客户端不显示 |
| 负例 8 条 | 越界/id 非法/JSON 非对象/混合段 → `1400`；forward/video/file → `1404`，无文本回退 |

用户现场确认：face 的 `0/1/14` 正常显示，`255` 与 `2147483647` 为 QQ 不支持
的表情占位符；json 卡片桌面端显示“请在手机 QQ 查看”，手机端可见异常卡片
（符合卡片预期）；markdown 在群内不可见。

结论与调整：

- face/json 的发送、精确回执和 `get_msg` 在现场成立；5 个“QQ 实际支持”的
  face ID 正例仍需下一次新代次补测（本轮两个高位 ID 只是语法正例）。
- markdown 在普通群没有可渲染证据，且回执始终 unknown；生产 bridge 的
  `supports_markdown` 已关闭，出站继续显式 `1404`（保留入站映射），直到
  取得可用的上下文/协议证据。
- 停止后 daemon 退出、bridge 保留、QQ 响应；没有重发、没有假成功。

### 2026-12-06 N6c valid-face 补测与 markdown 关闭现场

构建 `target-harness/n6c-segments-release2`：EXE `5398BB35…E6D4`、bridge
`9781D462…FBD7`；主根 PID `30804`（`2026-12-06T01:33:45.5692100Z`，Stella/
1694717255），一次准入 attach、`login_ok=true`，仅向登记群 `629933025` 发送。

| 项 | 结果 |
|---|---|
| face ID 0/1/2/3/4 | 5/5 HTTP `ok/0`、message_id 1–5，`get_msg` 5/5 段一致；用户确认 5 条均为正常 QQ 表情 |
| markdown | `1404`「当前宿主未声明绑定会话的该消息段能力」，未进入 native 发送 |

停止后 daemon 退出、bridge 保留、QQ 响应。至此 face 的 5 个有效正例与
json 的 5 个正例均有现场回执/`get_msg` 证据；markdown 出站按现场失败保持
显式 `1404`，入站映射仍在。

### 2026-12-06 N6c 合并转发（离线实现）

固定 wrapper 方法表（`wrapper-msg-method-table.json`）确认 `MsgService` 暴露
`buildMultiForwardMsg`、`multiForwardMsg`、`multiForwardMsgWithComment`、
`getMultiMsg`；固定参考 `packages/snowcat-core/apis/msg.ts:286` 的实际路径为：

```ts
multiForwardMsgWithComment(
  msgIds.map(id => ({msgId:id, senderShowName:nick})),
  srcPeer, destPeer, [], new Map()
)
```

并等待 `onMsgInfoListUpdate` 中出现目标会话、自发、`arkElement.bytesData.app =
com.tencent.multimsg` 的卡片。本轮按该 wrapper 路径实现：

- OneBot 输入：`send_group_msg`/`send_private_msg` 的 `message` 只包含
  `{"type":"node","data":{"id":<本地消息ID>}}` 时，解析为单个
  `SendSegment::Forward { native_ids }`；按输入顺序解析同会话已持久化消息，
  保留原生 sender/order，最多 100 条。混合普通段、跨会话、未知/重复 ID
  显式 `1400`；自定义 node 内容尚无自建/克隆路径，显式 `1404`。
- 出站：`qq_rich_send.js` 调用 `multiForwardMsgWithComment`；add/update 只接受
  目标会话、自发、elementType 16 或 `com.tencent.multimsg` Ark 卡片，
  `sendStatus` 2/3 即收敛；卡片内容由 core 的持久 `get_msg` 校验，无匹配
  即 `1501`，不返回假 ID。
- 入站：elementType 16 与 `com.tencent.multimsg` Ark 映射为
  `{"type":"forward","data":{"id":"<resId>"}}`，事件与 `get_msg` 共用。
- 能力：新增 `private_forward`/`group_forward`；未声明返回 `1404`。

离线验证：模型/包装段、store `get_msg`、事件段、node 解析、能力门、Node vm
的 add/update + 回读路径均有回归。真实 QQ 发送/渲染仍待现场。


### 2026-12-06 N6c 合并转发现场

构建 `target-harness/n6c-forward-release4`：EXE `320FC765…A36`、bridge
`D475440B…EA9A`；主根 PID `45168`（`2026-12-06T02:17:25.8638259Z`，
Stella/1694717255），一次准入 attach、`login_ok=true`，目标登记群
`629933025`。

| 项 | 结果 |
|---|---|
| 两条普通消息 | `ok/0`，message_id 1/3 |
| 顺序合并转发（node 1,3） | HTTP `ok/0`，message_id 4；`get_msg` 返回 `{"type":"forward","data":{"id":"kjHOV…"}}` |
| 自定义 node 内容 | `1404` |
| 卡片渲染 | 前一现场代次同一实现下用户确认可展开并看到三条消息 |

回执实现修正：转发卡片的 native 回调没有 cookie，且卡片内容由服务端生成；
现场确认 add/update 的 elementType 16 / `com.tencent.multimsg` 卡片（status 2/3）
即为 native 受理，core 再以持久 `get_msg` 返回的 forward 段/IP 作为最终读回，
不再要求逐字卡片回读。停止后 daemon 退出、bridge 保留、QQ 响应。

### 2026-12-06 N6c 自定义 node 自发/合并转发现场

构建 `target-harness/n6c-forward-release7`:EXE `6CEF4F64...1853`、bridge
`A55AE30D...B237`;主根 PID `44280`(`2026-12-06T03:38:40.7125244Z`,Stella/
1694717255),一次准入 attach。

- 发送两个自定义 node(`custom-self-A`、`custom-self-B`,text 段),Caligo
  先将它们自发到自身 C2C 会话,等 update 成功(sendStatus 2/3)后再调用
  `multiForwardMsgWithComment` 转发到群 `629933025`;
- HTTP 返回 `ok/0`,message_id `3`;`get_msg 3` 返回
  `[{"type":"forward","data":{"id":"7BEvE4..."}}]`;
- 操作者确认卡片可展开,内容为 `custom-self-A` / `custom-self-B`;
- 早期在 add_send(status 1)后立即转发时 native 返回 `2004001`,收敛记录为
  unknown;改为等待自发 update 成功后通过。没有自动重发、没有假成功;
- 已有消息与自定义 node 混合时先克隆到自身会话再转发;非 text 自定义内容继续显式 `1404`;
- 停止后 daemon 退出、bridge 保留、QQ 响应。


### 2026-12-06 N6c 混合已有消息 + 自定义 node 克隆现场

构建 `target-harness/n6c-forward-release8`:EXE `07194B06...A598`、bridge
`B95326AE...C637`;主根 PID `3064`(`2026-12-06T04:17:43.5221833Z`,Stella/
1694717255),一次准入 attach。

- 先发两条普通群消息(ID 3/4),再发送混合转发:一条已有消息 node +
  一条自定义 text node(`mixed-custom-node`);
- Caligo 用 `getMsgsByMsgId` 取已有消息元素,连同自定义 text 依次发送到
  自身 C2C 会话(ID 6/7),再 `multiForwardMsgWithComment` 到群;
- HTTP 返回 `ok/0`,message_id `8`;`get_msg 8` 返回
  `[{"type":"forward","data":{"id":"V2PjVI..."}}]`;
- 操作者确认卡片可展开,内容为 `mixed-source-1` / `mixed-custom-node`;
- 同会话纯已有消息仍走直转路径,保留原发送者;混合/跨会话路径克隆后
  发送者显示为自身,这是 wrapper 克隆的边界;
- 非 text 自定义内容、未知/重复引用继续显式 `1404`/`1400`;
- 停止后 daemon 退出、bridge 保留、QQ 响应。

### 2026-12-19 N6c 视频私聊/群聊出站(issue #24)

固定 profile 的视频出站走 wrapper 原生 `sendMsg` 视频元素与媒体缓存路径,
不调用 #23 的手工 0x11E9/sendPacket hook。上传与消息发送分开建模:

- `upload_video`:只接受有界普通 MP4(`base64://`,≤8 MiB;顶层 `ftyp`/`moov`/`mdat`
  与固定品牌),经配置的 `ffprobe`/`ffmpeg` 探测宽高/时长并提取 PNG 缩略图;
  文件落在 core 私有 `video-uploads-*` 目录,资源 TTL 10 分钟、单账号最多 8 个;
  返回 `upload_id`、大小、SHA-256、宽高、时长、创建/过期时间。
- `delete_video_upload`:删除资源并清理文件;过期/不存在/删除后的引用发送显式
  `1404`。
- `video` 段:仅接受单独发送的 `{"type":"video","data":{"file":...}}`(只允许
  `base64://` 或 `caligo-video-upload:` 标识,额外字段/混段 `1400`);未声明
  `private_video`/`group_video` 能力返回 `1404`。
- 出站 bridge:校验 spool 路径/大小/SHA-256 与 PNG 签名,按视频 MD5 申请
  `getRichMediaFilePathForGuild(elementType=5)` 的 `Ori` 缓存,写视频并把缩略图
  写到相邻 `Thumb/<videoMd5>_0.png`;`videoElement` 携带
  `fileName/filePath/videoMd5/thumbMd5/fileTime/thumbPath(0)/thumbSize/thumbWidth/
  thumbHeight/fileSize`。D8 只关联自发 add/update、按视频 MD5/大小/元素 ID 精确
  回读 `getMsgsByMsgId`,把原生 `fileUuid` 持久化为 `get_msg` 的 `file_id`。
- 入站 `elementType=5` 仍保持显式拒绝,不进入事件/存储。
- 现场发现并修复真实 `ffprobe 8.1.2` 不接受前置 `-nostdin` 的问题;修复前
  `probe` 只在 fake runner 离线通过。`MediaTool::probe_bytes`/`thumbnail_bytes`
  与真实 ffprobe 参数回归已补上。OneBot HTTP 请求体上限提升为 12 MiB 以覆盖
  8 MiB 视频 Base64 上传,IPC 只传路径和哈希(不传输视频字节)。

离线验证(默认构建):
- `cargo test --workspace --locked --offline --target-dir target-harness`:
  model 26/26、core lib 94/94、capability_query_lab 15/15(含视频能力/重启不重放)、
  onebot_private_send_lab 7/7、media_tool_lab 9+1 ignored(含 Daemon 上传生命周期)、
  onebot_query_lab 10/10、bridge `wrapper_video_send` 1/1(Node vm: spool 重校验、
  Ori/Thumb 缓存、add/update+精确回读、坏回读/throw/timeout/入站拒绝)、
  `wrapper_image_send` 3/3、`wrapper_rich_send` 4/4、`resident_lifecycle` 24/24。
- 失败码合同:坏文件/坏 Base64/过大 `1400`;非 MP4/缺元数据 `1400`;媒体工具缺失
  `1404`;超时/停止 `1501`;工具失败 `1502`;容量满/存储失败 `1440`;过期/未知/
  删除后的上传资源 `1404`。上传结果与消息结果分开记录。

现场验证:
- 首个代次 `target-harness/n6c-video-release`(EXE `E548D6F1...B2A9`、bridge
  `390A32F9...3737`)在 PID 23920(Stella/1694717255)一次准入 attach;上传
  `video1.mp4` 因真实 ffprobe `-nostdin` 返回 `1400 视频文件无效...`,零发送,
  bridge 保留;据此修复 probe 并重建 release2。
- 第二个代次 `target-harness/n6c-video-release2`(EXE `12D902AE...7B2A`、bridge
  `6ACC2F68...4F68`)在 PID 3212(`2026-12-17T23:55:46.0344449Z`,账号
  3089665724/〈Ain〉)一次准入 attach,`login_ok=true`,目标私聊 1694717255、登记群
  629933025。证据包:ignored `local-evidence/feat008-n6c-video-field2-20261219/`。
- 私聊 5/5:5 个不同分辨率/时长的 MP4 上传 `ok/0`,按 `upload_id` 发送 `ok/0`,
  本地 ID 1/3/4/5/7,`get_msg` 全部匹配视频段且含宽高/时长和原生 `file_id`;
  上传响应与消息响应分别记录。
- 群聊 5/5:重启前 3/3(ID 8/9/11)`get_msg` 全匹配;第 4 个上传因 8 个在存量资源
  上限返回 `1440 视频上传资源容量已满`(显式失败,无假成功)。core 重启后资源表清空,
  续测上传并发送 video4/video5(ID 13/14)均 `ok/0` 且 `get_msg` 匹配,随后
  `delete_video_upload` 返回 0;合并计数群聊 5/5。
- 负例 8/8:坏文件、非 MP4 PNG、坏 Base64、超大 Base64 均 `1400`;未知资源引用
  `1404`;混合文本+视频、video.data 额外字段均 `1400`;文件段仍 `1404`。
  过期资源与超时/无权限/容量/存储错误由离线合同覆盖,现场另观察到容量 `1440`。
- 恢复/重启:soak 在 90.8s 重启 core(恢复 0.7s),全部 34 次 login/68 次 probe
  成功,journal 前缀保持、14 个事件(10 self_sent + 4 incoming)无缺口/无重复,
  `overall=pass`,停止 exit 0、bridge 保留、QQ 响应;重启后 `get_msg 11` 仍匹配,
  旧 `upload_id` 发送返回 `1404` 且未自动重发。
- 剩余:QQ 客户端实际渲染尚无操作者目视确认;上述 `get_msg` 与 native `fileUuid`
  证明服务端受理和资源引用成立。`feat-008` 保持 `in-progress`; #23 的手工
  0x11E9/sendPacket hook 仍未实现,视频走已验 wrapper 原生路径。

## 2026-12-19 N6c 文件出站：wrapper `fileElement` 路线取证与离线实现
### 上传入口取证（先取证，不借图片/视频结论）
- 固定私有参考 `Napcat-Snowluma-research@7cf025f`（Caligo 研究来源 S19）：
  - `packages/snowcat-onebot/api/msg.ts:750-753`：OneBot `file` 段经
    `createValidSendFileElement` 生成单一 `fileElement` 后走 wrapper `sendMsg`；
  - `packages/snowcat-onebot/api/file.ts:38-58`：返回
    `{elementType:3, elementId:"", fileElement:{fileName, folderId:"", filePath, fileSize}}`；
    需要媒体缓存路径时，先调用 `FileApi.uploadFile(..., ElementType.FILE, 0, true)`；
  - `packages/snowcat-core/apis/file.ts:150-171`：该缓存准备调用 wrapper
    `getRichMediaFilePathForGuild({md5HexStr, fileName, elementType:3, elementSubType:0, thumbSize:0, needCreate:true, downloadType:1, file_uuid:''})`
    并把本地文件复制到返回路径；
  - `packages/snowcat-core/apis/msg.ts` 的 `sendMsg` 将上述元素提交给
    `NodeIKernelMsgService.sendMsg`；`packages/snowcat-core/types/element.ts:210-226`
    列出 `fileName/filePath/fileSize/fileMd5/fileSha/fileUuid` 等字段。
- 本机静态补充：`local-evidence/qqnt-core-map-20261016/selector-170-*/function-dc8e8c.c.txt`
  的 wrapper 元素解码读取 `fileElement`；`wrapper.node` 字符串存在
  `UploadRichMediaFileWithoutMsg`/`SendFileRequestMsg`，但本轮不调用原始 OIDB 或
  独立上传接口。参考库的 `PacketMsgFileElement`（0xE37/0x6D6）属于其 packet 模式，
  不借用来推断 wrapper 路线；#23 手工 0x11E9/sendPacket hook 保持未实现。
- 结论：普通文件走已取证的 wrapper `sendMsg` + 单一 `fileElement` 路线，QQ native
  在 `sendMsg` 内部完成文件上传并发送消息；Caligo 的 `upload_file` 只负责本地有界
  校验/暂存与资源寿命，消息成功仍以 D8 精确回读和持久 `get_msg` 为准。

### 实现边界
- 新增 `upload_file` / `delete_file_upload` 与 `file` 消息段；`private_file` /
  `group_file` 能力独立准入；上传与发送分离。
- 普通文件上限 8 MiB；名称 ≤255 字节，拒绝控制字符、路径分隔符/穿越、Windows
  设备名及可执行/脚本/安装器后缀（`.exe/.dll/.bat/.cmd/.ps1/.js/.jar/.lnk` 等），
  不支持格式在动作层显式 `1400`；最多 8 个资源、10 分钟 TTL，未知/过期/已删资源
  `1404` 且不重发。
- bridge 重新校验暂存文件大小/SHA-256，写入
  `getRichMediaFilePathForGuild(elementType=3)` 返回的 QQ 缓存路径，提交
  `fileElement{fileName, folderId:"", filePath, fileSize}`；D8 只接受 self-send
  add/update 并经 `getMsgsByMsgId` 精确回读（名称/大小/MD5/元素 ID），持久
  `get_msg` 文件段包含 `file`、`name`、`size`、`hash` 与原生 `file_id`。
- 入站 `elementType=3` 继续显式拒绝、不入库，不丢段假成功。

### 离线验证（默认构建）
- `cargo test --offline --target-dir target-harness -p caligo-model --lib`：
  28/28（含 `file` 格式/名称边界与 wrapper 文件记录拒绝负例）。
- `cargo test --offline --target-dir target-harness -p caligo-core --lib`：
  98/98（含文件上传生命周期、失败码/容量与 `get_msg` 持久文件段）。
- `file_upload_lab` 1/1、`capability_query_lab file_dispatch` 1/1（错误能力不
  授权、断线后不重放）、`daemon_chain` 6/6、`onebot_private_send_lab` 7/7。
- `wrapper_file_send` 1/1（Node VM：spool 哈希/大小重校验、QQ 缓存复制、单
  `fileElement` 提交、add/update+精确回读、坏回读/throw/timeout/入站拒绝）。
- 既有 `wrapper_video_send` 1/1、`wrapper_image_send` 3/3、`wrapper_rich_send` 4/4、
  `resident_lifecycle` 24/24、bridge lib 110/110、`onebot_query_lab` 10/10 回归通过；
  `cargo check --workspace --all-targets --offline --target-dir target-harness` 退出 0；
  `cargo test --workspace --locked --offline --target-dir target-harness` 退出 0；
  `init.ps1 -Mode docs` PASS。

### 剩余（现场未做）
- 本轮未做真实 QQ attach/重启；私聊/群聊各 ≥5 正例、真实上传/消息失败与过期
  资源区分、`get_msg`/下载回读字节核对及 QQ 客户端渲染均待现场验收。
- 因此 issue #25 与 `feat-008` 不标记完成；未把上传成功当作消息成功。

## 2026-12-19 N6c 文件出站现场验收（release3 / 提交 c4cdd90）
### 目标与环境
- 发送账号：`1694717255`（Stella）；私聊目标：`3089665724`（〈Ain〉）；登记群：`629933025`。
- 新 QQ 主根：PID `24544`（UTC `2026-12-19T07:27:03.2765659Z`），
  `preflight.ps1` PASS（固定 9.9.36-53644 manifest/模块哈希/PE 审计/唯一 Environment），
  一次准入 attach PASS，`login_ok=true`。
- 构建：`source_head=c4cdd90`（PR #33 远端同 tree commit `831de79`），
  `caligo.exe` SHA-256 `B630FA90A7BA9DE772356AD1B2A95F47355C172E9247E2AB9F00BE7E262B030B`，
  `caligo_bridge.dll` SHA-256 `35F8E3388DFEB95D97BA76E6AA50B0A0B3AF2CF52A13A73DD95574135A4B710E`。
- 证据包：ignored `local-evidence/feat008-n6c-file-field4-20261219/`。

### 正例（10/10，上传与消息结果分开记录）
- 私聊 5/5：上传 `ok/0`，按 `upload_id` 发送 `ok/0`，本地 message_id `2/3/5/6/7`；
  `get_msg` 均为 `type=file`，`name/size/hash(MD5)/file_id` 与目标一致，发送者账号匹配。
- 群聊 5/5：发送 `ok/0`，message_id `9/10/11/21/22`；`get_msg` 文件段全部匹配并含原生
  `file_id`。示例：私聊 `caligo-priv-1.txt`（37 B，hash `7c812fe2...`）返回原生
  `file_id`；群聊 `caligo-group-1.txt` 等 5 条均返回原生 `file_id` 与匹配 MD5。
- `upload_file` 返回 `{upload_id,name,size,sha256,...}`；消息响应只返回 `message_id`，
  未把上传成功当消息成功。

### 负例（11/11）与资源寿命
- 容量满第 9 个上传：`1440 文件上传资源容量已满`（8 资源上限实测）。
- 删除资源后发送：`1404`；再次删除：`1404`；未知/已删资源不重发。
- 坏 Base64、空内容、不支持后缀 `setup.exe`、路径穿越名 `../probe.txt`、上传额外字段：
  均 `1400`；超 8 MiB 上限：`1400`。
- 混合文本+文件、`file.data` 额外字段：`1400`；未知上传资源：`1404`。
- 入站 `elementType=3` 继续显式拒绝，不入库、不假成功。

### core 重启恢复与不重发
- soak 窗口 361s：118/118 login、236/236 version/status、1 次 core crash/restart
  在约 0.2s 内恢复，journal 前缀保持，`overall=pass`，停止 exit 0、bridge 保留、
  QQ 响应。
- 重启后旧 `upload_id` 发送返回 `1404` 且未产生新消息；重启前 `get_msg 11`
  文件段仍可读且 name/hash/file_id 一致。
- 说明：重启后首次 group4 发送在 bridge 重新广播能力前返回显式
  `1404 当前宿主未声明绑定会话的文件发送能力`（未 dispatch、非 unknown）；
  待 bridge refresh 查询就绪后同一未过期上传资源发送一次成功；未对 unknown 自动重发。
- 现场矩阵完成后未做 QQ 客户端目视/手工另存为确认；`get_msg` 与 MD5/native
  `file_id` 证明服务端受理与资源引用成立。

### 历史失败代次与修复
- PID `304`（账号 `1694717255`，pack 按 `3089665724` 配置）：登录身份校验返回 `1502`，
  零发送，bridge 保留；证据包 `feat008-n6c-file-field-20261219`。
- PID `21152`（release1，提交 `bfa2c3b`）：upload 与 native add_send/update 均到达，
  但 D8 对文件回调字段匹配过严导致回执 1501；修复 `0b02743`（结构化匹配 + 有界
  `file_fields` 诊断），证据包 `feat008-n6c-file-field2-20261219`。
- PID `18148`（release2，提交 `0b02743`）：私聊 5/5 + 群聊 1/1、`get_msg` 全匹配；
  群聊第 2 条受临时 elementId/`sendMsg` Promise 时序影响超时；修复 `c4cdd90`
  （文件最终 update 直接触发精确回读、回读成立即收敛，不以偶发 Promise 延迟否定
  已持久消息），证据包 `feat008-n6c-file-field3-20261219`。
- 所有失败代次保持 bridge 保留、不重接；历史包仅本机 ignored 保存。

## 2026-12-19 N6b 非 PNG 图片格式离线切片（issue #27，现场待验收）

### 固定格式清单与 wrapper 证据

固定普通图片准入清单为 **PNG / JPEG / GIF / WebP**。证据来自固定私有参考
`7cf025f` 的静态合同与类型定义（只读，不引入参考代码或新依赖）：

- `packages/snowcat-core/types/msg.ts`：`PicType` 定义 `NEWPIC_JPEG=1000`、
  `NEWPIC_PNG=1001`、`NEWPIC_WEBP=1002`、`NEWPIC_PROGERSSIV_JPEG=1003`、
  `NEWPIC_GIF=2000`；`NEWPIC_APNG=2001`、`NEWPIC_SHARPP=1004`、
  `NEWPIC_BMP=1005` 不在本轮准入清单，继续显式拒绝。
- `packages/snowcat-core/helper/msg.ts`：发送参考默认 `NEWPIC_JPEG=1000`，
  当前主动映射为 `gif -> 2000`；Caligo 依检测到的真实 magic 选择扩展名与
  `picType`（PNG/JPEG 发送 `1000`，GIF `2000`，WebP `1002`），不信任文件名。
- `packages/snowcat-image-size`：JPEG/GIF/WebP 尺寸解析器形态；Caligo 以纯
  Rust 有界结构校验实现，不调用外部程序或网络。

### 实现与边界

- **校验/模型**：`image.rs` 限定单文件 ≤128 KiB、边长 ≤32768、像素积 ≤1e8；
  PNG 复用原 chunk/CRC/IHDR/IDAT/IEND 校验，JPEG 校验 SOI/SOF/SOS/EOI 与
  尾随数据，GIF 校验头/扩展/图像块/终止符与子块边界，WebP 校验 RIFF 长度、
  已知块与 VP8/VP8L/VP8X 尺寸；APNG/动画 WebP 与 BMP/TIFF/SVG 等显式
  `UnsupportedFormat`。`ImageInfo`/`ImageUpload` 携带 `format`（旧记录默认
  PNG），`ImageDownload` 返回 `image_hex` 并按格式校验字节/尺寸/格式。
- **按方向/格式独立准入**：新增 `BridgeMsg::ImageCapabilities`（私聊/群聊 ×
  入站/出站 × 四格式）；缺省 advertisement 仅保留旧 PNG 合同。D8 入站按
  `picType` 推导格式并拒绝未准入格式；D9 发送、查询回读与 daemon 事件/查询
  分别按方向与格式门控。未准入或未验格式返回显式 `1404`，不走文本回退。
- **上传/发送/下载**：`upload_image` 接受四格式 Base64 与 `caligo-upload` 引用；
  坏文件/坏 Base64/过大 `1400`、不支持格式 `1404`、容量满 `1440`、未知/过期/
  跨账号 `1404`；资源仍为账号隔离 8 个/1 MiB/10 分钟 TTL。发送脚本按检测格式
  生成 `<md5>.<ext>` 缓存名与元素 `picType`；查询/下载缓存与临时文件同样按
  格式扩展名，输出校验字节/尺寸/md5；现场 release2 修正为自发送缓存回调
  在精确消息/元素/格式/md5 路径绑定下允许 `chatType=null`，PNG `picType=1001`
  仍保持严格。`get_image` 返回 `image.<ext>` 与原始
  字节，失败仍映射 `1440/1404/1501`。
- **离线回归**：model 31/31、core lib 101/101、bridge lib 111/111；
  `wrapper_image_formats` 5/5（D8 入站 4 格式 × 2 会话 × 5 正例、D9 出站同
  维度 5 正例、格式/会话独立准入负例、坏文件/坏格式/超时/缺失/未准入显式失败、
  查询下载四格式正例与失败码）；`wrapper_image_contract` 5/5、
  `wrapper_image_send` 3/3、`wrapper_media_result` 2/2、
  `capability_query_lab` 17/17、`wrapper_image_chain` 1/1；`./init.sh -Mode all`
  PASS（docs 15 live docs/764 links，default 576 passed/74 suites，research 636
  passed/74 suites，0 failed；日志 `target-harness/init-all-image-formats.log`）。
- **未闭合**：真实 QQ 私聊/群聊各格式 5 正例、实际渲染与缓存行为、真实超时/
  过期/原生资源寿命仍待现场窗口；未验格式继续拒绝；现场结果见下节，
  issue #27 已关闭，`feat-008` 因依赖 feat-006/feat-005 仍 in-progress 而保持 in-progress。

## 2026-12-19 N6b 非 PNG 图片格式现场验收（release2 / 提交 e79c1f2）
### 目标与环境
- 发送账号：`1694717255`（Stella）；私聊目标：`3089665724`（〈Ain〉）；登记群：`629933025`。
- 新 QQ 主根：PID `9840`（UTC `2026-12-19T08:56:08.1520516Z`），`preflight.ps1` PASS
  （固定 9.9.36-53644 manifest/模块哈希/PE 审计/唯一 Environment，无可见主窗口但
  模块/登录确认），一次准入 attach PASS，`login_ok=true`。
- 构建：`source_head=e79c1f2`（release2 修复目录联接缓存路径校验），
  `caligo.exe` SHA-256 `FE71CFAC7E09AEEF98766DDB9F770CAAAA067D11A507702AEE0045BCF6F2BE09`，
  `caligo_bridge.dll` SHA-256 `9836068B4B6B15F3A80E043EDB2341E8C097710622BAAC65FF23B4B2D3D2A4FF`。
- 证据包：ignored `local-evidence/feat008-n6b-image-formats-field2-20261219/`。

### 正例（30/30，上传与消息结果分开记录）
- JPEG：私聊 5/5（message_id `1/3/4/8/12`），群聊 5/5（`15/17/19/24/26`）。
- GIF：私聊 5/5（`29/31/33/37/39`），群聊 5/5（`40/41/43/44/46`）。
- WebP：私聊 5/5（`47/49/50/52/53`），群聊 5/5（`56/58/63/68/70`）。
- 每条均先 `upload_image`（`format/size/sha256/width/height/TTL` 匹配），再单次发送；
  `get_msg` 全为 `image` 段且 `file` 为 `caligo-image:<account>:<id>`，原生 `file_id`
  30/30 非空；`get_image` 返回 `image.jpg` / `image.gif` / `image.webp`，解码字节、
  MD5、`file_size` 与发送前原始字节一致（下载 187.9–313.7ms，发送约 7.3–9.9s）。
- 每条后 `delete_image_upload` 成功释放容量；会话结束 `get_login_info` 正常。

### 负例（14/14）、TTL 与容量
- 坏 Base64、截断 JPEG、超大图：`1400`；不支持 BMP 上传/发送：`1404`；
  混合文本+图片：`1400`；未知上传 id：`1404`。
- 上传后删除再发送：`1404`，再次删除：`1404`；未知 `get_image` token：
  显式 `1440 图片文件标识不存在`（原始 runner 误期望 1400，现场复核为 1440）。
- 文件保留 10 分钟 TTL 到期后发送与删除均 `1404`；8 资源占满后第 9 个上传 `1440`
  且清理成功。
- 未验格式继续显式拒绝，无丢段/无文本回退。

### soak 与停止边界
- soak 1081s：107/107 login、214/214 version/status probe、0 失败；1 次 core
  kill/restart 0.18s 恢复、journal 前缀保持；control stop exit 0、bridge 保留、
  QQ 响应、进程增长有界，`overall=pass`。

### 历史失败代次与修复
- PID `34688`（release1 `373e385`）：JPEG/GIF/WebP 私聊/群聊各 1 条发送与 `get_msg`
  成功（8 个快负例通过），但 `get_image` 全部 `1440`；根因是 QQ 图片缓存目录
  `C:\Users\Vegetable\Documents\Tencent Files` 指向 `E:\TencentData\Tencent Files`
  的目录联接，查询脚本要求 `realpath(parent)` 等于原始父路径而拒绝。修复 `e79c1f2`
  按真实父目录规范化预登记缓存路径，并接受联接路径/真实路径指向同一缓存文件；
  junction 回归通过。失败包保留在 `local-evidence/feat008-n6b-image-formats-field-20261219/`。

### 边界
- 本轮现场覆盖自发送上传/发送/`get_msg`/`get_image` 与负例/TTL/容量/soak；
  非 PNG 真实异号入站、QQ 客户端目视渲染与人为网络超时未在此轮强制覆盖。
- issue #27 已关闭；`feat-008` 的 done_criteria 证据均已闭合，但依赖
  `feat-006` 仍 in-progress，按 `check-docs` 规则状态保持 in-progress；未把发送成功或上传成功单独当作完整验收。

## 2026-12-20 N6c OneBot 语音 record 接受 WAV/OGG 并自动编码 SILK（issue #29，离线实现）

### 实现边界
- `record.data.file` 在既有腾讯前缀 SILK v3 的 `base64://` 行为之外，识别
  `RIFF....WAVE` 与 `OggS` 输入；按配置的 `silk_encoder` 在私有任务目录内转码为
  有界腾讯 SILK v3，再走既有语音发送、能力门控、发送回执与持久 `get_msg` 路径。
- 输入上限 4 MiB 且受本机 `max_input_bytes` 限制；中间 PCM 与编码输出受本机
  `max_output_bytes` 限制，编码结果还必须满足 128 KiB/50 封装包发送上限。
- 缺编码器 `1404`；坏 Base64/坏 magic/超大输入 `1400`；超时或停止 `1501`；
  工具失败/坏输出 `1502`；编码输出超限 `1404`。转码失败不派发、不假成功；
  转码成功仍须等待 native 回执和持久 `get_msg` 投影。

### 离线验证
- `cargo test -p caligo-core --test media_tool_lab --test voice_record_transcode_lab --locked --offline --target-dir target-harness`：
  `media_tool_lab` 10 passed / 1 ignored；`voice_record_transcode_lab` 2 passed
  （WAV/OGG × 私聊/群聊各 5 即 20 个正例均匹配精确回执与 `get_msg`；坏输入、
  超大、缺工具、超时、停止、工具失败、坏输出、输出超限与未声明能力反例均无派发）。
  该组测试使用 fake process runner，只证明本地合同，不构成 QQ 现场验收。
- 真实工具冒烟：`caligo-media --config ... wav-silk/ogg-silk` 将本机样本转为
  470 B / 581 B 腾讯前缀 SILK，任务目录保持为空。

### 现场验收
- 现场结果见下节：真实 QQ 私聊/群聊 WAV/OGG 各 5 正例、16 个反例、受控 core
  重启与 journal 保持均通过；issue #29 已关闭，`feat-008` 因依赖链
  feat-006 → feat-005 仍 in-progress 而保持 in-progress。

## 2026-12-20 N6c OneBot 语音 record WAV/OGG 自动编码现场验收（issue #29，通过）

### 目标与环境
- 发送账号：`1694717255`（Stella）；私聊目标：`3089665724`（〈Ain〉）；登记群：
  `1060875482`（Entropy Studio）。
- 新 QQ 主根：PID `28764`（UTC `2026-12-20T08:59:04.5613520Z`），
  `preflight.ps1` PASS（固定 9.9.36-53644 manifest/模块哈希/PE 审计/唯一 Environment），
  一次准入 attach PASS，`login_ok=true`。
- 构建：`source_head=d21b48f`（release2：`4c33b73` 自动编码 + `d21b48f` 语音缓存路径
  realpath 规范化）；`caligo.exe` SHA-256
  `14389F42CDC0BCAA7F402BAF209A5C92C4676062F3949580B0A9BE3AB03BE9BA`，
  `caligo_bridge.dll` SHA-256
  `C5AC361B996F3D704A012D4ECE3E743DC518D1BFDBD66CCAC13E929D56EB86FD`。
- 证据包：ignored `local-evidence/feat008-n6c-voice-record-field-20261220c/`；
  汇总 `field-voice-summary.private.json`（`overall=pass`）、逐条
  `field-voice-send.private.json`、阶段 `field-voice-phases.private.json`。
- 发送前只读 `get_group_member_info(group=1060875482, user=1694717255)`：
  `shut_up_timestamp=0`，群成员门通过。

### 正例（20/20，WAV/OGG × 私聊/群聊各 5）
- 私聊 WAV 5/5：message_id `1/3/12/13/19`。
- 私聊 OGG 5/5：message_id `21/24/27/29/33`。
- 群聊 WAV 5/5：message_id `34/36/37/38/40`。
- 群聊 OGG 5/5：message_id `41/42/43/44/46`。
- 每条均为单次 `send_private_msg`/`send_group_msg`：HTTP `ok/0`；`get_msg`
  验证 `message_type`、发送者账号、单 `record` 段及 `file` token
  `caligo-voice:1694717255:<id>`；`get_record` 返回 `voice.silk`，`file_size`、
  腾讯 SILK 头、字节/MD5/SHA-256 与独立 `caligo-media` 编码出的预期 SILK 完全一致。
  转码成功未单独当作发送成功；每条仍需 native 回执与持久 `get_msg` 投影。
- 发送耗时约 6.5–9.9 秒（QQ `update` 回调延迟），20/20 均在 30 秒发送预算内完成。

### 反例（16/16，均无派发/无新消息）
- 普通反例 10/10：坏 Base64 `1400`、坏 magic `1400`、空内容 `1400`、路径输入
  `1400`、URL 输入 `1400`、损坏 WAV 工具失败 `1502`、超 4 MiB 输入 `1400`、
  编码输出超 128 KiB 发送上限 `1404`、文本与语音混段 `1400`、非法目标 `1400`。
- 缺编码器可执行文件 2/2：将配置的 `rust-silk-encode.exe` 改名后，WAV/OGG
  分别返回 `1404 未配置或不可用语音编码器`，消息存储不变。
- 缺编码器配置 2/2（受控 core 重启）：换用无 `silk_encoder` 配置的重启后
  WAV/OGG 均返回 `1404 未配置语音编码器`；恢复 3.5 秒，bridge 保持映射、login
  恢复、journal 前缀保持，重启前最后一条正例 `get_msg 46` 仍匹配。
- 超时 2/2：首版 `timeout_ms=1` 导致 daemon 启动自检 `--version` 先超时并正确
  拒绝启动；改为 `timeout_ms=1000` 并以 73 秒大 WAV/OGG 验证（启动约 0.1–0.2 秒、
  编码约 3 秒），启动成功后在发送阶段超时，WAV/OGG 分别返回
  `1501 语音转码超时或已停止`（约 1.27 秒 / 1.39 秒），outbound 消息数保持 20。
- 全部反例后 outbound 消息数保持 20，journal 消息记录总数保持 47；失败请求未
  进入派发或产生假成功。

### 重启与停止
- 初次 attach 后受控 core 崩溃/重启（缺编码器配置）恢复 3.5 秒；journal 前缀
  SHA-256 保持；bridge 重连并恢复 login。
- 超时阶段初次 daemon 起动失败后，在同一已映射 bridge/同一 journal 上以修正配置
  补跑成功；运行 4.32 秒恢复、journal 前缀保持。
- 最终正常停止：daemon exit 0、HTTP 端口关闭、bridge 保留、QQ PID `28764`
  响应正常、无残留 caligo 进程；QQ 客户端人工播放/目视未在本轮强制确认。

### 历史失败代次与修复
- PID `2464`（release1 / 提交 `4c33b73`）：首条 WAV 转码成功到达 bridge，但返回
  `1502 native send rejected: native code 3`，bridge 诊断
  `invalid_voice_storage_path`；根因是 QQ 语音缓存父目录存在 junction/realpath
  差异，`qq_voice_send.js` 仍做严格字符串相等。修复提交 `d21b48f`：接受对象/路径
  返回并规范化 `realpath(parent)`，保留绝对路径/basename/文件身份检查；新增
  junction 与对象返回回归（`wrapper_send` 17/17、`wrapper_voice_cookie` 2/2、
  `wrapper_media_result` 2/2、`wrapper_result_capacity` 1/1）。失败包
  `local-evidence/feat008-n6c-voice-record-field-20261220/`。
- PID `12808`（release2 / 提交 `d21b48f`）：5 条私聊 WAV 全部通过，群 `629933025`
  首条 WAV 返回 `1501`（约 9.98 秒），`ReceiptAudit` 为
  `send_result_ambiguous=120`；只读续查未发现该群语音落库（ID 9–15 不存在，
  ID 8 为群内其他成员文本），未证明 `120` 语义；操作员改用群 `1060875482`。
  runner 增加群成员禁言只读门与私聊优先顺序。失败包
  `local-evidence/feat008-n6c-voice-record-field-20261220b/`。

### 边界
- 本轮未由操作者确认 QQ 客户端播放/渲染；未解析群 `629933025` 的
  `send_result_ambiguous=120` 语义；未做网络故障注入（仅做编码器超时）。
- issue #29 已关闭；`feat-008` 的 done_criteria 证据已闭合，但依赖
  `feat-006` → `feat-005` 仍 in-progress，按 `check-docs` 规则保持 in-progress；
  未把转码成功或群切换当作未验证能力的替代证据。

## 2026-12-21 N6b 图片上传资源生命周期与 native 删除语义（issue #28）

### 产品合同（本地 TTL 与 native 生命周期分离）

- **本地上传资源**：`upload_image` 只把有界普通 PNG/JPEG/GIF/WebP 保存在 daemon
  内存，按账号隔离，上限 8 个 / 合计 1 MiB / 10 分钟 TTL；响应给出 `upload_id`、
  `size`、`sha256`、`width`、`height`、`format`、`created_at_unix_ms`、
  `expires_at_unix_ms`。该资源 id 是本地上传资源，不是 native QQ 媒体 id，
  其 TTL 也不代表 QQ 侧资源寿命。
- **引用发送**：`send_private_msg`/`send_group_msg`/`send_msg` 的 image `file`
  接受存活的 `caligo-upload:` id；引用发送时解析本地字节并重新校验格式，发送结果
  与上传结果独立返回。native 上传仍发生在发送回调内部。
- **读取与显式失败**：`get_image` 对存活的 `caligo-upload:` id 返回
  `base64`/`file_size`/`file_name`（不暴露本地路径）；对已删除、过期、未知或
  跨账号的上传 id 返回显式 `1404 上传资源不存在或已失效`，`data=null`，不返回
  空字节或假成功。`delete_image_upload` 与引用发送对同一批失效状态同样显式
  `1404`；本地 TTL 到期后资源被清理，容量随之释放。
- **阶段独立**：上传返回资源元数据；引用发送返回独立 `message_id` 并持久化
  `caligo-image:` token；`delete_image_upload` 只释放本地 daemon 字节并返回
  `{}`；之后读取已持久化消息及其 token 不受本地删除影响，仍由 `get_msg`/
  `get_image` 独立查询 native 资源。
- **native 媒体 ID 与不可用边界**：自发送/查询回执中的 native `fileUuid` 作为
  `ImageInfo.file_uuid` 持久化，并在 `get_msg.image.data.file_id` 暴露；它不提供
  独立回源或无期限保证。旧消息的 native 资源不可用时，bridge 返回
  `rejected 404 image message unavailable`，core 映射为显式
  `1440 图片资源不可用或已失效`（协议损坏仍保持原合同失败）；超过当前 128 KiB
  下载上限的已持久消息在读回前即返回显式 `1404 图片超过当前下载上限`。
- **删除边界**：没有取得 native QQ 主动删除媒体资源的可验证入口/回执，因此
  `delete_image_upload` 只保证删除本地 Caligo 上传资源，不声称 native QQ 媒体
  已删除；本地 TTL 到期也不声明 native 资源同步回收。产品只保证本地 TTL 与上述
  显式失败语义。

### 跨 QQ 重启/跨代次现场证据（沿用既有记录，本次未新增 QQ 现场动作）

- 正例：`2026-12-05 N6b native 图片媒体 ID 持久化（通过）`与本文件
  `2026-12-05 资源寿命跨代次现场`中，跨 QQ 重启后持久 `get_msg` 仍返回原图片
  段、`caligo-image:` token 与 native `file_id`；`2026-12-05 N6b 图片不可用显式
  wording（通过）`记录同一已失效样本的 `get_image` 返回
  `1440 "图片资源不可用或已失效"`、`data=null`、无字节且不重试。
- 失效反例：`2026-12-05 N6b native 图片资源有效期（跨代次，边界）`与
  `2026-12-05 资源寿命跨代次现场`记录跨 QQ 重启后旧消息 native 读取失败：
  128 KiB 内样本返回 `1440`（显式不可用），超过上限样本返回
  `1404 图片超过当前下载上限`，均无字节、无假成功。
- 上传→引用发送→删除/TTL→读取的本轮离线与既有现场边界：`2026-12-19 N6b 非 PNG
  图片格式现场验收`已覆盖上传/引用发送/`get_msg`/`get_image`、逐条删除、TTL 到期
  `1404`、容量 `1440` 与 core 重启；本节离线实现补齐本地上传 id 的直接读取与
  删除后持久消息仍可独立读取的回归。

### 离线实现与回归

- `get_image` 接受存活 `caligo-upload:` id 并返回与消息图片一致的
  `base64`/`file_size`/`file_name`；删除/过期/跨账号/未知显式 `1404`。
- core 对 bridge 图片不可用 `rejected 404 image message unavailable` 与
  `InvalidResponse` 统一映射为 `1440 图片资源不可用或已失效`，其它协议错误保持
  原失败合同。
- action schema 明确标注本地上传资源 10 分钟 TTL、删除仅本地、不声称 native 已删。
- 回归：`cargo test -p caligo-core --lib --locked --offline --target-dir target-harness`
  101 passed；`onebot_private_send_lab` 7 passed（含上传→读取→引用发送→删除→
  显式失败、删除后持久消息 `get_image` 仍成功）；`onebot_query_lab` 10 passed；
  `capability_query_lab` 17 passed；`wrapper_image_chain` 1 passed。
- 本次为离线实现与既有现场证据复核，未新增 QQ 现场发送/重启动作；native 主动
  删除与真实 native 有效期时长仍按未取证处理，不提升 feat-008 状态。

## 2026-12-21 issue #23：52230 native sendPacket hook 常量与隔离宿主验证（research-only）

### 静态反推（52230，wrapper SHA-256 `63112AB9…87A5F0`）

- `QQ_NAPI_SEND = 0xBF2B5F`（函数 `0xBF2B5F..0xBF2C3A`）、`QQ_NAPI_RECV = 0x23BB4DD`
  （`0x23BB4DD..0x23BB6B5`）沿用既有值，入口前缀与 53644 参考逐字节一致。
- 补齐 `QQ_STRING_FILL = 0x75C4E0`（`0x75C4E0..0x75C553`，前 16 字节与 53644 `0x77DE00`
  相同、函数长度同为 `0x73`；libc++ `string(size, char)` 结构一致）。
- 补齐 SSO 返回点 `0xFB48A9`：`sendSsoCmdReqByContend` N-API callback `0xFB47D4..0xFB49D8`
  内第二次 `call 0xBF2B5F` 的返回地址（首次调用返回 `0xFB4899`）；该函数 LEA 引用方法名
  `0x47D061E = "sendSsoCmdReqByContend"`，PE 异常表边界与 wrapper 方法表 index 234 一致。
- 详细证据与脚本见 [研究记录](../research/2026-12-21-qq52230-napi2native-hook.md) 与 ignored
  `local-evidence/feat008-n6-hook-52230-20261221/`。

### 隔离 52230 宿主验证（lab）

- 在 ignored 证据目录构建 52230 专用 `napi2native` 副本（只改常量/函数终点/SSO 返回点/
  wrapper 摘要；不改产品与 contracts），产物 SHA-256 `16BFBE6B…91C2B`。
- 从本机 52230 安装包解压副本启动全新隔离 QQ 52230 主进程（空 profile，无账号数据/凭据、
  无聊天读取、零 OneBot/Caligo 发送）：入口与 wrapper hash 核对通过；`initHook('C3EE2F','24A6355')`
  以 `ERR_UNSUPPORTED` 拒绝；`initHook('BF2B5F','23BB4DD') === true`；`hookStats` 初始/最终
  `{send:0, recv:0}`；安装后 wrapper session/login getter 可调用（`msfStatus=3`）；`stopHook()`
  `true` 且幂等 `false`；窗口结束进程仍 `STILL_ACTIVE (0x103)`，随后 Job 控制停止，无崩溃。
- 现有运行中 QQ PID `3212`/`28764` 未受影响；本轮未做任何产品注入或消息发送。

### 已登录 52230 现场验证：0x11C5/0x11E9 可解析 NTV2 响应（2026-12-21）

- 隔离真实 QQ 52230 宿主使用全新 profile；操作者手动在 QQ 登录窗口扫码
  （账号 `1694717255`），探针在登录确认前不安装 hook，未打开聊天、未发送 OneBot/Caligo
  消息。入口/wrapper hash 核对通过；活动会话键 `nt_2`，`getMsgService().sendSsoCmdReqByContend`
  可用（该构建下 `getSessionId()` 非纯数字，登录态以服务表面判断）。
- `initHook('BF2B5F','23BB4DD') === true`，53644 RVA 对以 `ERR_UNSUPPORTED` 拒绝；
  `hookStats` `{send:0,recv:0}` → `{send:1,recv:1}`；`stopHook()` `true` + 幂等 `false`；
  `HOST_EXIT=0`，无崩溃。
- 单次 `sendSsoCmdReqByContend('OidbSvcTrpcTcp.0x11C5_100', <270 B OIDB包>)`
  （NTV2 body 260 B，目标取当前账号自身 `authData.uid`）369 ms 返回
  `{result:0, errMsg:"success"}`，`rspbuffer` 2101 B：
  - OIDB `command=0x11C5`、`subCommand=100`、`errorCode=0`、`body=1356 B`；
  - NTV2 `respHead.retCode=0`（线上省略，proto 默认值）、`message="success"`；
  - NTV2 `upload`：`uKeyTtlSecond=255600`、IPv4×4、IPv6×4、`msgInfo`/`compatQMsg`/域名存在；
    `uKey` 省略，与 `tryFastUploadCompleted=true` 命中 fast-upload 一致；
  - 响应含 TRPC 元数据字段 11×5（`trpc-sso`、`client_conn_seq`、`sso_clientid` 等）。
- 证据：ignored `local-evidence/feat008-n6-hook-52230-20261221/field/output/result.json`、
  `response_0x11C5.bin`、`response_0x11C5.parsed.json`、`stages.jsonl`、`field/host.log`。
- 已有证据仅证明首次 `hookStats.send/recv=1` 与 fast-upload 完成响应；唯一内容 0x11C5 与
  0x11E9 现场响应在第二次手动扫码后补齐（见下）。
- 副作用：扫码使用已在运行的主账号 `1694717255`，QQ 登录把原 53644 主根 PID `28764` 挤下线；
  另一主根 PID `3212`（`3089665724`）未受影响。未修改产品、既有 bridge 或用户数据目录。

### 0x11C5 唯一 PNG + 0x11E9 视频现场响应（2026-12-21，全部闭合）

第二次在隔离 52230 登录窗口扫码（同一 profile，活动会话 `nt_2`；登录前不装 hook，零消息发送）：

- 唯一 79 B PNG（MD5 `4cd70161…3044`）的 `0x11C5`（OIDB 269 B / NTV2 259 B）返回
  `{result:0, errMsg:"success"}`，`rspbuffer` 2682 B：
  - OIDB `errorCode=0`、`body=1861 B`；
  - NTV2 `retCode=0`（线上省略）、`message="success"`；
  - `uKey` 338 B（SHA-256 前缀 `1f7c216672c7831e`）、TTL `255600`、IPv4×4、IPv6×4、
    `msgInfo`/`compatQMsg`/域名存在。
- 48 B 合成 MP4 + 632 B 1×1 JPEG 缩略图的 `0x11E9`（OIDB 364 B / NTV2 354 B）返回
  `{result:0, errMsg:"success"}`，`rspbuffer` 2968 B：
  - OIDB `errorCode=0`、`body=2147 B`；
  - NTV2 `retCode=0`（线上省略）、`message="success"`；
  - `uKey` 338 B（SHA-256 前缀 `f4bbbc49b6f8ca3c`）、TTL `255600`、IPv4×4、IPv6×4、
    `msgInfo`/`compatQMsg`/域名存在、`subFileInfos_count=1`。
- `hookStats` `{send:0,recv:0}` → `{send:2,recv:2}`，`stopHook()` `true` + 幂等 `false`，
  `HOST_EXIT=0`，无崩溃；零消息发送。
- 证据：ignored `local-evidence/feat008-n6-hook-52230-20261221/field/output-more/` 下
  `result-more.json`、`request_0x11C5_unique.bin`、`request_0x11E9.bin`、
  `response_0x11C5_unique.bin`、`response_0x11E9.bin`、`stages.jsonl`。

### 事实更正与边界

- **issue #23 验收三项均已闭合**：`initHook` 在 52230 登录宿主成功且不崩溃；0x11C5 返回
  可解析 NTV2 响应（含显式 338 B `uKey`）；0x11E9 请求形状已现场发送并返回显式 `uKey`；
  全程零 OneBot/Caligo 消息发送，失败/异常无。
- issue #23 文本称本机运行 52230，但实际运行宿主为 `9.9.36-53644`（wrapper
  `0D8B9444…D534C`）；参考 addon 的 53644 常量本就适用该宿主。文件/视频出站已由 #24/#25
  wrapper 原生路径现场通过；#23 保持 research-only，不升级产品能力，不把 52230 偏移或 addon
  注入产品。
- 隔离扫码把原 53644 主根 PID `28764`（`1694717255`）挤下线且未自动恢复；PID `3212`
  （`3089665724`）仍运行。

## 2026-12-21 N6c 合并转发剩余缺口（issue #26 / #17，离线实现 + 三代次现场验证）

本段补齐 issue #26 注释中仍开放的代码面（视频 #24、文件 #25、图片 #27/#28、语音 #29
已在此前提交闭合）；离线合同之后经三代次真实 QQ 现场迭代，最终在 PID `7728`
通过，详见末尾“合并转发现场验证（三代次）”。本节先保留产品合同与离线验证，
其中“待现场”表述由文末现场记录取代。

### 产品合同

- **自定义 node 非 text 内容**：`node.data.content` 继续接受字符串与段数组；段数组支持
  有序 `text` / `face` / `json`（Ark `bytesData` 必须是 ≤48 KiB 的 JSON 对象，且单独存在），
  可混合 `text` + `face`；`image`/`video`/`file`/`record`/`markdown`/`at`/`reply`/
  `forward`/`node` 在自定义 node 中继续显式 `1404`，未知段同样拒绝，不丢段、不降级为文本。
  自定义 node 的 `user_id`/`uin` 仅允许缺省或等于当前账号，其它发送者身份显式 `1404`
  （任意 `user_id` 改写需要 packet 级 multi-msg 上传路径，当前 wrapper 路径不具备）；
  可选 `nickname`/`name`（≤256 B、无控制字符）经 `multiForwardMsgWithComment` 的
  `senderShowName` 传入；现场卡片摘要与 `get_forward_msg` 仍回显账号原生昵称
  `Stella`，不声称自定义昵称渲染已取证。`time`/`source`/`news`/`summary`/`prompt`
  等未取证字段显式 `1404`，未知字段 `1400`。
- **合并转发发送者身份**：纯已有消息且全部来自同一来源会话时，桥接以该来源会话为
  `srcContact`、目标会话为 `dstContact` 调用 `multiForwardMsgWithComment`，不再仅为跨会话
  转发而克隆到自身；同会话与跨会话直转均保留原生发送者；已有消息引用须按原生时间非降序，
  非时间序输入在派发前显式 `1400`（`b0a433b` 后现场验证），避免原生按时间重排后发送成功但
  回执 `1501`，按时间序输入通过。混合已有+自定义或多来源
  已有消息仍需先自发克隆，克隆节点发送者显示为自身（PR #31 已记录的原生边界）；要保留
  任意自定义 `user_id`/昵称需要 packet 级 multi-msg 上传/改写路径，仍不作为已支持能力。
  issue #26 的“顺序保持”与“引用保持”在两条路径均有离线断言；现场覆盖同会话、
  跨会话直转与按原生时间序的嵌套转发。
- **逐节点精确回执**：转发卡片 update（目标会话、自发、elementType 16 或
  `com.tencent.multimsg` Ark、sendStatus 2/3）不再直接作为最终内容回执；桥接调用
  `getMultiMsg(peer, cardMsgId, cardMsgId)` 要求返回节点数、顺序、发送者身份
  （`senderUin` 相等，或 `senderUin` 为 `0`/空时按 `senderUid` 核对）与每个元素的规范化
  形状（text/at/face/reply/ark/markdown/forward/媒体）与发送前预期逐项一致，才返回
  `done`/`message_id`。内层节点 `msgId` 由服务端重新分配，只要求存在且用于嵌套递归，
  不与源消息 ID 比较；转发卡片元素统一按 forward 语义比较（不回显 resId 差异）。
  缺失 `getMultiMsg`、查询失败、节点错位或元素/发送者不匹配均返回 `unknown`
  （OneBot `1501`），并带固定节点/段位诊断标签，不自动重发；core 仍须等待持久化
  `get_msg` 投影后才返回 ID。
- **入站合并转发内容展开**：新增 OneBot 只读动作 `get_forward_msg`（入参
  `message_id` 或 `id`；`id` 支持本地消息 ID 或已持久化 forward 段的精确 `resId`）。
  通过新增 pilot-only `HostQuery::ForwardMessages` 在桥接侧调用
  `getMultiMsg(peer, rootMsgId, parentMsgId)`，把返回的 `msgList` 归一化为有界
  `ForwardMessageRecord`；`senderUin`/`peerUin` 缺失或为 `0` 时经 profile
  `getUinByUid` 补齐；`resId` 查找经 `Daemon → AccountActor → MessageStore` 委托。
  响应 `{"messages":[{"type":"node","data":{"user_id",
  "nickname","content":[...]}}]}`。嵌套转发按 `rootMsgId` + 当前节点 `msgId` 递归展开
  （最多 3 层、总节点 ≤500、查询 ≤16 次、总预算 15 s），并在 `forward` 段中返回
  `id` 与 `content` 节点数组。缺失/过期/未知 `resId` 返回 `1440`；节点含媒体或不支持
  段由桥接返回 `422`，动作层显式 `1404`；宿主未声明该查询能力返回 `1404`；超时/断连
  返回 `1501`；任何失败都不返回部分结果或假成功。
- **权限与资源寿命边界**：`ForwardMessages` 属于固定 9.9.36-53644 pilot 后缀，
  `supported_capabilities()`（非 pilot）不包含；core capability broker 仅在当前活跃会话
  已声明该能力时派发查询，重连/断开清空 scope 与能力（`capability_query_lab` 新增回归）。
  转发查询不缓存、不重试；桥接把空 `msgList` 映射为 `rejected 404`（动作层 `1440`）。
  core 重启后能力重新宣告、既有卡片三路查询通过；QQ 重启后旧 8 张卡（群/私聊/嵌套）
  的 `get_msg` 与三路 `get_forward_msg` 结果不变（见后文 PID 10516 现场）。QQ 撤权/重登后
  的可读性、卡片有效期与长期时长仍未取证，不声称已闭合。
- **markdown 出站**：维持 `supports_markdown=false` 与动作层显式 `1404`（保留入站映射），
  不因本轮转发工作改变此前普通账号 `1501`/客户端不显示的现场结论。

### 离线验证（默认构建，target-harness）

- `caligo-model --lib` 32 passed（新增 `HostQuery::ForwardMessages` 身份/响应契约与
  `ForwardMessageRecord` 严格校验）；
- `caligo-core --lib` 103 passed（`node_segments_resolve_persisted_messages_in_order`
  覆盖自定义 text/face/json 与显式拒绝；新增 `get_forward_msg` 成功/嵌套/错误映射回归）；
- `caligo-core --test capability_query_lab` 通过（新增 ForwardMessages 能力宣告、重连清除与
  新 scope 查询回归）；
- `caligo-bridge --test wrapper_rich_send` 4 passed（纯已有同/跨会话直转、自定义
  text/face/json 自发转发、逐节点 `getMultiMsg` 校验、错位/缺接口 `unknown`）；
- `caligo-bridge --test wrapper_forward_query` 4 passed（Node vm 归一化 text/face/forward、
  空列表 404、未支持元素 422、坏形状 invalid_response、缺方法 unsupported）；
- `caligo-core --test onebot_query_lab`（10 passed，动作注册表 24 项）、
  `onebot_mcp_lab`（6 passed）与 `capability_query_lab`（18 passed）通过；
- 最终修复（`43b058b` / `4022dca` / `b0a433b`）后：默认全仓 `cargo test --workspace` PASS；
  research 全仓在 `RUST_TEST_THREADS=1` 下 PASS；并行运行 `./init.sh -Mode all` 在既有
  `native_adapter_contract` 出现测试间竞争/poison（单独运行 7/7 PASS，与转发改动无关）；
  `node scripts/check-snowcat-coverage.mjs` 刷新后校验 PASS，7 个 Node capability
  测试套件 67 pass / 2 skip（skip 为缺少固定参考源的可选检查）。

### 边界

- 2026-12-21 三代次现场最终在 PID `7728`（release11 / `4022dca`）通过；
  `get_forward_msg`、嵌套展开、自定义 text/face/json node、跨会话直转、混合/多来源克隆、
  逐节点 `getMultiMsg` 回执与 core 重启复验均有现场证据；随后 PID `10516`（release12 /
  `b0a433b`）验证 QQ 重启后 8 张旧卡仍可按三路查询、非时间序已有引用在派发前返回 `1400`。
  **issue #26 / #17 保持 open**：混合/多来源克隆发送者仍显示自身，任意自定义 `user_id`/昵称
  保持需 packet 级 multi-msg 上传/改写；非时间序已有引用不支持直转（显式 `1400`）；自定义
  node 媒体/markdown 与 markdown 出站维持 `1404`；QQ 撤权/重登后的可读性、卡片有效期与长期
  时长仍未取证。
- **未实现 packet 级 multi-msg 上传/改写**；未实现 custom node 媒体上传（继续 `1404`）。

### 2026-12-21 N6c 合并转发现场验证（三代次，最终通过）

#### 第一代次：PID `29060` / release9（`f3e5e56`，暴露回执比较缺陷）

- 一次准入 attach、`login_ok=true`（`1694717255`）、群 `1060875482`；3/3 文本 seeds、
  18/18 负例符合预期；全部 7 个非嵌套转发场景实际已发送并落库（journal 可见 forward
  段与卡片 `resId`；自定义 text+face/face-only/json、混合克隆、多来源克隆、跨会话直转均
  产出预期卡片摘要），但 HTTP 均返回 `1501`。
- core `ReceiptAudit` 原因为 `forward_node_mismatch`：bridge 把 `getMultiMsg` 内层节点
  `msgId` 与发送前源消息 ID 比较，而真实 QQ 内层节点由服务端重新分配 `msgId`。
  修复 `43b058b`：不再比较内层 `msgId`；按节点数/顺序/发送者身份（支持 `senderUin=0`
  的 `senderUid` 核对）与规范化元素比较；forward 卡片元素统一按 forward 语义比较；
  查询侧对缺失/为 `0` 的 `senderUin`/`peerUin` 经 profile `getUinByUid` 补齐。
- 证据目录（ignored）：`local-evidence/feat008-n6c-forward-field-20261221/`。

#### 第二代次：PID `9120` / release10（`43b058b`，暴露 resId 委托与嵌套顺序）

- seeds 3/3、负例 18/18；7 个非嵌套转发场景全部 `send ok/0`、`get_msg` 为 forward 段、
  `get_forward_msg` 按 `message_id` 与本地数字 `id` 均返回一致且有界节点
  （自定义 text/face/json、私聊自定义、跨会话 group→private/private→group、同群直转、
  混合 existing+custom、多来源 existing）；core 重启后按 `message_id` 查询恢复。
- 两个失败点：
  1. `get_forward_msg` 按 `resId` 返回 `1440`：生产 `Daemon`/`AccountActor` 未实现新增的
     `StoreReader::forward_reference_by_res_id`，落到默认 `None`。修复 `4022dca`：该 trait
     方法改为必选并在 `Daemon → AccountActor → MessageStore` 全链路委托，补充 store 单测。
  2. 嵌套样例输入 `[forward card, earlier text]` 被原生按时间排序为
     `[earlier text, forward card]`，逐节点回执如实返回
     `forward_element_mismatch_0_0_16_1_type`（1501，不假成功）。
- 证据目录（ignored）：`local-evidence/feat008-n6c-forward-field2-20261221/`。

#### 第三代次：PID `7728` / release11（`4022dca`，全部通过）

- 主根 PID `7728`（创建 `2026-12-21T12:26:46.2690278Z`，Stella / `1694717255`），
  preflight 精确 manifest/模块 hash、PE/backend 审计与唯一 Environment PASS；一次准入
  attach（bridge 映射 3.91s）、`login_ok=true`；群 `1060875482` 成员门
  `shut_up_timestamp=0`；构建 EXE `A8740553…6254`、bridge `DB4111C0…C1C3`。
- 3 条文本 seeds（群 G1/G2、私聊 P1）全部 `ok/0` 且 `get_msg` 匹配。
- **8/8 正例**（全部 `send ok/0`、`get_msg` 为 forward 段、`get_forward_msg` 三路查询
  `message_id` / 数字本地 `id` / `resId` 结果一致且节点校验通过）：
  - 群自定义 `text+face` + face-only + 独立 JSON 三节点（message_id 9，3 节点）；
  - 私聊自定义 `text+face`（message_id 11，1 节点）；
  - group→private 单来源已有消息直转（message_id 12，2 节点）；
  - 同群单来源直转（message_id 13，2 节点）；
  - 混合 existing+custom 克隆（message_id 16，2 节点）；
  - 多来源 existing 克隆（message_id 20，2 节点）；
  - private→group 单来源直转（message_id 21，1 节点）；
  - 按原生时间序的嵌套转发（message_id 22，2 节点；`forward` 节点内含原 2 节点嵌套内容）。
- **18/18 负例**零新增消息：自定义 node `image`/`markdown`/`at`/`reply`/`forward`/`record`
  显式 `1404`；自定义 `user_id` 非自身 `1404`；混合 text+json / 非对象 JSON / 空文本 /
  空昵称 / 未知字段 `1400`；`get_forward_msg` 文本消息/本地未知 ID/未知 resId `1440`，
  双 ID/零 `message_id`/空格式 `id` `1400`。
- 一次受控 core 重启：journal 前缀保持、bridge 仍映射、`get_login_info(no_cache=true)`
  恢复；重启后 `get_forward_msg` 三路查询结果与重启前一致（节点校验通过）。
- 正常控制停止：`control_exit=0`、daemon 退出、bridge 保留、QQ 响应；
  `receipt_unknown_audits` 为空；共 11 次 OneBot 发送请求（3 seeds + 8 转发；内部自发克隆节点计入授权消息上限），低于授权上限 20。
- 证据目录（ignored）：`local-evidence/feat008-n6c-forward-field3-20261221/`
  （`field-forward-summary.private.json`、`field/journal.jsonl`、`entry.private.jsonl` 等）。
  当时未验证边界：非时间序节点排序、混合/多来源克隆发送者身份、packet 级自定义 `user_id`/昵称、
  自定义 node 媒体/markdown、markdown 出站、QQ 重启/撤权后的 `resId`/卡片长期可读性；
  issue #26 / #17 保持 open；QQ 重启持久性与时间序校验见下节。

#### 第四代次（续验）：QQ 重启持久性 + 非时间序派发前拒绝（PID `10516` / release12 / `b0a433b`）

- 新 QQ 主根 PID `10516`（创建 `2026-12-21T12:32:40.4448497Z`，Stella/1694717255），
  release12 EXE `7DF156CA…C995`、bridge `E1841B07…1976`；将上一代次（PID 7728）的
  `journal.messages.jsonl` 原样复制到新 pack 的 message store 后启动 core，一次准入 attach，
  `login_ok=true`（`get_login_info(no_cache=true)` 通过），群 `1060875482` 成员门通过。
- **QQ 重启后旧卡持久性 8/8**：上一代次的 8 张卡（群/私聊、自定义、跨会话、混合、多来源、
  嵌套）本地 ID 保留；`get_msg` 均返回原 forward 段与原 `resId`；`get_forward_msg` 按
  `message_id`、本地数字 `id`、`resId` 三路结果与上一代次保存的节点结构逐项一致（含嵌套）。
- **非时间序派发前拒绝**：对群内已有引用 `[later_card id=13, earlier_seed id=1]` 调用
  `send_group_msg` 返回 `1400`「合并转发中已有消息节点必须按原生时间非降序；非时间序节点
  不支持直转」，message store 行数前后均为 41，零 native 派发。
- **时间序直转回归**：`[seed_g1 id=1, seed_g2 id=3]` 返回 `ok/0`、`message_id=23`；
  `get_msg` 为 forward 段，`get_forward_msg` 三路返回一致的 2 个文本节点。
- 正常停止 `control_exit=0`、bridge 保留、QQ 响应。证据目录（ignored）：
  `local-evidence/feat008-n6c-forward-resume-20261221/`
  （`field-forward-resume-summary.private.json`；runner 聚合条件存在变量遮蔽误报
  `chronological_forward_ok=false`，原始三条响应经 `recheck-resume.py` 复核并写入
  `field-forward-resume-recheck.json`：四项 criteria 全 true、`overall=pass`；未改动原始响应）。
- 结论：QQ 重启后的本地/远程可读性边界已获现场证据；服务器撤权/重登与长期时效、packet 级
  发送者改写、custom node 媒体/markdown、markdown 出站仍未闭合；issue #26 / #17 保持 open。
- 第二次 QQ 重启只读续验（PID `33604`，`2026-12-21T12:51:13.5875887Z`，同 release12）：复制
  PID 10516 message store（8 张旧卡 + card23）后，9/9 卡本地 ID 保留，`get_msg` 原 forward
  段与 `resId`，`get_forward_msg` 三路结果与旧节点结构逐项一致（含嵌套 card22）；零 Caligo
  发送；查询窗口内 1 条外部群入站消息（message_id 24，sender 3909493622）使消息文件 43→44，
  `recheck-resume2.py` 复核四项 criteria 全 true/`overall=pass`；正常停止 exit0、bridge 保留、
  QQ 响应。证据 ignored：`local-evidence/feat008-n6c-forward-resume2-20261221/`。
