# feat-008 N6a @/reply 只读形状取证

日期：2026-11-29
状态：准备完成，现场未执行；`feat-008` 保持 `in-progress`，产品 NOT READY。
问题：issue #17。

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

## 验收边界

- 本轮的 `result=captured_at_and_reply` 只证明“形状已采集”，不证明 `@`/reply
  目标、渲染或回执关联，不提升 `feat-008`。
- 现场材料（PID、真实身份、聊天原文、报告）只留本机 `local-evidence/`，不入库。
- 未执行任何 QQ attach 或消息发送；本节所有结论均为离线实现与合同测试。

## 下一步

1. 用户指定新鲜 QQ 主根，执行 `scripts/n6/preflight.ps1`，审阅并授权。
2. 运行 `scripts/n6/run.ps1`，采集一条 `@` 与一条 reply 的真实形状。
3. 按采集结果实现入站段渲染与出站 `@`/reply 发送；分别补 scoped 能力、IPC、
   JS 发送元素、回执匹配与离线回归。
4. 现场验证目标、真实渲染、回执关联后再讨论 issue #17 第 1 条；
   媒体上传/寿命与其它媒体仍按各自能力独立验收。
