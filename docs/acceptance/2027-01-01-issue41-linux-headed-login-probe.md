# Issue #41 Linux QQNT 有头登录探针（Docker/Xvfb，research-only）

日期：2027-01-01。目标：在 Linux x86_64 容器中固定官方 Linux QQNT，以有头 GUI
模式（Xvfb + DBus session + Openbox，可选 noVNC）运行，用 Caligo 自有 loader/agent
观察 `NodeIKernelLoginService` 与二维码登录回调，验证原生扫码登录、数据持久化与
固定构建边界。**仅研究探针**：不移植消息桥接/查询/收发，不改产品发布物，不提升
产品状态，不声称风控结论。

## 结论与证据边界

- **固定构建**：官方 Linux QQNT `3.2.36-55723`（DEB `QQ_3.2.36_261216_amd64_01.deb`，
  SHA-256 `68da7d61a0798f79e65788fb8c07497e1800954c3b7110e510a576d21312f48c`；
  与 Nixpkgs `qq` source pin `sha256-aNp9YaB5j3nmV4j7jAdJfhgAlUw7cRDlEKV20hMS9Iw=`
  一致）。本机访问官方 `qqdl.gtimg.cn` URL 返回 403，实际从同名 GitHub 镜像
  `a1515333102/QQ-Releases` 取包并核对上述 SHA-256；下载未入库，只在本机 ignored
  `local-evidence/`。容器基础镜像固定
  `debian:bookworm@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6`。
- **有头启动与重复性**：gen1（container `d3940fc2…f8c560`）、gen2
  （container `6dfcba8e…16eef3`）、gen3 与 gen4（最终镜像）多次新建容器均固定
  hostname `caligo-qq-probe`、用户 `qq`（uid 1000）、`TZ=UTC`，由 `Xvfb :99`、
  session DBus、Openbox 启动官方 `/opt/QQ/qq --no-sandbox`；运行目录
  `qq-sha256.txt` 的 `qq`、`wrapper.node`、`major.node`、`application.asar`、
  `package.json`、`app_launcher` 哈希逐项一致且与 DEB 解包值相同，`/opt/QQ` 对
  运行用户只读（未发生自动更新）。gen1 可选 noVNC（`--vnc`，仅宿主
  `127.0.0.1:6080` 映射）返回 HTTP 200，窗口截图与操作者扫码观察均通过容器内
  官方有头 GUI 完成。现场 gen1/gen2/gen3 使用初始镜像 `45e89253…de6`；发现同容器
  `docker stop`/`start` 会遗留 `/tmp/.X99-lock` 导致 Xvfb 拒绝启动，entrypoint
  增加“无运行中 Xvfb 时清理陈旧 lock/socket”后重建最终镜像
  `sha256:0bf05cff0e241e7cae4ba8de6d72d9bf0de706b900807076b344fb4709801c63`
  （官方文件与 loader/agent 逻辑不变）；gen4 用最终镜像新建容器并验证同容器
  stop/start 重启后 Xvfb/DBus/QQ/agent 正常重新 armed。
- **自有 loader/agent**：`LD_PRELOAD` 加载器只在内存中改写
  `resources/app/package.json` 的 `main` 指向 `probe-loader.js`；后者先 `require`
  官方 `application.asar/app_launcher/index.js` 启动完整官方有头 GUI，再把
  `probe-agent.js` 加载到同一 Electron 主进程。官方磁盘资源未修改（仅读取重定向），
  未替换为无头 NodeLoader shell。原型实验中 `NODE_OPTIONS=--require` 被 Electron
  打包模式拒绝，`--inspect=9229`/`--inspect-brk` 未打开调试端口（`ELECTRON_RUN_AS_NODE=1`
  也未进入 Node 模式），因此采用上述内存入口链。
- **`NodeIKernelLoginService` 获取**：`process._linkedBinding('QQNT')` 存在（109 个键），
  `.NodeIKernelLoginService` 为 function，静态 `get` 为 function（JS `.length=0`）；
  `get()` 返回对象。进程 maps 同时含官方 `wrapper.node` 与 `major.node`
  （`wrapper_node_mapped=true`、`major_node_mapped=true`）。实例原型暴露 36 个方法，
  绑定层上报 `.length=0`；方法表与关键方法见 `probe-result.json`。
- **监听注册与停止**：JS Proxy 注册 `addKernelLoginListener(listener)` 返回
  `undefined`（`listener_id_shape.type=missing`）；`removeKernelLoginListener`
  接收同一值后成功移除。停止后直接调用 listener 合成回调 3 次，phase/revision/
  qr/事件计数均不变：`stop_probe=pass`、`listener.registration=removed`、
  `stop.ok=true`（gen1/gen2/gen4 均通过）。
- **真实二维码与登录（gen1）**：`onQRCodeLoginPollingStarted(120, 2)` 后真实
  `onQRCodeGetPicture` 到达（gen1 首次 order 2，`pngBase64QrcodeData` 为
  `data:image/png;base64`，原始 base64 804 字节字符、PNG 签名有效；`qrcodeUrl`
  为 68 字符 https；`expireTime=120`、`pollTimeInterval=2`）。操作者扫码并确认后：
  `onQRCodeSessionUserScaned(0, string len157)` → `onLoginState(0)` →
  `onLoginState(1)` → `onQRCodeLoginSucceed`（对象键 `account/mainAccount/uin/uid/
  nickName/gender/age/faceUrl`；`uin_valid=true`、`uid_valid=true`、
  `uin_matches_expected=true`、`identity_valid=true`；结果不保存 uin/uid/昵称原文）
  → `onLoginRecordUpdate` → `onLoginState(3)` → `onLogoutSucceed`。全部回调
  `tid=47`（主进程 PID）且 `worker_thread_id=0`，顺序单调；`confirmed` 阶段
  `onLogoutSucceed` 按固定审计处理，不改变已确认状态。GUI 之后进入官方登录后主窗口。
- **二维码过期/刷新**：真实过期两次：首次二维码 `01:46:24Z` 生成、
  `01:48:26Z` 收到 `onQRCodeSessionFailed(1, 3, "")` → `expired/qr_expired`（约
  122s）；手动 `refresh` 控制调用 `getQRCodePicture()` 返回 boolean `true`，随即收到
  新 `onQRCodeLoginPollingStarted(120, 2)` 与 `onQRCodeGetPicture`（order 4/5）；
  该码也在约 122s 后再次过期（order 6）。过期后窗口内未自动产生新二维码回调，
  需显式刷新。首次交互尝试中操作者报告二维码已过期，随后执行刷新并由新二维码完成
  扫码确认；过期/刷新为真实现场样本。
- **持久化与容器重建（gen2/gen3/gen4）**：使用同一 `--data-dir`（宿主挂载到
  `/home/qq`，QQ 数据路径 `/home/qq/.config/QQ`，本轮约 211 MiB）新建 gen2/gen3/gen4
  容器（同 hostname `caligo-qq-probe`，官方文件哈希不变），gen4 另在最终镜像上做同容器
  stop/start。冷启动后 `getLoginList()` Promise resolved：`LocalLoginInfoList` 长度 1，
  `uin/displayAccount` 与预期账号匹配（`matched_expected_count=1`），
  `uid/nickName/faceUrl/facePath` 字段仍在；`isQuickLogin=false`、`isAutoLogin=false`、
  `isUserLogin=false`（gen1 登录后同调用为 `isQuickLogin=true`、`isUserLogin=true`），
  登录窗口显示二维码登录页，未自动/快速登录。`getMachineGuid()` 返回 32 字符字符串：
  gen1 登录后 SHA-256 `a1f7f8d3…9981b6f`；gen2 同数据卷+同 hostname 重建后
  `827900b0…d3326cc`，后续 gen3/gen4 新容器与 gen4 同容器重启均保持
  `827900b0…d3326cc`（仅记录摘要，不保存原值）。结论仅限固定构建与本次样本：
  历史登录列表/资料随数据卷保留；该样本冷启动快速登录标志为 false、未自动登录；
  设备 GUID 摘要在 gen1→gen2 间变化后跨容器重建与同容器重启保持稳定，具体持久化
  时点/机制未证。
- **断开处理**：本轮未执行系统/容器断网，正常登录、过期刷新与重启流程中均未观察到
  `onLoginDisConnected`/`onLoginFailed`/`onLoginConnecting` 回调；断开处理在固定
  3.2.36-55723 Linux 样本上为**明确未知**，保留为后续受控现场边界。
- **风控观察**：操作者扫码确认后容器窗口进入官方主界面，未见验证码/新设备验证弹窗，
  操作者未报告额外风控提示；仅为单次固定构建样本观察，不构成风控行为结论，也未做
  任何绕过或伪装补丁。
- **证据边界**：所有原始运行目录（`probe-result.json`、截图、日志、
  `metadata.private.json`）均在 ignored `local-evidence/linux-login-probe-20270101/`；
  仓库文档不包含二维码原文、uin/uid/昵称原文、聊天正文或凭据。probe 结果声明
  `raw_qr_written=false`、`raw_identity_written=false`、`raw_chat_text_written=false`。

## 固定文件哈希

| 文件（`/opt/QQ/` 下） | SHA-256 |
|---|---|
| `qq` | `92f08900c72ec528122659f61bd91aa30774427a3a52e1686175eb9f369efc6f` |
| `resources/app/wrapper.node` | `5a8a031ed53f591c7a4a9f5adc52f6cc5eff70f3d5dea83e94f30da9c8789513` |
| `resources/app/major.node` | `9201193bc5d3f95e8e5a5edea145050616bff8bf2f2e28d764b5fe5736189c9a` |
| `resources/app/application.asar` | `49614e9542759bd84d5d69239f42382e7aa45d47b05f906026a51b4cf8c6ccda` |
| `resources/app/package.json` | `1b748f5b8acc1d496daf4abf390ee424cd66c67197be415bd2f517bf86e0ded4` |
| `resources/app/app_launcher/index.js` | `1c3f92e9da772b2578803f0e2847d3667363165b7f8a77e4869c060ce21596ab` |
| `resources/app/app_launcher/launcher.js` | `73fead6127b61333019a68c07a148b7760d1d26f4408512a740be38fd6934404` |

镜像 ID：现场 gen1/gen2/gen3 初始镜像 `sha256:45e8925379cf9588e9e675a63a9e64c1765629fbc832bbcdb68003df59244067`；
同容器重启清理修复后的最终镜像 `sha256:0bf05cff0e241e7cae4ba8de6d72d9bf0de706b900807076b344fb4709801c63`
（gen4 验证；官方文件与 loader/agent 逻辑不变）。
依赖、构建与启动命令、控制命令见
[scripts/linux-login-probe/README.md](../../scripts/linux-login-probe/README.md)。

## 方法表与回调形状（固定构建现场）

- 绑定 `process._linkedBinding('QQNT')` 键数 109；类键含 `prototype`/`get`；
  实例原型 36 个方法：`addKernelLoginListener`、`removeKernelLoginListener`、
  `registerUnitedConfigPushGroupList`、`initConfig`、`getQRCodePicture`、
  `startPolling`、`abortPolling`、`cancel`、`destroy`、`connect`、`getMsfStatus`、
  `getLoginMiscData`、`setLoginMiscData`、`passwordLogin`、
  `passwordLoginWithAccount`、`getLoginList`、`deleteLoginInfo`、`resetLoginInfo`、
  `quickLoginWithUin`、`getMachineGuid`、`loginUnusualDevice`、
  `loadNoLoginUnitedConfig`、`isHasLoginInfo`、`setRemerberPwd`、`setAutoLogin`、
  `submitIdentityInfo`、`checkLimitHandleResult`、`getRegisterSmsCode`、
  `getRegisterUin`、`changeLimit`、`getSms`、`checkSms`、`getUpSmsInfo`、
  `checkUpSms`、`optimusLogin`、`verifyNewDeviceWithPwd`。
- 绑定层所有实例方法 `.length=0`；`wrapper.node` 断言字符串另证
  `addKernelLoginListener`/`removeKernelLoginListener`/`initConfig` 等需 1 参、
  `getQRCodePicture`/`getLoginList`/`getMachineGuid` 等需 0 参（静态对照，不代替运行时）。
- `onQRCodeGetPicture` 形状：键 `pngBase64QrcodeData`/`qrcodeUrl`/`expireTime`/
  `pollTimeInterval`；gen1 三个二维码 raw base64 长度分别为 804/796/812，
  data-URI 长度 826/818/834，PNG 签名均有效，`qrcodeUrl` 均为 https（长度 68）。
- `onQRCodeSessionFailed` 两次真实过期样本均为 `(1, 3, "")`；无 phone-cancel/abort
  等其他失败码现场样本。
- 回调线程：gen1 回调均 `tid=47`（主进程 PID 47），gen2 均 `tid=45`（主进程 PID 45），
  gen4 均 `tid=48`（主进程 PID 48）；`worker_thread_id=0`。`tid` 采集自回调内
  `/proc/thread-self/stat`，仅用于线程归属观察。

## 现场证据（本机 ignored）

| 代次 | 运行目录 | 关键结果 |
|---|---|---|
| gen1（`caligo-linux-login-probe-gen1-`，container `d3940fc2…f8c560`） | `local-evidence/linux-login-probe-20270101/gen1/` | `metadata.private.json`、`qq-sha256.txt`、`runtime.txt`、`probe-result.json`、`loader.log`、`agent.log`、`qq.log`、截图 `initial.png`/`expired.png`/`login-now.png`/`qr-crop*.png`/`after-login*.png`。含真实二维码/账号截图，仅本机保存，不入库。 |
| gen2（`caligo-linux-login-probe-gen2`，container `6dfcba8e…16eef3`） | `local-evidence/linux-login-probe-20270101/gen2/` | 同 hostname、同 `--data-dir` 新容器；`probe-result.json` 中 `login_list`/`machine_guid`/`stop` 结果与 `login-window.png`；`qq-sha256.txt` 与 gen1 逐项一致。 |
| gen3（初始镜像 `caligo-linux-login-probe-gen3`，container `7c66b17c…d45787`） | `local-evidence/linux-login-probe-20270101/gen3/` | 同 hostname/卷新容器，`login-list` 1 项、`machine-guid` 摘要 `827900b0…`；`run1/` 为首轮成功快照，根目录保留修复前同容器重启失败日志（X lock），容器已删。 |
| gen4（最终镜像 `caligo-linux-login-probe-gen4`，container `fd8fd7d6…b9312f3`） | `local-evidence/linux-login-probe-20270101/gen4/` | 最终镜像新容器 `run1/`：`login-list` 1 项、`machine-guid` `827900b0…`；同容器 stop/start 后根目录重跑：Xvfb 正常、`armed`、`login-list`/`machine-guid` 与 `stop_probe=pass` 一致。 |

共享数据卷：`local-evidence/linux-login-probe-20270101/qq-home/`（挂载到容器
`/home/qq`，QQ 数据目录 `/home/qq/.config/QQ`）。

## Done criteria 状态

| # | 条目 | 状态 | 证据 |
|---|---|---|---|
| 1 | 固定 Linux QQNT 版本 + Xvfb/DBus 有头启动可重复，记录 hash/依赖/启动命令 | **现场通过** | DEB/模块哈希表、固定基础镜像、gen1/gen2/gen4 多次有头启动与相同 `qq-sha256.txt`（gen4 另验证同容器 stop/start 重启）；命令见 `scripts/linux-login-probe/README.md` |
| 2 | 自有 agent 登录前/登录窗口注册监听并取得真实二维码事件（有界本地证据） | **现场通过** | gen1 `probe-result.json`：`listener.registration=registered`、order 1/2（以及刷新后 order 4/5、7/8）；PNG 有效形状，未写原文 |
| 3 | 真实测试账号完成原生扫码登录，Caligo 收到成功事件并记录 uin/uid 核对 | **现场通过** | gen1 order 9–14：scanned/state 0/1/loginSucceed/state 3；`uin_matches_expected=true`、`uid_valid=true`、`identity_valid=true`、`phase=confirmed`；GUI 进入主界面 |
| 4 | 重启/数据卷持久化、二维码过期刷新、断开处理各有观察或明确未知 | **部分现场通过**：过期/刷新与持久化/重建/同容器重启有观察；断开明确未知 | 过期 `(1,3)` 两次 + `refresh` 返回 true 和新二维码；gen2/gen3/gen4 同数据卷 `LocalLoginInfoList` 长度 1、匹配预期、`isQuickLogin=false`、machine GUID 摘要跨重建后稳定（gen1→gen2 变化）；gen4 同容器 stop/start 重启 `stop_probe=pass`；断开未执行/未观察，明确记录未知 |
| 5 | 按 research 边界留证、如实记录失败、不提升产品状态、不宣称风控结论 | **通过（文档/证据边界）** | 全部原始包在 ignored `local-evidence/`；文档无二维码/身份原文；`--account` 只比对布尔；产品代码与 feature 状态未改；记录首次扫码过期、官方 CDN 403、快速登录 false、GUID 摘要 gen1→gen2 变化后稳定与断开未知 |

## 验证命令与结果

- `bash scripts/linux-login-probe/run.sh build local-evidence/linux-login-probe-20270101/qq/QQ_3.2.36_261216_amd64_01.deb`
  → 构建成功，DEB SHA-256 核对 `OK`；初始镜像 `sha256:45e89253…de6`，修复同容器
  重启 X lock 清理后最终镜像 `sha256:0bf05cff…01c63`。
- `bash scripts/linux-login-probe/run.sh start …/gen1 --data-dir …/qq-home --account <期望测试账号> --vnc --confirm-designated-test-instance`
  → `status=running/stage=armed/phase=waiting_qr`，`listener.registration=registered`；
  noVNC `http://127.0.0.1:6080/vnc.html` HTTP 200。
- `bash scripts/linux-login-probe/run.sh control …/gen1 refresh`（两次，过期后各一次）
  → 均 `type=boolean value=true`，产生新 `onQRCodeGetPicture`；第二次后操作者扫码成功。
- `bash scripts/linux-login-probe/run.sh control …/gen1 login-list machine-guid`
  → `login_list` resolved 1 项匹配预期；`machine_guid` 32 字符摘要 `a1f7f8d3…`。
- `bash scripts/linux-login-probe/run.sh stop …/gen1`
  → 观察 `status=stopped`、`remove_result.type=missing`、`stop_probe=pass`、
  `post_stop_callbacks=3`、`stop.ok=true`；容器停止。
- `bash scripts/linux-login-probe/run.sh start …/gen2 --data-dir …/qq-home --account <期望测试账号> --confirm-designated-test-instance`
  → 同 hostname/卷新容器 `armed`；`login-list` 长度 1 匹配预期；
  `machine-guid` 摘要 `827900b0…`（与 gen1 不同）；`stop_probe=pass` 后停止。
- gen3 新容器同样得到 `login-list` 1 项、`machine-guid` `827900b0…`；gen4（最终镜像）
  新建容器与同容器 `docker stop`/`docker start` 重启后均再次 `armed`，`login-list`
  长度 1 匹配预期、`machine-guid` `827900b0…`，最终 `stop_probe=pass`。
- `node --check scripts/linux-login-probe/probe-agent.js`、`node --check scripts/linux-login-probe/probe-loader.js`、
  `bash -n scripts/linux-login-probe/run.sh`、`bash -n scripts/linux-login-probe/entrypoint.sh` → 全部通过。
- `git diff --check` 与 `./init.sh -Mode docs` 见 progress 收尾记录。
