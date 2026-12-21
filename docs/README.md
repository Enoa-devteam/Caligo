# Caligo 文档索引

先读 [当前进度](../progress.md)，再按本次任务进入专题；本索引不承载实验指令。
`guides/` 是维护中的规范，`plans/` 是有日期的目标合同，`execution/` 是执行证据，
`acceptance/` 是特定阶段验收，`research/` 是固定环境的研究记录。
历史正文保留原路径；旧状态与行号不能直接代替当前 HEAD 的事实。

## 常用入口

| 任务 | 文档 |
|---|---|
| Agent 开始/收尾 | [AGENTS](../AGENTS.md)、[handoff](../session-handoff.md) |
| 模块边界与调用链 | [架构](guides/architecture.md) |
| 构建与测试 | [开发验证](guides/development.md) |
| OneBot 群/好友查询动作 | [查询动作](guides/onebot-queries.md) |
| OneBot/SSE/MCP 应用接入 | [协议入口](guides/onebot-app-entries.md) |
| 多账号与管理页面 | [账号管理](guides/account-management.md)、[管理 UI](guides/management-ui.md) |
| 外部媒体工具 | [媒体工具](guides/media-tools.md) |
| FFI、适配、现场准入 | [原生研究](guides/native-research.md) |
| 新规则、状态、文档维护 | [文档规范](guides/documentation.md) |
| 工作块依赖与完成门 | [feature_list](../feature_list.json) |

## 计划与执行（按阶段选择）

- SnowCat 研究成果整合：[先接线、后统一验收计划](plans/2026-11-13-gitnexus-plan-snowcat-capability-integration.md)；[首批执行记录](execution/2026-11-13-snowcat-capability-integration.md)；[后续接线与验收](execution/2026-11-13-snowcat-capability-integration-continued.md)；[固定参考能力清单](contracts/snowcat-capability-inventory.json)；[Caligo 逐项映射](contracts/caligo-snowcat-capability-map.json)。
- N4 当前解阻入口：[2026-10-11 响应恢复计划](plans/2026-10-11-gitnexus-plan-caligo-n4-response-recovery.md)；先离线修请求关联与结果语义，现场仍硬停。
- N4 执行现状：[响应恢复执行记录](execution/2026-10-11-n4-response-recovery.md)；序号 authority 决策见 [ADR](decisions/2026-10-11-wire-sequence-authority.md)。R1 离线合同通过，R5/R6 OneBot transports 有离线接线与协议合同；R2 native 寿命、R3 强身份、R4 现场和 R6 真实应用完成门仍开放。

- 当前 N0–N8 目标：[2026-10-09 能力对齐计划](plans/2026-10-09-gitnexus-plan-caligo-snowluma-capability-parity.md)，
  [N 阶段执行台账](execution/2026-10-09-snowluma-parity/ledger.md)；台账已经续写至 10 月 11 日。
- P0–P9 原生合同：[2026-10-08 合同恢复计划](plans/2026-10-08-gitnexus-plan-caligo-native-contract-recovery.md)，
  [P 阶段台账](execution/2026-10-08-native-contract-recovery/ledger.md)。
- K4 常驻恢复：[2026-10-07 恢复计划](plans/2026-10-07-gitnexus-plan-caligo-k4-runtime-recovery.md)。
- K0–K6 初始目标：[2026-10-06 内核计划](plans/2026-10-06-gitnexus-plan-caligo-native-qq-kernel.md)。

## 环境、来源与恢复

- 固定环境：[environment.json](research/environment.json)；本机运行健康需当次核实。
- 固定适配：[manifest](contracts/version-adapter-manifest.json)、[capability profile](contracts/qq-9.9.33-52230.capability-profile.json)。
  profile 的旧 gate 与最新台账有不同时间边界；不通过文档整理自动提升门。
- 采用/参照来源：[source-register](research/source-register.md)。
- 测试身份与唯一正文：[test-scope](research/test-scope.md)。
- 事故收尾与恢复：[recovery-notes](research/recovery-notes.md)、[K4 incident-register](research/k4-incident-register.md)。
- 身份失效：[identity-invalidation-observations](research/identity-invalidation-observations.md)。
- 当前换号/重连边界：[登录会话撤权验收合同](acceptance/2026-11-14-session-revocation.md)。

## 入口、线程与寿命研究

- ABI 起点：[native-entry-contract](research/native-entry-contract.md)。
- 加载路线：[loading-route-decision](research/loading-route-decision.md)、[probe-build-record](research/probe-build-record.md)。
- K4 冻结与恢复：[execution-scope](research/k4-execution-scope.md)、[native-route-decision](research/k4-native-route-decision.md)。
- 宿主启动：[bootstrap-contract](research/k4-bootstrap-contract.md)、[js-context-acquisition](research/js-context-acquisition.md)。
- 线程与异步持有：[thread-contract](research/qq-native-thread-contract.md)、[lifetime-contract](research/qq-native-lifetime-contract.md)。
- 生产 JS 链路的持有者/释放/drain：[holder-release-drain](research/2026-11-21-native-holder-release-drain.md)。
- R2/R3 持续通知面：[login-network-surface](research/2026-11-21-login-network-notification-surface.md)。
- 固定 build 重建：[QQ 合同/版本适配研究](research/2026-10-08-qq-native-contract-and-version-adaptation.md)，
  [SnowLuma 工作流重建](research/2026-10-08-snowluma-native-workflow-reconstruction.md)。
- K3-E 通用 exec 判负与现场材料索引：[K3-E 实验归档](research/k3-e-exec-retrospective.md)。
- 阶段历史报告：[k4-stage-report-01](research/k4-stage-report-01.md)。

## 收发与响应研究

- 9.9.33 本地链路研究：[2026-11-11 收发验证](research/2026-11-11-9.9.33-local-verification.md)。研究报告含明确标注的伪身份字段，不构成生产实现或现场验收。
- 52230 native sendPacket hook（issue #23）：[常量反推、隔离宿主与登录现场验证](research/2026-12-21-qq52230-napi2native-hook.md)；补齐 `QQ_STRING_FILL`/SSO 返回点，在已登录隔离 52230 现场验证 `initHook`/`stopHook` 并取得 0x11C5/0x11E9 可解析 NTV2 响应（显式 338 B `uKey`、零消息发送）。
- 接收：[receive-design](research/qq-native-receive-design.md)。
- 发送实验合同：[send-probe-design](research/qq-native-send-probe-design.md)。
- feat-004 后续观测判定：[回调线程与停止观测合同](acceptance/2026-11-15-feat-004-observation.md)。
- feat-005 当前范围：[正式/历史路线判定与剩余证据](acceptance/2026-11-21-feat-005-scope.md)；历史原生 MSF/G3 路线为研究资产，不作正式链路完成门。
- feat-006 文本 MVP：[阻塞点判定、传输协议与慢连接证据](acceptance/2026-11-24-feat-006-text-mvp.md)；真实外部应用与现场慢连接仍待验收。
- feat-007 N5 发布门：[启动包、未知版本与持续运行证据](acceptance/2026-11-25-feat-007-n5-release.md)；24h 与 QQ 重启矩阵仍待闭合。
- feat-008 N6a @/reply：[形状取证、入站保留、出站回执与矩阵](acceptance/2026-11-29-feat-008-n6a-shape-probe.md)；自发/他发、群/私聊、重启后 reply、普通成员 @、admin 群 @all 与显式拒绝均有现场证据；N6b 图片上传/删除/发送引用、消息图片 `get_image`、native 媒体 ID 与不可用显式失败已有私聊/群现场记录，本地上传 id 的 `get_image` 读取为离线补齐；本地 TTL 仅保证本地上传资源、不声称 native 已删除；N6c face/json(card)/markdown 已按 QQNT 静态元素形状接入入站/出站与精确回执（markdown 出站按现场失败保持 1404）；合并转发按 wrapper `multiForwardMsgWithComment` 转发同会话已持久化消息，`forward` 段与回执已接入；视频出站经 `upload_video` 探测/缩略图/有界资源与 wrapper 原生视频元素发送，私聊/群聊各 5 例现场 `get_msg` 匹配且含原生 `file_id`，重启后旧资源引用 1404 不重发，目视渲染待操作者确认；文件出站已按固定参考 wrapper `fileElement` 路线实现 `upload_file`/有界资源/D8 精确回读/`get_msg`，现场私聊 5/5 + 群聊 5/5、负例 11/11、重启旧资源 1404 不重发与 `get_msg` hash/native file_id 回读通过（QQ 目视/手工另存为待确认）；#23 手工 0x11E9/sendPacket hook 未实现；2026-12-21 合并转发现场验收通过（release11/`4022dca`，PID 7728）：`get_forward_msg` 三路查询（`message_id`/本地 `id`/`resId`）与嵌套展开、逐节点 `getMultiMsg` 回执、自定义 node text/face/json、跨会话直转、混合/多来源克隆、core 重启复验、18 负例与停止均通过；2026-12-21 续验（PID 10516 / release12 / `b0a433b`）：QQ 重启后上一代次 8/8 旧卡按 `message_id`/本地 `id`/`resId` 三路查询与节点结构一致（含嵌套）；非时间序已有引用在派发前显式 `1400` 且零新增，时间序直转 `message_id=23` 三路展开一致；第二次 QQ 重启（PID 33604）后 9/9 旧卡（含 card23）三路查询仍逐项一致，零 Caligo 发送（仅 1 条外部群入站消息，recheck-resume2 pass）；边界为混合/多来源克隆发送者仍自身、packet 级任意 `user_id`/昵称未实现、非时间序不支持任意序、custom 媒体/markdown 与 markdown 出站保持 `1404`、QQ 撤权/重登与长期时效未取证，issue #26/#17 保持 open。
- 响应消费者历史起点：[response-consumer-scope](research/response-consumer-scope.md)。
  “实现未开始”等旧结论以 N 台账后续接线记录补充；scope 原文保留。
- 详细样本与负结果：从 P/N 执行台账进入对应 `evidence/`，按样本定位，
  不把整个证据目录作为常驻上下文。真实本机数据另保存在被忽略的 `local-evidence/`。

## 历史验收（逐项读取范围）

| 阶段/问题 | 记录 |
|---|---|
| K3 接收 | [k3-d-receive](acceptance/k3-d-receive.md) |
| K3 发送首样本/参数合同 | [k3-send-001](acceptance/k3-send-001.md)、[k3-f-param-send](acceptance/k3-f-param-send.md) |
| K4 现场准入 | [k4-field-entry](acceptance/k4-field-entry.md) |
| K4 首次 attach | [k4-d7-first-attach](acceptance/k4-d7-first-attach.md) |
| K4 daemon 连通 | [k4-d7b-daemon-link](acceptance/k4-d7b-daemon-link.md) |
| K4 接收/发送接线 | [k4-d8-receive](acceptance/k4-d8-receive.md)、[k4-d9-send-wiring](acceptance/k4-d9-send-wiring.md) |

记录中的 PASS 只针对其日期、构建、路径与样本；生产完成门仍由当前工作块的完整证据决定。


## QQNT 静态研究私有归档

3,179 份 QQNT 静态研究阶段报告与按报告引用筛选的原始静态证据子集，已从 Caligo 工作树隔离并存入[私有归档仓库](https://github.com/Eternal-Wanderer-Vegetable/Caligo_research)。浏览[报告索引](https://github.com/Eternal-Wanderer-Vegetable/Caligo_research/blob/main/INDEX.md)、[Phase4173 静态范围核对](https://github.com/Eternal-Wanderer-Vegetable/Caligo_research/blob/main/docs/research/2026-11-06-qqnt-static-scope-reconciliation-phase4173.md)、[Phase4172 numeric resource-key 全 ASAR 核查](https://github.com/Eternal-Wanderer-Vegetable/Caligo_research/blob/main/docs/research/2026-11-06-qqnt-group-uid-numeric-resource-all-asar-census-phase4172.md)、[Phase4171 ASAR 服务绑定核查](https://github.com/Eternal-Wanderer-Vegetable/Caligo_research/blob/main/docs/research/2026-11-06-qqnt-group-uid-asar-service-binding-census-phase4171.md)、[报告 SHA-256 清单](https://github.com/Eternal-Wanderer-Vegetable/Caligo_research/blob/main/ARCHIVE-MANIFEST.tsv)、[原始证据说明](https://github.com/Eternal-Wanderer-Vegetable/Caligo_research/blob/main/RAW-EVIDENCE.md)和[原始证据 SHA-256 清单](https://github.com/Eternal-Wanderer-Vegetable/Caligo_research/blob/main/RAW-EVIDENCE-MANIFEST.tsv)。归档含 3,550 个筛选后的原始静态证据文件，共 436,807,690 字节；不包含 QQ 安装包、PE/NODE/ASAR 原件、Ghidra 数据库或运行时账号/聊天数据。当前私有归档提交：`69c66bc6d0104dc26f3576f4acd60e403ffbafbc`。
