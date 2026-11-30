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
