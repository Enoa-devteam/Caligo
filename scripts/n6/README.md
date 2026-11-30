# N6a @/reply 只读形状取证

用途：issue #17 的 `@/reply 目标正确、真实渲染且回执关联` 目前没有正向样本。
现有 D8 对非零 `atType` 与任何 `replyElement` 整条拒绝；入站 `@` 消息会连同正文
一起丢失。继续实现前必须先取得真实 wrapper 元素形状，避免猜测 native 字段。

本包只做**只读取证**：

- Caligo 发送 0 条消息；
- 操作者向 bot 发送一条 `@` 消息和一条回复（引用 bot 已发消息）；
- D8 只记录固定标签：元素类型、`atType`、`replyElement` 已知字段的
  `typeof`/数字形态、计数；不记录正文、UID、消息 ID、路径；
- 停止后 bridge 保留，不热卸载、不重连。

## 前置

- Windows x64，固定 QQ 9.9.36-53644；
- 新鲜 QQ 主根（本次 attach 前未映射 Caligo bridge），已登录并打开过聊天窗口；
- 已构建带 `receive_segment_shape` 诊断的 release：
  `caligo.exe` 与 `caligo_bridge.dll` 位于 `target-harness/x86_64-pc-windows-msvc/release/`；
- 本机 `local-evidence/` 下的 N4 manifest/audit/envscan 前置文件仍在。

## 步骤

1. 用户指定 QQ 主根的 PID 与创建时间（UTC ISO，带 7 位小数，例如
   `2026-11-29T01:02:03.4567890Z`）。不接受“最后启动的实例”推断。

2. 准入：

   ```powershell
   .\scripts\n6\preflight.ps1 -Pack local-evidence/feat008-n6a-shape-<date> -TargetPid <pid> -ExpectedCreated <utc> -Account <uin>
   ```

   通过后会写 `state.private.json`、`probe-plan.json` 与
   `authorization.template.json`。准入会核对固定 manifest/模块哈希、PE/backend
   审计、唯一 Environment、无已映射 bridge。

3. 审阅后授权：复制 `authorization.template.json` 为
   `authorization.private.json`，将 `authorized` 改为 `true`。授权范围必须是
   “一次 attach、Caligo 零发送、操作者两条消息、只收集有界形状、停止后保留 bridge”。

4. 运行探针（默认 6 分钟窗口）：

   ```powershell
   .\scripts\n6\run.ps1 -Pack local-evidence/feat008-n6a-shape-<date>
   ```

   看到脚本提示 READY 后，用另一个测试账号向 bot：
   - 在群里或私聊发送一条 `@bot` 消息；
   - 回复一条 bot 之前发出的消息。

   探针不会自动确认消息到达；若窗口内没有观察到形状，结果记为
   `not_observed`，不得当作能力失败或成功。

5. 结果：

   - `probe-summary.json`：`at_seen`、`reply_seen`、`shapes`、`result`；
   - `entry.private.jsonl`：bridge 阶段报告，含 `receive_segment_shape` 行；
   - `soak-summary.json`：daemon 启停、探针与 bridge 保留边界。

   `result=captured_at_and_reply` 只证明形状已采集，**不**提升 feat-008 状态；
   `@/reply` 的实现、真实渲染与回执关联仍需后续单独验收。

## 失败语义

- 授权缺失/不匹配：`run.ps1` 在启动 daemon 前拒绝；
- 已映射 bridge 或模块/哈希不符：`preflight.ps1`/`attach.ps1` 拒绝，不重试；
- `get_login_info` 返回 1502：attach 可能成功，但登记账号/登录态未确认；
  `probe-summary.json` 会给出 `login_confirmed=false` 与 `attribution=unverified`，
  窗口内形状只能算真实观察，不能算操作者受控消息的证据；
- 窗口内没有 `@`/回复：`not_observed`，保留原始报告，不重发、不延长；
- 停止不卸载 bridge；同一 QQ 代次不得再次 attach。

## 入站 @/reply 保留验证

新代码接受 at/reply 后，除形状外还要确认 MessageStore 中确实出现 OneBot 段。
使用同一个 pack 跑完窗口后：

```powershell
python .\scripts\n6\summarize-inbound.py --pack local-evidence/feat008-n6a-shape-<date>
```

`inbound-summary.json` 只报告 `at_messages`/`reply_messages`/`segment_types` 和
本地 `message_ids`；`result=captured_at_and_reply` 只证明入站持久化，不证明事件
JSON、`get_msg` 传输或真实客户端显示。

如果 `target-harness` 的 release DLL 被旧 QQ 代次锁定，可把新 release 构建到
其他目录并用 `preflight.ps1 -TargetDir <dir>` 固定；`run.ps1` 从 state 读取该路径。
注意：本机沙箱新建的顶层目录（如 `target-n6`）可能带 AppContainer/deny ACL，
从其中启动的 `caligo.exe` 会写 journal/`OpenProcess` 失败；优先使用
`target-harness/<subdir>`，不要用顶层新目录。
