# Caligo 文档索引

[中文主页](../README.md) · [English overview](../README.en.md) · [当前进度](../progress.md) · [功能与依赖](../feature_list.json)

## 首次使用

1. 按[发布包说明](../README.md#windows-快速开始)校验 ZIP 并启动管理服务。
2. 参照[管理页面](guides/management-ui.md)配置账号、接入 QQ 并核验登录。
3. 根据[协议指南](guides/onebot-app-entries.md)连接应用，按需查阅[查询动作](guides/onebot-queries.md)和[媒体工具](guides/media-tools.md)。

Linux Docker 部署按[Linux 有头登录 Docker 指南](guides/linux-login-docker.md)准备镜像、卷与回环端口。

## 查阅验收记录

| 要核实的问题 | 证据与适用范围 |
|---|---|
| 哪些原生问题仍未解决？ | [正式桥接的适用范围与停止边界](acceptance/2026-11-21-feat-005-scope.md)记录了持有者、最终释放和回调退出方面的缺口。 |
| 外部应用能否收发文本？ | [OneBot 文本验收](acceptance/2026-11-24-feat-006-text-mvp.md)第 6.2、7 节记录了 NoneBot2 私聊和群聊收发、消息回读、慢 POST 引起的延迟及结果未知的请求。 |
| 运行中断后能否恢复？ | [持续运行与发布验收](acceptance/2026-11-25-feat-007-n5-release.md)第 4.4、4.5、5 节记录了 24 小时运行、核心服务重启和 QQ 重启后的重新接入。账本连续，WS 客户端在重连期间少收 129 条事件。 |
| 哪些消息段经过验证？ | [消息段与媒体验收](acceptance/2026-11-29-feat-008-n6a-shape-probe.md)按日期记录提及、回复、图片、语音、视频、文件及合并转发。请区分收发方向、格式、回执、回读与客户端显示。 |
| Linux Docker 剩余桥接能力？ | [issue #43 媒体/富文本/SILK 移植与现场记录](acceptance/2027-01-01-issue43-linux-media-rich-port.md)记录 SILK 编解码器接入及固定构建真实登录态现场验收（含 @all/含媒体转发等边界）。 |
| 多账号隔离与共享动作层入口？ | [feat-010 N8 多账号与开发者入口验收](acceptance/2027-01-02-feat-010-n8-multi-account.md)汇总固定构建双真实 QQ 的 `caligo.exe manage` 现场（54/54 检查：双账号并发、凭据/账本隔离、停 A 后 B 继续、管理与 SDK/MCP 共享 24 项 registry）及离线合同与剩余边界。 |
| v0.6.0 发布了什么？ | [Caligo v0.6.0 发布验收](acceptance/2027-01-02-release-0.6.0.md)记录 Windows ZIP 资产校验、GitHub Release 与 GHCR 包名改为 `caligo-docker-package` 的标签/digest/匿名拉取与镜像冒烟。 |

以上结论限于记录中的构建与样本。早期记录中的待办项请对照后续章节和[当前进度](../progress.md)阅读。

## 目录说明

`guides/` 是维护中的规范，`plans/` 是有日期的目标合同，`execution/` 是执行证据，
`acceptance/` 是特定阶段验收，`research/` 是固定环境的研究记录。
历史正文保留原路径；旧状态与行号不能直接代替当前 HEAD 的事实。

## 常用入口

| 任务 | 文档 |
|---|---|
| Agent 开始/收尾 | [AGENTS](../AGENTS.md)、[handoff](../session-handoff.md) |
| 模块边界与调用链 | [架构](guides/architecture.md) |
| 构建与测试 | [开发验证](guides/development.md) |
| OneBot 查询与消息/媒体动作 | [查询动作](guides/onebot-queries.md) |
| OneBot/SSE/MCP 应用接入 | [协议入口](guides/onebot-app-entries.md) |
| 多账号与管理页面 | [账号管理](guides/account-management.md)、[管理 UI](guides/management-ui.md) |
| Linux 有头登录 Docker（P2/P3） | [镜像/卷/端口/安全与准入](guides/linux-login-docker.md)、[issue #42 验收](acceptance/2027-01-01-issue42-linux-login-docker.md)、[issue #43 P3 验收](acceptance/2027-01-01-issue43-linux-p3-bridge.md)、[issue #43 媒体/SILK 现场](acceptance/2027-01-01-issue43-linux-media-rich-port.md) |
| 外部媒体工具 | [媒体工具](guides/media-tools.md) |
| FFI、适配、现场准入 | [原生研究](guides/native-research.md) |
| 新规则、状态、文档维护 | [文档规范](guides/documentation.md) |
| 工作块依赖与完成门 | [feature_list](../feature_list.json) |

## 计划与执行（按阶段选择）

- SnowCat 研究成果整合：[先接线、后统一验收计划](plans/2026-11-13-gitnexus-plan-snowcat-capability-integration.md)；[首批执行记录](execution/2026-11-13-snowcat-capability-integration.md)；[后续接线与验收](execution/2026-11-13-snowcat-capability-integration-continued.md)；[固定参考能力清单](contracts/snowcat-capability-inventory.json)；[Caligo 逐项映射](contracts/caligo-snowcat-capability-map.json)。
- N4 历史路线：[2026-10-11 响应恢复计划](plans/2026-10-11-gitnexus-plan-caligo-n4-response-recovery.md)、[执行记录](execution/2026-10-11-n4-response-recovery.md)、[序号决策](decisions/2026-10-11-wire-sequence-authority.md)。当时的停止条件按原路线保留，正式桥接范围见上方验收记录。
- 当前 N0–N8 目标：[2026-10-09 能力对齐计划](plans/2026-10-09-gitnexus-plan-caligo-snowluma-capability-parity.md)，
  [N 阶段执行台账](execution/2026-10-09-snowluma-parity/ledger.md)；台账已经续写至 10 月 11 日。
- P0–P9 原生合同：[2026-10-08 合同恢复计划](plans/2026-10-08-gitnexus-plan-caligo-native-contract-recovery.md)，
  [P 阶段台账](execution/2026-10-08-native-contract-recovery/ledger.md)。
- K4 常驻恢复：[2026-10-07 恢复计划](plans/2026-10-07-gitnexus-plan-caligo-k4-runtime-recovery.md)。
- K0–K6 初始目标：[2026-10-06 内核计划](plans/2026-10-06-gitnexus-plan-caligo-native-qq-kernel.md)。

## 环境、来源与恢复

- 固定环境：[environment.json](research/environment.json)；本机运行健康需当次核实。
- 正式入口按[进程与模块核验要求](guides/management-ui.md#接入-qq-与核验)检查 QQ 9.9.36-53644。
- 9.9.33-52230 历史适配：[manifest](contracts/version-adapter-manifest.json)、[capability profile](contracts/qq-9.9.33-52230.capability-profile.json)。
  profile 的旧 gate 与最新台账有不同时间边界；不通过文档整理自动提升门。
- 采用/参照来源：[source-register](research/source-register.md)。
- 测试身份与唯一正文：[test-scope](research/test-scope.md)。
- 事故收尾与恢复：[recovery-notes](research/recovery-notes.md)、[K4 incident-register](research/k4-incident-register.md)。
- 身份失效：[identity-invalidation-observations](research/identity-invalidation-observations.md)。
- 当前换号/重连边界：[登录会话撤权验收合同](acceptance/2026-11-14-session-revocation.md)。
- 原生登录 observer 与 issue #40：[监听、二维码与管理页](acceptance/2026-12-26-issue40-native-login-observer.md)；2026-12-26 现场已验证监听、显式刷新、二维码过期/刷新、手机取消失败 `(1,5)`、`abortPolling` 失败 `(7,4)`、`connect()` 触发 `onLoginConnected`、扫码确认、自动 `LoginInfo` 核验与停止移除；`onLoginFailed`/`onLoginDisConnected`/`onLoginConnecting` 仍未在固定 9.9.36-53644 现场独立触发，2027-01-01 预登录控制补证与 `onLoginState` 保守映射见验收记录。
- Linux 有头登录探针与 issue #41：[固定 3.2.36-55723、loader/agent 与现场结果](acceptance/2027-01-01-issue41-linux-headed-login-probe.md)；2027-01-01 现场验证 Xvfb/DBus 有头启动、`process._linkedBinding('QQNT').NodeIKernelLoginService` 获取与 Proxy 监听、真实二维码登录（uin/uid 匹配）、真实过期 `(1,3)` 与刷新、同数据卷新容器登录列表保留但快速登录标志 false/设备 GUID 摘要变化；断开处理明确未知。
- Linux 精确版本准入（issue #43 P3 起步）：[固定 3.2.36-55723 清单、agent 准入门与只读进程/模块核对](acceptance/2027-01-01-issue43-linux-manifest-admission.md)。
- Linux P3 桥接平台（issue #43 续）：[Unix core IPC/OneBot/恢复矩阵与最终镜像真实登录现场](acceptance/2027-01-01-issue43-linux-p3-bridge.md)、[媒体/SILK 移植与现场记录](acceptance/2027-01-01-issue43-linux-media-rich-port.md)；固定构建文本/查询及富文本、四格式图片、SILK/WAV/OGG 语音、文件、视频与合并转发展开现场通过；非管理员 @all 原生 121、含媒体转发 1404、markdown 关闭、128 KiB 下载上限与长期运行/掉线换号/apt 快照边界保持显式。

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
