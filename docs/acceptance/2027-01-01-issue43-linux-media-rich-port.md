# Issue #43 Linux Docker 剩余桥接能力、SILK 编解码器与固定构建现场验收

日期：2027-01-01。范围：在固定 Linux QQNT `3.2.36-55723` 的 P3 Linux 桥接与 Docker 镜像中，
移植 Windows 桥接已有的富文本、语音、图片、文件、视频、回复/提及/转发与扩展只读查询，
补齐 Tencent SILK v3 编解码器，并在**固定构建 + 真实登录态**下完成新增能力现场验收。
结论：最终镜像 `caligo-linux-login:3.2.36-55723`（ID
`sha256:ec6076f5ccb111bd29972f9652471691ae5e8518f2c69ec2abd66ba58675f1f8`）在真实登录态下
通过本记录声明的查询、富文本、四格式图片、SILK/WAV/OGG 语音、文件、视频与合并转发展开；
现场同时发现并修复了文件回读关联、入站缓存图片回调与入站转发 reply 形状三个 Linux 原生差异；
测试账号提升为测试群管理员后补验 `@all` 成功（`message_id=153`，`get_msg` 回读 `at/all` 与文本）。
**超出本记录声明的边界（特别是 @all 原生权限/角色、含媒体转发、markdown、长期运行）不外推。**

## 最终现场环境与镜像

- 固定 QQNT：Linux `3.2.36-55723`（pinned manifest；`verify-qq`/准入 ok）。
- 镜像内容：`/opt/caligo/rust-silk`（vendored rust-silk 固定提交
  `7d4fd9eb265ac44b6d76bda4002d327651a022c0`，`--version`=`silk-sdk 1.0.9.6`，SHA-256
  `99879c523707b3bcc5011d7ef7a49abfd6e69a917ae9a1bd1819e2ec43c3820c`）、BSD-3-Clause
  许可证副本 `/opt/caligo/rust-silk.LICENSE`（0444）、`/opt/caligo/caligo-media`、
  `ffmpeg`/`ffprobe` `5.1.9-0+deb12u1`（SHA-256 `0dafc136…0cbb` / `0e598fe6…5a58`）。
  `/opt/caligo/voice-media.json`（0444，`CALIGO_MEDIA_CONFIG`）包含 `silk_decoder` 与
  `silk_encoder` 的同一二进制/版本/哈希/许可证路径，以及 ffmpeg/ffprobe 与
  `work_root=/var/lib/caligo/media-jobs`；镜像内文件哈希与工作树 `bridge-agent.js`
  SHA-256 `aab21da3…d482` 一致。
- 现场容器：最终代次 `caligo-linux-login-media-gen4`
  （`82740ee9…`），P2 保存登录快速登录按钮确认后 `phase=confirmed, bound=true`；
  `POST verify-login` HTTP 200 `verified=true`；OneBot `get_status` `good/online=true`。
- 证据边界：每轮管理 token/QQ 会话/真实昵称、群/好友标识与聊天样本仅保存在 ignored
  `local-evidence/issue43-media-field-20270101/`（`gen1` 入站样本与 SSE、`gen2` 文件/缓存图
  修复验证与 @all 原生拒绝码、`gen3` 转发 reply 修复验证、`gen4` 最终镜像完整运行、
  `gen5-admin-at-all` 管理员角色 @all 补验、`field-summary.private.json` 及原始响应/账本/日志副本）；
  仓库文档不记录原始身份/聊天/凭据。
- v0.5.0 发布镜像重建：`caligo-linux-login:3.2.36-55723` ID
  `sha256:5eecd437e7687ec23e44435f81c1d95f69ebeb3d2bd837905263e27710ed9c60`；相对现场验收镜像
  `ec6076f5…` 仅版本元数据变化（workspace/lock `0.4.0→0.5.0` 与 bridge 默认 build 字符串），
  离线冒烟确认 `caligo-linux 0.5.0`/`caligo-linux-bridge 0.5.0`、rust-silk 1.0.9.6、
  WAV→SILK 599 B 与 manage/media-jobs 0700；真实登录现场数据仍绑定等价源码的 `ec6076f5…`。
- v0.5.0 镜像已发布到公开 GHCR `ghcr.io/enoa-devteam/caligo-linux-login`（标签 `0.5.0`、
  `3.2.36-55723`、`latest`，digest `sha256:1807558b…bb645`）；CI 从 tag `v0.5.0` 构建，
  匿名拉取后冒烟确认 `caligo-linux 0.5.0`/`caligo-linux-bridge 0.5.0`/rust-silk `1.0.9.6`
  与 manage/media-jobs 0700。
- 权限与停止：`/run/caligo`、`/var/lib/caligo/core` 0700；bridge/control socket、
  `journal.jsonl`、`journal.messages.jsonl`、`login.private.json`、`management.token`
  0600；最终容器按 manager→core/QQ→display 顺序停止，`exited 0`，agent 日志含
  `command-stop`/`observer-stopped`/`bridge-stopped`。

## SILK 编解码器交付与验证

- 源码 vendoring：`scripts/linux-login/rust-silk/` 来自固定提交
  `7d4fd9eb265ac44b6d76bda4002d327651a022c0`（`Cargo.toml`/`Cargo.lock`/`build.rs`/
  `src/main.rs`/`vendor/silk/`/`LICENSE`/`README.md`；`UPSTREAM.md` 记录来源与未修改声明）。
- 镜像构建：新增 `silk-builder` 阶段 `cargo build --release --locked` + `strip`，最终镜像
  复制 `/opt/caligo/rust-silk` 并作为 `silk_decoder`/`silk_encoder` 写入媒体配置；`run.sh build`
  把 vendored 目录加入临时构建上下文；`P3Runtime` 按 `CALIGO_MEDIA_CONFIG` 校验工具哈希/
  版本/许可证并加载 voice/video `MediaTool`，同时镜像包含 `caligo-media` CLI。
- 镜像内离线转码冒烟：24 kHz 440 Hz 0.3s WAV → `wav-silk` **970 B**、同源 OGG →
  `ogg-silk` **749 B**，均以 `02 23 21 53 49 4c 4b 5f 56 33`（`0x02#!SILK_V3`）开头；
  `silk-wav` 产出 **14,478 B** `pcm_s16le/24000Hz/mono`，`silk-ogg` 产出 **1,243 B**
  `opus/mono`；任务目录清理，`caligo-linux manage --terminal` 冒烟加载全部 media tool 无错误。
- 真实 QQ 现场：私聊 WAV `record` 自动编码发送（message_id 408）后 `get_record`
  返回 `silk`/`wav`/`ogg`（1275 / 19278 / 1697 B）；持久化出站语音 158/159/160 与入站私聊
  273、群聊 286 的 `get_record` `silk`/`wav`/`ogg` 全部成功并校验 SILK/WAV/Ogg 头；
  文本拒绝、缺失输入等失败语义沿用既有 core 合同。

## 固定构建现场结果（最终镜像 gen4）

| 能力 | 现场结果 | 备注 |
|---|---|---|
| 基础/扩展查询 | `get_login_info`（含 `no_cache=true`）、`get_version_info.os=Linux`、`get_friend_list` 4、`get_group_list` 11、`get_group_info`（群资料/人数一致）、`get_group_member_list`（`no_cache=true` 返回 2）、`get_group_member_info` 均 `ok/0` | 群成员 UID 查询经 @ 成员发送路径与 `get_group_member_info` 现场验证 |
| 富文本（私聊） | 文本 403、回复 404、face 405、Ark JSON 406 均 `ok/0`，`get_msg` 精确回读 reply/face/json 与文本 | 私有 reply 依赖本地持久消息 native identity |
| 富文本（群聊） | 群文本 411、@ 成员 412、回复 413、face 414 均 `ok/0`，`get_msg` 回读 at/reply/face；提升为群管理员后 `@all` 153 `ok/0`，`get_msg` 回读 `at/all` 与文本 | `markdown` 返回 1404（宿主未声明能力，零 native 派发）；`@all` 需管理员/群主或群权限允许，`member` 角色原生返回 121 |
| 图片 | PNG 上传+私聊发送 407，`get_msg` token 与 `get_image` 下载字节 SHA-256 与 469 B 原图一致；持久化出站 154–157 的 PNG/JPEG/GIF/WebP 全部 `get_image` 哈希匹配；入站小缓存图 336/337 下载 1700 B 且 SHA-256 与源 JPEG 一致 | 入站 272/284（311,220 B / 174,524 B）超过 128 KiB 下载上限，显式 1404 |
| 语音 | 出站 WAV 408 自动编码 SILK 并 `get_record` `silk/wav/ogg`；持久化出站 158–160；入站 273/286 均 `silk/wav/ogg` 成功 | 缺编码器/坏输入合同保持 1400/1404/1501/1502 |
| 文件 | 群聊上传+发送 409，`get_msg` 返回 `caligo-file` token、文件名/大小/`file_id`；现场修复后约 1.1s 成功 | 修复点见下节；入站文件仍显式拒绝 |
| 视频 | 上传+私聊发送 410（64×48，2000 ms），`get_msg` 返回 `caligo-video` token 与宽高/时长 | `upload_video` 使用镜像内 `ffprobe`/`ffmpeg` 校验与缩略图 |
| 合并转发 | 自定义克隆私聊 415、existing 直转群聊 416 均 `ok/0`，`get_forward_msg` 展开 2 节点；持久化出站 177/181 展开成功；对端真实纯文本转发 429 展开 2 节点成功 | 入站含媒体转发 288/289 显式 1404；自定义节点昵称由 Linux wrapper 归一为账号昵称（内容/face 保留） |
| 入站富文本/媒体（对端 3089665724） | gen1 SSE 捕获 265/267(回复本地 265)/272/273/276/278(回复 276)/280(@)/283(回复+@)/284/286/288(转发)/289(转发)；最终镜像 `get_msg` 全部回读一致；gen4 SSE 捕获对端 face 437 与纯文本转发 429 | SSE 只广播入站事件（既有行为）；出站以 `get_msg` 与 core 账本核对；272/284 超限下载显式 1404，288/289 含媒体转发显式 1404 |
| OneBot/停止/权限 | HTTP/SSE/WS/MCP 既有链路保持；最终 `get_msg`/`get_image`/`get_record`/`get_forward_msg` 现场通过；0600/0700 权限与干净停止 `exited 0` | WS/MCP 既有 P3 现场证据仍适用；本轮未重复完整 MCP 工具表 |

## 现场发现并修复的问题

1. **文件发送（gen1 unknown → gen2/final 成功）**：Linux QQ 的文件 `sendMsg` Promise
   在原生消息已持久化后仍可能保持 pending，且 add/update 回调可能缺少正数
   `elementId`。修复：文件回读命中即可作为确认回执结算（与 Windows fileReadback 合同一致），
   add/update 与回调元素匹配对 file 放宽 `elementId` 要求，并在 `matchesMediaRaw` 将
   file 分支提前；`get_msgs` 回读仍要求正数 `elementId` 并构造 wrapper 文件事件。
   新增回归 `bridge settles file send from exact readback with pending promise and empty callback element ids`。
2. **入站缓存图片下载（gen1 timeout → gen2/final 成功）**：当图片 md5 缓存文件已存在时，
   Linux QQ `onRichMediaDownloadComplete` 可报告 `chatType=null`（即使入站消息不是自发）。
   修复：在 exact `msgId`/`msgElementId`、注册的 md5 缓存路径与最终字节/MD5/格式/尺寸校验
   全部满足时接受该回调；新增缓存入站图片 `chatType=null` 回归。
3. **入站转发展开（gen2 invalid_response → gen3/final 显式边界/成功）**：手机转发的节点
   可能含数字/缺省消息字段与 `replyElement` 的 0/数字/`sourceMsgText=null` 形状；修复
   `forwardRecord` 规范化数字/缺省字段与 reply 元数据，并保留 `sourceMsgIdInRecords`；
   含图片/媒体节点的转发明确返回 422（OneBot 1404「合并转发包含未支持的消息段」）；
   纯文本入站转发 429 展开成功。新增 reply 0/数字/空文本与数字字段回归。
4. **诊断与 @all 权限补验**：`bridge-send` 记录安全 reason/diag；`bridge-forward-diag` 仅记录固定
   形状标签（不含聊天内容）；下载超时记录固定诊断标签；`send_result_ambiguous=<native code>`
   用于定位原生拒绝。`@all` 在 `member` 角色时返回原生 `sendMsg result=121`，桥接按合同归
   `Unknown`（OneBot 1501）且不自动重发；用群主将测试账号设为管理员（`get_group_member_info`
   确认 `role=admin`）后，新标记 `@all` 发送 `ok/0`（`message_id=153`），`get_msg` 回读
   `at/all` 与文本，bridge 日志 `bridge-send kind=rich status=success`。

## 离线回归（最终代码）

- `node --test scripts/linux-login/bridge-agent.test.mjs scripts/linux-login/bridge-agent-media.test.mjs`
  → **16 passed / 0 failed**（含文件 pending promise/空 elementId、缓存入站图片 null chat、
  入站转发 reply 0/数字/数字字段回归）；`login-agent.test.mjs` **4 passed / 0 failed**；
  `node --check` 与 `bash -n` 通过。
- Windows 目标：`cargo test -p caligo-linux --locked --offline --target-dir target-harness`
  → **25 passed / 0 failed**（`TEMP/TMP` 可写）；core 定向 `capability_broker::tests` 4 +
  `onebot` version 1 passed。
- Linux 目标容器（`rust:1.97.1-bookworm`）：`cargo test -p caligo-linux --target-dir /tmp/target`
  → **31 passed / 0 failed**；`cargo test -p caligo-core --test linux_core_recovery --target-dir /tmp/target`
  → **3 passed / 0 failed**。
- 镜像：最终 ID `sha256:ec6076f5…f1f8`；容器内 `/opt/caligo/bridge-agent.js` SHA-256 与
  工作树一致（`aab21da3…d482`）；`/opt/caligo/rust-silk` 与 `voice-media.json` 哈希
  `99879c52…820c` / `f495b9b6…75e2`；`node scripts/check-docs.mjs` 与
  `git diff --check` 见收尾记录。

## 未闭合边界

1. `@all` 已补验：测试账号提升为测试群管理员后现场发送成功（`message_id=153`）；
   非管理员/群权限不足时 QQ 原生返回 `sendMsg result=121`，桥接保守归 `Unknown`
   （OneBot 1501）且不自动重发。
2. Linux wrapper 在 `multiForwardMsgWithComment` 展开自定义节点时使用账号自身昵称而非请求的
   `senderShowName`；转发内容与 face 保留，昵称差异属原生行为边界。
3. 入站转发包含图片/语音/文件/视频时按合同显式 1404；markdown 出站保持关闭；入站视频/文件
   继续显式拒绝；图片下载上限 128 KiB 保持显式 1404。
4. 固定构建外的 QQ 版本、长期 soak、真实掉线/换号现场矩阵、跨主机/多账号部署与 Debian apt
   时间点快照仍未闭合；本轮现场只绑定固定 `3.2.36-55723` 与所列镜像/容器。
5. 既有固定构建文本/只读查询/OneBot/停止验收范围见
   [issue #43 P3 验收](2027-01-01-issue43-linux-p3-bridge.md)。
