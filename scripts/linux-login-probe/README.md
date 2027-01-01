# Linux 有头 QQNT 登录探针（issue #41，research-only）

用于在 Linux x86_64 容器中固定官方 Linux QQNT、以有头 GUI 方式运行
（Xvfb + DBus session + Openbox，可选 noVNC），并用 Caligo 自有 loader/agent
观察 `NodeIKernelLoginService` 与二维码登录回调。**仅研究探针**：不移植消息
收发，不改产品发布物，不升级产品状态，也不对风控结果作保证。

## 固定构建

- 官方 Linux QQNT 包：`QQ_3.2.36_261216_amd64_01.deb`
  （包内版本 `3.2.36-55723`，官方版本页 3.2.36 / 2026-12-16）。
- 官方下载地址：`https://qqdl.gtimg.cn/qqfile/QQNTV2/9.9.38/release/1f13231a/QQ_3.2.36_261216_amd64_01.deb`
  （本机环境访问返回 403；实际取包使用同文件名 GitHub 镜像
  `a1515333102/QQ-Releases`，并核对 SHA-256 与 Nixpkgs `qq` source pin
  `sha256-aNp9YaB5j3nmV4j7jAdJfhgAlUw7cRDlEKV20hMS9Iw=` 一致）。
- DEB SHA-256：`68da7d61a0798f79e65788fb8c07497e1800954c3b7110e510a576d21312f48c`
- 基础镜像：`debian:bookworm@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6`

包内固定文件（解包后 `/opt/QQ/` 下）：

| 文件 | SHA-256 |
|---|---|
| `qq` | `92f08900c72ec528122659f61bd91aa30774427a3a52e1686175eb9f369efc6f` |
| `resources/app/wrapper.node` | `5a8a031ed53f591c7a4a9f5adc52f6cc5eff70f3d5dea83e94f30da9c8789513` |
| `resources/app/major.node` | `9201193bc5d3f95e8e5a5edea145050616bff8bf2f2e28d764b5fe5736189c9a` |
| `resources/app/application.asar` | `49614e9542759bd84d5d69239f42382e7aa45d47b05f906026a51b4cf8c6ccda` |
| `resources/app/package.json` | `1b748f5b8acc1d496daf4abf390ee424cd66c67197be415bd2f517bf86e0ded4` |
| `resources/app/app_launcher/index.js` | `1c3f92e9da772b2578803f0e2847d3667363165b7f8a77e4869c060ce21596ab` |
| `resources/app/app_launcher/launcher.js` | `73fead6127b61333019a68c07a148b7760d1d26f4408512a740be38fd6934404` |

DEB 不入库；使用前放到 ignored `local-evidence/`，`run.sh build` 先核对 SHA-256，
不匹配直接拒绝。容器运行时用户为 `qq`（uid 1000），`/opt/QQ` 对运行用户只读，
不执行自动更新；启动时把上述文件 SHA-256 再写入运行目录 `qq-sha256.txt`。

## 容器显示环境

- 基础包：GTK/Electron 运行库（`libgtk-3-0`、`libnotify4`、`libnss3`、`libxss1`、`libxtst6`、
  `xdg-utils`、`libatspi2.0-0`、`libuuid1`、`libsecret-1-0`、`libgbm1`、`libasound2`、
  `libcups2`、`libdrm2`、`libxkbcommon0`、`libxcomposite1`、`libxdamage1`、`libxrandr2`、
  `libpango-1.0-0`、`libcairo2`、`libnspr4`、`libatk1.0-0`、`libatk-bridge2.0-0`、
  `libx11-xcb1`、`libxfixes3`、`libxrender1`、`libxi6`）。
- 显示/会话：`xvfb`、`dbus-x11`、`openbox`、`xauth`、`x11-utils`、`x11-xserver-utils`、
  `procps`、`scrot`、`fonts-noto-cjk`、`ca-certificates`；可选 `x11vnc`、`novnc`、`websockify`。
- 启动链：`Xvfb :99 -screen 0 1280x900x24 -nolisten tcp` → session DBus
  （`dbus-launch`）→ `openbox` → 官方 `/opt/QQ/qq --no-sandbox`。
  容器 hostname 固定 `caligo-qq-probe`，时区 `UTC`，用户 `qq`。
  可选 noVNC 仅在 `--vnc` 时开启，宿主端口映射到 `127.0.0.1:6080`。

## 自有 loader/agent

容器以 `LD_PRELOAD=/opt/caligo/caligo_loader.so` 启动官方 QQ。loader 只对
`resources/app/package.json` 的读取在内存中返回改写后的 `main`（不修改官方磁盘
文件），`probe-loader.js` 随即 `require` 官方
`application.asar/app_launcher/index.js` 启动完整官方有头 GUI，再加载
`probe-agent.js` 到同一个 Electron 主进程。官方登录 shell、`wrapper.node` 与
`major.node` 均保持官方原物。

探针 agent 通过 `process._linkedBinding('QQNT').NodeIKernelLoginService.get()`
取得登录服务，记录方法表/arity 与静态 `get`，用 JS Proxy 注册
`addKernelLoginListener`，保存返回的原始 listener 值并用于
`removeKernelLoginListener`。结果只记录有界形状、顺序与线程信息
（`/proc/thread-self/stat` 的 tid + worker_thread_id），不写二维码原文、
uin/uid/nickname 等身份原文或聊天正文。`machine-guid` 控制只记录 SHA-256，
用于跨重启/重建比对。

## 构建

```bash
./scripts/linux-login-probe/run.sh build \
  local-evidence/linux-login-probe-20270101/qq/QQ_3.2.36_261216_amd64_01.deb
```

生成镜像 `caligo-linux-login-probe:3.2.36-55723`（构建上下文临时放在 ignored
`local-evidence/linux-login-probe-image-context`，构建完删除）。

## 启动与控制

```bash
./scripts/linux-login-probe/run.sh start local-evidence/linux-login-probe-20270101/gen1 \
  --data-dir local-evidence/linux-login-probe-20270101/qq-home \
  --account <测试账号uin> --confirm-designated-test-instance
# 可选：--request-qr（初始窗口无二维码回调时显式调用一次 getQRCodePicture）、
#       --vnc（noVNC 127.0.0.1:6080）、--hostname <name>
./scripts/linux-login-probe/run.sh status local-evidence/linux-login-probe-20270101/gen1
./scripts/linux-login-probe/run.sh control local-evidence/linux-login-probe-20270101/gen1 refresh
./scripts/linux-login-probe/run.sh control local-evidence/linux-login-probe-20270101/gen1 login-list machine-guid
./scripts/linux-login-probe/run.sh shot local-evidence/linux-login-probe-20270101/gen1 login.png
./scripts/linux-login-probe/run.sh stop local-evidence/linux-login-probe-20270101/gen1
```

- `control` 追加到运行目录 `control.txt`，agent 每 500ms 读取并执行：
  `refresh`（`getQRCodePicture()` 一次）、`login-list`（只读 `getLoginList()`，
  只记录数量/字段形态）、`machine-guid`（只读 `getMachineGuid()`，只记录长度与
  SHA-256）、`stop`（移除 listener 并执行停止后合成回调探针）。
- 每次现场代次使用新的 `<run-dir>`；共享 `--data-dir` 可验证同数据卷 + 固定
  hostname 下容器重建/重启的持久化行为。`--account` 仅用于比对
  `onQRCodeLoginSucceed` 的 uin/uid 形态，结果只写匹配布尔值。
- 管理/探针结果文件在 `<run-dir>/`：`probe-result.json`（有界结果）、
  `metadata.private.json`（宿主记录的镜像/容器/参数）、`qq-sha256.txt`、
  `runtime.txt`、`loader.log`、`agent.log`、`qq.log`、`loader-shim.log`；
  原始二维码或账号数据不进入仓库。

## 现场边界

- 仅用于一次性研究容器；每次新的现场代次使用新启动的容器，不复用同一容器的
  已消耗监听状态。同容器 `docker stop`/`docker start` 重启会自动清理陈旧 X
  lock/socket；新容器重建用同一 `--data-dir` 与固定 hostname 验证数据卷持久化。
  `/opt/QQ` 对运行用户只读，不主动执行更新，运行前后模块哈希可核对。
- 不调用 `initConfig`/`connect`/快速登录/密码登录；不发送任何 Caligo 消息；
  不做反检测或绕过补丁。
- 二维码过期、刷新、断开、风控/验证码等按现场实际回调与窗口截图如实记录；
  未观察到的边界明确写“未观察/未知”，不以离线合同或推断替代。
- 研究结果与脱敏结论见仓库文档；真实原始材料（若需要）只保存在 ignored
  `local-evidence/`，不得入库。
