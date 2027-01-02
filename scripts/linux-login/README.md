# Caligo Linux 有头登录控制面与 P3 bridge 镜像（issue #42 / #43）

固定官方 Linux QQNT `3.2.36-55723`（DEB SHA-256
`68da7d61a0798f79e65788fb8c07497e1800954c3b7110e510a576d21312f48c`）在
Xvfb + session DBus + Openbox 中有头运行；loader 把
[`login-agent.js`](login-agent.js) 与 [`bridge-agent.js`](bridge-agent.js) 注入官方
Electron 主进程。登录 agent 复用共享
[`login_observer.js`](../../crates/caligo-bridge/src/login_observer.js)
状态机，通过私有 Unix domain socket 把内存登录状态/二维码交给
[`caligo-linux`](../../crates/caligo-linux) 控制面；登录确认且准入通过后，
bridge agent 使用二进制 v3 CLG1 帧连接同容器共享 `caligo-core` 的 Unix socket，
提供登录/资料、好友/群/群成员、精确消息/语音/图片、转发查询，以及文本/富文本
（回复、提及、表情、JSON；markdown 出站保持关闭）/语音/图片/文件/视频/合并转发
的私聊与群聊收发；core 同时装配 OneBot V11 HTTP/WS/SSE/MCP。镜像内置 vendored rust-silk
（固定提交 `7d4fd9eb265ac44b6d76bda4002d327651a022c0`，`silk-sdk 1.0.9.6`）与 `caligo-media`，
WAV/OGG→Tencent SILK 编码及 SILK→WAV/OGG 解码可用。**固定构建真实登录态现场已通过**文本/
查询、富文本、四格式图片、SILK/WAV/OGG 语音、文件、视频与合并转发展开（边界见记录）；
证据与原始材料仅在本机 ignored 目录。边界见
[issue #43 P3 验收](../../docs/acceptance/2027-01-01-issue43-linux-p3-bridge.md) 与
[媒体/SILK 移植与现场记录](../../docs/acceptance/2027-01-01-issue43-linux-media-rich-port.md)。

文档：[使用与安全指南](../../docs/guides/linux-login-docker.md)、
[P2 验收记录](../../docs/acceptance/2027-01-01-issue42-linux-login-docker.md)。

## 发布镜像

固定镜像发布在 `ghcr.io/enoa-devteam/caligo-docker-package:0.6.0`（同源标签
`3.2.36-55723`、`latest`）；自 v0.6.0 起 GHCR 包名与本地镜像名统一为
`caligo-docker-package`（0.5.0 及更早版本仍使用历史包名 `caligo-linux-login`）。
拉取后可用 `docker tag ghcr.io/enoa-devteam/caligo-docker-package:0.6.0 caligo-docker-package:3.2.36-55723`
配合本目录 `run.sh` 启动。源码构建仍按下方步骤从本地固定 DEB 重放。
`.github/workflows/docker-release.yml` 在 `v*` 标签或手动 workflow_dispatch 时从固定镜像源
校验并下载 DEB，构建同一镜像并推送 GHCR。

## 构建

```bash
bash scripts/linux-login/run.sh build <official-qq.deb>
# 检查 DEB SHA-256 后构建 caligo-docker-package:3.2.36-55723
# Debian 官方源较慢时可显式指定镜像主机（仅 APT 传输层，默认 deb.debian.org）：
CALIGO_APT_MIRROR=mirrors.ustc.edu.cn bash scripts/linux-login/run.sh build <official-qq.deb>
```

构建上下文在 ignored `local-evidence/linux-login-image-context` 临时组装并在构建
完成后删除；其中包含仓库内 vendored `scripts/linux-login/rust-silk`（独立 cargo stage
`--locked` 构建后复制 `/opt/caligo/rust-silk`）。基础镜像/构建镜像按 digest 固定；
`/opt/QQ` 只读，固定模块哈希写入卷内 `logs/qq-sha256.txt`。

## 启动与操作

```bash
bash scripts/linux-login/run.sh start local-evidence/linux-login-issue42/gen1 \
  --account <测试账号uin> --confirm-designated-test-instance
# 默认命名卷 caligo-qq-home(/home/qq) 与 caligo-linux-data(/var/lib/caligo)；
# 也可 --data-dir/--data-volume、--caligo-dir/--caligo-volume、--public-port、--vnc、
# --hostname、--container。浏览器仅宿主回环：http://127.0.0.1:57600/
# 可选宿主回环 OneBot 端口（仅 127.0.0.1，容器内中继到回环 OneBot）：
# --onebot-http-port 5700 --onebot-ws-port 6700 --onebot-sse-port 6701 --onebot-mcp-port 6702

bash scripts/linux-login/run.sh token local-evidence/linux-login-issue42/gen1
bash scripts/linux-login/run.sh status local-evidence/linux-login-issue42/gen1
bash scripts/linux-login/run.sh logs local-evidence/linux-login-issue42/gen1
bash scripts/linux-login/run.sh evidence local-evidence/linux-login-issue42/gen1
bash scripts/linux-login/run.sh stop local-evidence/linux-login-issue42/gen1
bash scripts/linux-login/run.sh rm local-evidence/linux-login-issue42/gen1
```

- `--vnc` 仅映射宿主 `127.0.0.1:6080` 到容器 noVNC；默认关闭。
- 管理凭据保存在 `/var/lib/caligo/management.token`（0600，跨重启持久）；不要在
  命令输出/文档/仓库记录凭据或二维码原文。
 - `compose.yaml` 提供等价示例（`CALIGO_ACCOUNT` 从环境提供，不在仓库保存账号）。
 - OneBot HTTP/WS/SSE/MCP 在容器内只绑定回环 5710/6710/6711/6712，entrypoint 启动
   受控 TCP 中继绑定 0.0.0.0:5700/6700/6701/6702，`run.sh` 的
   `--onebot-*-port` 只映射宿主 127.0.0.1；OneBot 使用 `management.token` 作为
   Bearer，未带/错误凭据拒绝，未知动作返回 1404。
 - 终止容器（`docker stop`/`run.sh stop`）按 manager → core/OneBot → QQ → VNC →
   Openbox → DBus → Xvfb 顺序停止；管理 HTTP 只监听容器回环，浏览器只经反向代理访问。

 ## P3 bridge / OneBot 与恢复边界

- `bridge-agent.js` 与 `login-agent.js` 共享同步精确 hash 准入结论；准入失败时两者都不
  调用 native binding（Node 测试计数）。仅在登录 observer `confirmed` 后注册消息 listener
  并连接 `/run/caligo/core-bridge` v3 IPC；Hello 携带账号、host_nonce、进程创建 UTC、
  `session_generation`、固定 `qq-linux-3.2.36-55723` 基线与业务 revision 4。
- 查询（全量 capability）：`login_info`（缺省）、`self_profile`（`no_cache=true`）、
  `friend_list`、`group_list`、`group_info`、`group_members`、`group_member_uid`、
  `uin_to_uid`/`uid_to_uin`、`messages_by_id`、`voice_info`/`voice_download`/
  `exact_voice_download`、`image_info`/`image_download`、`forward_messages`。查询按连接
  epoch/session scope 校验，临时/下载 listener 按返回原值移除或超时清理；不支持/未就绪/
  超时分别返回固定失败，不返回占位数据。
- 收发：入站 `onRecvMsg` 归一化为 wrapper 事件（文本/提及/回复/表情/Ark/markdown/
  转发卡/图片/语音；入站视频与文件显式拒绝不上报）；出站 `Dispatch`/`DispatchRich`/
  `DispatchPrivateVoice`/`DispatchGroupVoice`/`DispatchImage`/`DispatchVideo`/
  `DispatchFile` 构造 `sendMsg` 或 `multiForwardMsgWithComment`，关联
  `onAddSendMsg`/`onMsgInfoListUpdate` 后按 `getMsgsByMsgId` 精确回读（转发再经
  `getMultiMsg` 逐节点校验），回读一致才上报 self-sent wrapper 事件与 `Success`；
  歧义、回读缺失、超时归 `Unknown`，不自动重发；未支持段（如 markdown）在 native
  调用前拒绝。`send_capabilities` 声明文本/语音/图片/回复/提及/表情/JSON/转发/视频/文件
  与四种图片格式的 `image_capabilities`（inbound/outbound × private/group）。
- 断连/停止：core 重连保留已注册 QQ listener 并重放未 ACK 事件/结果（不重新调用
  `sendMsg`）；登录离开 `confirmed` 时先上报 `offline` login_state 再优雅断开；显式
  stop/退出时移除 listener。core 账本/消息索引位于 `/var/lib/caligo/core/`（0700，
  journal/message store 0600），重启保留消息 ID 与登录缓存。
- OneBot：HTTP/WS/SSE/MCP 由共享 core 组件提供，默认回环 5710/6710/6711/6712；
  `scripts/linux-login/entrypoint.sh` 启动可选中继对外绑定 5700/6700/6701/6702，宿主仅
  回环端口映射。OneBot Bearer 与管理凭据相同（`management.token`），不写入日志/输出。
- 媒体工具：镜像安装 `ffmpeg`/`ffprobe` 并包含 vendored rust-silk（`/opt/caligo/rust-silk`，
  `silk-sdk 1.0.9.6`）与 `/opt/caligo/caligo-media`；构建时按实际二进制 SHA-256 与版本生成
  `/opt/caligo/voice-media.json`（0444，`CALIGO_MEDIA_CONFIG`），`P3Runtime` 启动时校验
  并加载 voice/video media tool 及 `silk_decoder`/`silk_encoder`，工作目录固定
  `/var/lib/caligo/media-jobs`（0700）；`upload_video`、本地视频探测与 WAV/OGG↔SILK 转码可用。

## 精确版本准入与只读核对（issue #43 P3 起步）

镜像内固定清单 `/opt/caligo/linux-qq-manifest.json` 对应仓库
[docs/contracts/linux-qq-3.2.36-55723.manifest.json](../../docs/contracts/linux-qq-3.2.36-55723.manifest.json)；
`login-agent.js` 在任何 QQNT 绑定/监听/命令前核对精确 SHA-256，不匹配时拒绝并只上报
固定 reason/角色标签。

```bash
# 容器内只读核对固定安装树（0 准入 / 2 拒绝）；容器外也可直接执行二进制
/opt/caligo/caligo-linux verify-qq --root /opt/QQ
# 运行中的 QQ：加载模块实际哈希、进程代次与准入
/opt/caligo/caligo-linux inspect-qq --pid "$(cat /var/lib/caligo/logs/qq.pid)" --root /opt/QQ
# 管理面 agent.admission / 生命周期账本
/opt/caligo/caligo-linux healthcheck --root /var/lib/caligo --bind 127.0.0.1:57601 --require-agent
```

离线测试可用 `CALIGO_QQ_ROOT` 与 `CALIGO_QQ_MANIFEST` 指向临时夹具；容器生产环境固定
`/opt/QQ` 与 `/opt/caligo/linux-qq-manifest.json`。`inspect-qq` 在失败时退出 2 并给出
`reason`/`mismatched`；进程不存在或 `/proc` 不可读退出 1。

## 验证

```bash
# 本机/Windows（跨平台 25 项）；Linux 目标 31 项（含 Unix IPC 与 relay）
cargo test -p caligo-linux --locked --offline --target-dir target-harness
# 容器（Linux 目标含 Unix socket IPC）示例：
docker run --rm -v "$PWD:/src" -w /src rust:1.101.0-bookworm \
  cargo test -p caligo-linux --target-dir /tmp/target
node --test scripts/linux-login/login-agent.test.mjs scripts/linux-login/bridge-agent.test.mjs scripts/linux-login/bridge-agent-media.test.mjs
node --check scripts/linux-login/login-loader.js
node --check scripts/linux-login/login-agent.js
node --check scripts/linux-login/bridge-agent.js
bash -n scripts/linux-login/entrypoint.sh scripts/linux-login/run.sh
# Linux 目标：core Unix IPC/OneBot/恢复回归 + caligo-linux
docker run --rm -v "$PWD:/src" -w /src rust:1.101.0-bookworm \
  cargo test -p caligo-core --test linux_core_recovery --target-dir /tmp/target
docker run --rm -v "$PWD:/src" -w /src rust:1.101.0-bookworm \
  cargo test -p caligo-linux --target-dir /tmp/target
```

## 边界

- 一容器一 QQ 账号；配置固定为 `config.json`（`version:1` + `account`）。
- 二维码只在内存中保留，经已鉴权 `GET /v1/accounts/{id}/login` 返回；不写入
  日志、卷、镜像层或仓库；离开等待/已扫描阶段立即清除。
- 显式刷新有 2s 冷却和单飞限制；确认后拒绝刷新；`rebind` 是显式撤权/重新登录入口。
 - LoginInfo 核验以只读 profile 服务尝试；不可用时如实显示不可用，不伪装成功；
   绑定核对由共享 observer 对 `onQRCodeLoginSucceed` 的 `uin/uid` 执行。
- 生命周期账本只记录固定标签与 revision；P3 core 消息账本/发送/未确认请求规则与
  OneBot 动作已装配；最终镜像现场已验证登录后查询、文本/富文本、四格式图片、SILK/WAV/OGG
  语音、文件、视频、合并转发、SSE 入站与干净停止。边界：`@all` 在非管理员测试群返回原生
  `sendMsg result=121`（提升为群管理员后 `@all` 现场通过）；自定义转发节点昵称由原生归一为账号昵称；含图片/媒体
  的入站转发展开显式 1404；markdown 出站关闭；入站视频/文件拒绝；图片下载上限 128 KiB；
  长期 soak、真实掉线/换号矩阵与 Debian apt 时间点快照仍未闭合。
