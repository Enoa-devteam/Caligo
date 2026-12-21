# QQ 9.9.33-52230 napi2native hook 常量与隔离宿主验证（research-only）

日期：2026-12-21。范围：issue #23（`[N6c] 恢复 52230 native sendPacket hook 以支持 NTV2 上传`）。
本文记录静态反推、隔离宿主 lab 与 2026-12-21 的已登录 52230 受控现场验证；**不把 52230
偏移或 hook 注入 Caligo 产品**。原始证据在本机 ignored
`local-evidence/feat008-n6-hook-52230-20261221/`（`manifest.json` 记录各文件 SHA-256）。

## 1. 固定输入与版本矛盾

- 52230 wrapper：`local-evidence/qqnt-core-map-20261016/acquired/extracted/Files/versions/9.9.33-52230/resources/app/wrapper.node`，
  SHA-256 `63112ab9161e127f5f7e17998a7196e143808923fb54cbbf7b4e21426187a5f0`（115,118,632 字节），
  与仓库 manifest/profile 的 52230 摘要一致；QQNT.dll `f6f35b85…0e59`、launcher `abbed71f…388a`。
- 参考 53644 wrapper：`D:/Program Files/Tencent/QQNT/versions/9.9.36-53644/resources/app/wrapper.node`，
  SHA-256 `0d8b94448f4dafe7337b88d6a568b004224c37fcbe2bd1142c1af7624fbd534c`。
- **事实矛盾**：issue #23 文本称“本机实际运行 9.9.33-52230”，但本机正在运行的两个 QQ 主根
  （PID `3212`、`28764`，均加载 `wrapper.node`）实际加载 `versions/9.9.36-53644`；2026-12-05 的
  OIDB/NTV2 现场包 `state.private.json`/`manifest.private.log` 也记录 `local-pilot-2026-11-07-qq-9.9.36-53644`
  与 wrapper `0D8B9444…D534C`。参考 addon 的 53644 常量本就适用当时实际宿主；当时 `145`
  的直接原因是未安装 native hook，而不是 52230/53644 不匹配。文件/视频出站随后已由 #24/#25
  的 wrapper 原生路径完成并现场通过，不再依赖本 hook。

## 2. 52230 静态反推结果

目标绑定 wrapper SHA-256 `63112ab9…a5f0`；RVA 均相对 preferred image base `0x180000000`。
函数边界取自 PE 异常表 `.pdata`，入口前缀与 53644 参考函数逐字节比对。

| 符号 | 52230 RVA（函数范围） | 53644 参考 RVA（范围） | 校验 |
|---|---|---|---|
| `QQ_NAPI_SEND` | `0xBF2B5F`（`0xBF2B5F..0xBF2C3A`） | `0xC3EE2F`（`0xC3EE2F..0xC3EF0A`） | 前 15 字节前缀相同 |
| `QQ_NAPI_RECV` | `0x23BB4DD`（`0x23BB4DD..0x23BB6B5`） | `0x24A6355`（`0x24A6355..0x24A652D`） | 前 16 字节前缀相同 |
| `QQ_STRING_FILL` | `0x75C4E0`（`0x75C4E0..0x75C553`） | `0x77DE00`（`0x77DE00..0x77DE73`） | 前 16 字节前缀相同；函数长度 `0x73` 相同；libc++ `string(size, char)` 结构一致 |
| `sso_buffer_return` | `0xFB48A9`（函数 `0xFB47D4..0xFB49D8`） | `0x1012501`（函数 `0x101242C..0x1012630`） | 位于 `sendSsoCmdReqByContend` N-API callback 内 |

关键证据：

- `0xFB47D4..0xFB49D8` 是 `NodeIKernelMsgService::sendSsoCmdReqByContend` 的 N-API callback
  （`wrapper-msg-method-table.json` index 234，`callback_function_range` 同值；`0xFB4857` 处
  LEA 引用方法名串 `0x47D061E = "sendSsoCmdReqByContend"`；`cmp qword ptr [rbp], 2` 对应
  `argc == 2` 断言）。
- 该 callback 连续调用两次 `QQ_NAPI_SEND`（`0xBF2B5F`）转换两个参数：
  `0xFB4894`（返回地址 `0xFB4899`，第一参 cmd）与 `0xFB48A4`（返回地址 `0xFB48A9`，第二参 payload）。
  hook 只拦截第二参返回点 `0xFB48A9`，与 53644 的 `0x1012501` 语义对应。
- `QQ_STRING_FILL`（`0x75C4E0`）反汇编与 53644 `0x77DE00` 同构：短串（`len < 23`）写
  `len*2` 与内联缓冲，长串分配 `(len|15)+1` 并写 libc++ 长串头；`convert_send` 用它构造
  存放原始 Buffer 字节的 native string。
- 重建 addon 的 `qq_wrapper()` 校验 wrapper SHA-256 为 `63112ab9…a5f0`；`qq_target()` 同时
  校验 PE 异常表起止、可执行页与入口前缀，任一不符即 `ERR_UNSUPPORTED`。

静态复核脚本：`local-evidence/feat008-n6-hook-52230-20261221/build/verify-static.py`，
输出 `static-52230-hook-verification.json`。

## 3. 隔离 52230 宿主 hook 验证（lab，非登录现场）

在 ignored 证据目录内构建了 52230 专用 `napi2native` 副本（只改 `qq52230.h` 常量/摘要、
`addon.c` 的函数终点与 `sso_buffer_return`/信息串；不改产品）：

- 构建产物 `build/napi2native.win32.x64.node` SHA-256 `16bfbe6b2ad176c0811467056ec8f6fb6decb2d9fd730dc6f9c6d39a06f91c2b`。
- 宿主为从本机 52230 安装包解压副本复制的隔离 `QQ.exe` + `versions/9.9.33-52230`（空 profile、
  无账号数据/凭据、无聊天读取）；通过已验证的 BootHook/harness 启动全新隔离 QQ 主进程。
- 判定条件与结果：入口 hash 核对 launcher `abbed71f…`、QQNT `f6f35b85…`、wrapper `63112ab9…`；
  wrapper 已映射后加载 addon。
  - 53644 RVA 对 `initHook('C3EE2F','24A6355')` 在 52230 返回 `ERR_UNSUPPORTED`（未安装）；
  - `initHook('BF2B5F','23BB4DD') === true`；
  - `hookStats()` 初始与最终均为 `{send:0, recv:0}`；
  - hook 安装后 wrapper session/login getter 仍可调用（session 存在、loginService 存在、`msfStatus=3`）；
  - `stopHook() === true` 且二次调用为 `false`；进程在窗口结束时仍为 `STILL_ACTIVE (0x103)`，
    随后由 Job 控制停止（`HOST_EXIT 0xE001`），无崩溃；现有 QQ PID 未受影响。
- 运行日志：`output/result.json`、`output/stages.jsonl`、`run/host.log`、`run/entry.jsonl`。

**边界**：这是隔离空 profile 的真实 52230 宿主 lab 证据，不是已登录用户现场；没有发送任何
OneBot/Caligo 消息，也没有完成 NTV2 服务器请求。

## 3b. 已登录 52230 受控现场：0x11C5/0x11E9 可解析 NTV2 响应（2026-12-21）

用户手动在隔离 52230 登录窗口扫码（账号 `1694717255`），探针只在登录确认后安装 hook，
登录期间未安装任何 hook、未打开聊天、未发送 OneBot/Caligo 消息：

- 入口/wrapper hash 核对通过（`abbED71F…` / `F6F35B85…` / `63112AB9…`）；活动会话键 `nt_2`，
  `session.getMsgService().sendSsoCmdReqByContend` 可用；`session.getSessionId()` 非纯数字
  因此以 `getMsgService()` 服务表面而非数值 session id 判断登录态；`msfStatus=1`。
- `initHook('BF2B5F','23BB4DD') === true`；53644 RVA 对 `initHook('C3EE2F','24A6355')`
  仍以 `ERR_UNSUPPORTED` 拒绝；`hookStats` `{send:0,recv:0}` → 调用后 `{send:1,recv:1}`；
  `stopHook()` `true`、幂等 `false`；宿主 `HOST_EXIT=0`，无崩溃。
- 单次 `sendSsoCmdReqByContend('OidbSvcTrpcTcp.0x11C5_100', <270 B OIDB包>)`
  （0x11C5 子命令 100，NTV2 body 260 B；按固定参考 schema 构造，目标取当前账号自身 `authData.uid`）
  369 ms 后返回 `{result:0, errMsg:"success"}`，`rspbuffer` 2101 B：
  - OIDB：`command=0x11C5`、`subCommand=100`、`errorCode=0`、`body=1356 B`；
  - NTV2 `respHead`：`retCode` 线上省略（proto 默认 `0`）、`message="success"`；
  - NTV2 `upload`：`uKeyTtlSecond=255600`、IPv4×4、IPv6×4、`msgInfo` / `compatQMsg` / 域名存在；
    `uKey` 省略，与请求 `tryFastUploadCompleted=true` 命中 fast-upload 一致；
  - 另有 TRPC 响应元数据字段 11×5（`trpc-sso`、`client_conn_seq`、`sso_clientid` 等）。
- 完整响应字节保存在 `field/output/response_0x11C5.bin`，增强解析结果见
  `field/output/response_0x11C5.parsed.json`；运行结果与阶段见 `field/output/result.json`、
  `field/output/stages.jsonl`、`field/host.log`。
- **副作用记录**：扫码使用了已在运行的主账号 `1694717255`，QQ 登录把原 53644 主根 PID `28764`
  挤下线；另一主根 PID `3212`（账号 `3089665724`）未受影响。没有修改产品、现有 bridge 或用户
  数据目录，且登录是在全新隔离 profile 内完成。

第二次手动扫码（同一隔离 profile、活动会话仍为 `nt_2`）完成了唯一内容 0x11C5 与 0x11E9
两次受控请求（证据在 `field/output-more/`）：

- 0x11C5（唯一 79 B PNG，MD5 `4cd70161…3044`，OIDB 269 B / NTV2 259 B）：`{result:0,
  errMsg:"success"}`，`rspbuffer` 2682 B；OIDB `errorCode=0`、`body=1861 B`；NTV2
  `retCode=0`（线上省略）/`message="success"`；`uKey` 338 B 存在（SHA-256 前缀
  `1f7c216672c7831e`）、TTL `255600`、IPv4×4、IPv6×4、`msgInfo`/`compatQMsg`/域名存在。
- 0x11E9（48 B 合成 MP4 + 632 B 1×1 JPEG 缩略图，OIDB 364 B / NTV2 354 B）：`{result:0,
  errMsg:"success"}`，`rspbuffer` 2968 B；OIDB `errorCode=0`、`body=2147 B`；NTV2
  `retCode=0`（线上省略）/`message="success"`；`uKey` 338 B 存在（SHA-256 前缀
  `f4bbbc49b6f8ca3c`）、TTL `255600`、IPv4×4、IPv6×4、`msgInfo`/`compatQMsg`/域名存在、
  `subFileInfos_count=1`。
- `hookStats` `{send:0,recv:0}` → `{send:2,recv:2}`；`stopHook()` `true` + 幂等 `false`；
  `HOST_EXIT=0`；全程零 OneBot/Caligo 消息发送，未修改产品。

## 4. 0x11C5 / 0x11E9 请求形状与现场结果

按固定参考 `Napcat-Snowluma-research@7cf025f` 的 `UploadPrivateImage`/`UploadPrivateVideo`/`OidbBase`
构造离线请求字节（`run/shape-build.cjs`，输出在 `output/`）：

| 请求 | cmd | OIDB 包 | NTV2 body | 形状 |
|---|---|---|---|---|
| 0x11C5 图片上传 | `OidbSvcTrpcTcp.0x11C5_100` | 260 B，SHA-256 `edc36d0d…685e` | 250 B | 1 个 `uploadInfo`（PNG picFormat=1001） |
| 0x11E9 视频上传 | `OidbSvcTrpcTcp.0x11E9_100` | 356 B，SHA-256 `f8ae4927…2435` | 346 B | 2 个 `uploadInfo`（视频 + 缩略图 `subFileType=100`） |

字段形状：`OidbSvcTrpcTcpBase{command=1, subCommand=2, body=4, isReserved=12}` 包裹
`NTV2RichMediaReq{reqHead{common{requestId,command},scene{requestType,businessType,sceneType,c2c{accountType,targetUid}},client{agentType}}, upload{uploadInfo[],tryFastUploadCompleted,srvSendMsg,clientRandomId,compatQMsgSceneType,extBizInfo,clientSeq,noNeedCompatMsg}}`。
这是固定参考 schema 的离线形状证据，**不是**线上抓包或服务器响应。

验收状态（全部闭合）：

- **0x11C5 已闭合**：见 §3b；首次现场返回 OIDB `errorCode=0`、NTV2 `respHead.retCode=0`
  （默认省略）/`message="success"` 的 upload 响应；唯一 PNG 复测返回显式 338 B `uKey`，
  `hookStats` 证明 native send/recv hook 实际介入。
- **0x11E9 已闭合**：固定参考 `UploadPrivateVideo` 形状（现场 OIDB 364 B / NTV2 354 B；
  离线参考 356 B / 346 B）已现场发送并返回 OIDB `errorCode=0`、NTV2 `retCode=0`/
  `message="success"`、338 B `uKey`、TTL `255600`、`subFileInfos_count=1`；证据见
  `field/output-more/result-more.json` 与 `request_0x11E9.bin`/`response_0x11E9.bin`。
- `initHook`/`stopHook` 在真实 52230 登录态下成功且幂等，无崩溃；测试全程零 OneBot/Caligo
  消息发送；未把 52230 偏移或 addon 注入产品。
- 当前真实运行 QQ 主根为 53644（PID `3212` 仍在运行）；PID `28764` 已被本次隔离扫码挤下线
  且未自动恢复。issue #23 文本称本机运行 52230，但实际运行主根加载 53644（wrapper
  `0D8B9444…D534C`）；文件/视频出站已由 #24/#25 wrapper 原生路径现场通过，#23 保持
  research-only，不升级产品能力。

## 5. 产品边界

- issue #23 为 research-only：不向产品注入 hook 或未验证偏移；文件/视频继续使用已现场
  验收的 wrapper 原生路径（#24/#25）。
- 已把 52230 native sendPacket hook + `sendSsoCmdReqByContend` 路径验证到 0x11C5 与 0x11E9
  两个服务器响应；验收证据限本隔离现场，不把 52230 偏移或 addon 注入产品，不替代 #24/#25
  已验 wrapper 原生媒体链路。
