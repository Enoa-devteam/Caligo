# Issue #43 Linux 精确版本适配与只读核对（P3 起步切片）

日期：2027-01-01。范围：issue #43 的第一阶段——固定 Linux QQNT 版本清单、agent 原生调用前
准入拒绝，以及只读进程/模块核对工具（替代 Windows PE/envscan 路径）。**本记录不声称 P3
消息桥接完成**：LoginInfo 经桥接核验、只读查询、文本收发、OneBot V11、core Unix IPC/恢复矩阵
与完整 Docker 消息端到端验收仍未实现，issue #43 保持 open。

## 结论与证据边界

- **固定版本精确准入（done criterion 1，现场 + lab 通过）**：Linux QQNT `3.2.36-55723` 的
  7 个官方文件由独立清单 [linux-qq-3.2.36-55723.manifest.json](../contracts/linux-qq-3.2.36-55723.manifest.json)
  固定 SHA-256/大小；`login-agent.js` 在 `process._linkedBinding('QQNT')`、观察者监听、查询或
  发送前完成同步核对，并在不匹配时只上报固定 `reason`/角色标签、拒绝 `configure`/`refresh`/
  `verify`/`rebind`。现场固定镜像 `sha256:38d63150…49cef`：
  - 官方 `/opt/QQ` 容器 `gen4`：`admission ok=true baseline=qq-linux-3.2.36-55723 reason=ok
    files=7 ms=358`，管理面 `agent.admission.trusted=true`、`files_checked=7`、
    `mismatch_roles=[]`，账本追加 `admission_verified`；容器 healthy（`phase=waiting_qr`）、
    停止 `Exited (0)`。
  - 拒绝现场容器 `088e4a03…`：仅将注入的期望清单中 `wrapper.node` 哈希改一位（官方文件未动），
    `admission ok=false reason=module_hash_mismatch roles=session-shell-wrapper`，日志
    `observer-arm-refused reason=admission_rejected`，无 `observer-armed`；管理面
    `trusted=false`、登录态 `failed/admission_rejected`，账本 `admission_rejected`，healthy
    且停止 `Exited (0)`。零 `_linkedBinding` 调用由 Node lab（mock 计数）与代码路径共同断言。
  - `verify-qq`：官方根退出 0（7/7 ok）；篡改 `wrapper.node` 首字节退出 2
    `module_hash_mismatch`；删除 `major.node` 退出 2 `module_missing`。
- **只读进程/模块核对工具（现场通过）**：`caligo-linux inspect-qq --pid 52 --root /opt/QQ`
  退出 0，报告 `exe=/opt/QQ/qq`、`cmdline=["/opt/QQ/qq --no-sandbox"]`、`uid=1000`、
  `start_ticks_since_boot=348592`、`boot_time_unix_s=1798787498`、
  `start_time_unix_ms=1798790983920`、`started_at_utc=2027-01-01T08:09:43Z`、
  `process_generation="52@1798790983920"`；已加载 `qq`/`wrapper.node`/`major.node` 实际
  SHA-256 与清单逐项 `ok`，`allowed=true`。对非清单根 `/tmp/not-the-qq-root` 退出 2，
  `reason=root_unavailable`、7 个角色均列出。
- **未闭合范围（issue #43 其余 done criteria）**：Linux bridge/agent 仅继承 P2 登录观察，
  尚无 LoginInfo/只读桥接查询、文本私聊/群聊收发、OneBot V11 transport、Unix socket core
  daemon、重启/断连/未知请求/慢客户端恢复矩阵或完整 Docker 消息端到端现场证据。
- **证据层级**：固定构建/篡改/缺失与实际运行进程属于 field（单次固定样本；未扫码登录，不证明
  登录后查询/发送）；`_linkedBinding` 零调用与 asar/shim 绕过属于 lab；P2 登录链路仍按
  [issue #42 验收](2027-01-01-issue42-linux-login-docker.md) 记录。

## 固定文件哈希（Linux QQNT 3.2.36-55723）

官方 DEB `QQ_3.2.36_261216_amd64_01.deb` SHA-256
`68da7d61a0798f79e65788fb8c07497e1800954c3b7110e510a576d21312f48c`；基础镜像
`debian:bookworm@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6`；
构建镜像 `rust:1.97.1-bookworm@sha256:0e2bcaef56d041a486784e54104a81aebe0da44bd03019bd70bc0401e42e4a97`。

| 文件（`/opt/QQ/`） | SHA-256 | 大小 |
|---|---|---|
| `qq` | `92f08900c72ec528122659f61bd91aa30774427a3a52e1686175eb9f369efc6f` | 204,344,328 |
| `resources/app/wrapper.node` | `5a8a031ed53f591c7a4a9f5adc52f6cc5eff70f3d5dea83e94f30da9c8789513` | 153,615,760 |
| `resources/app/major.node` | `9201193bc5d3f95e8e5a5edea145050616bff8bf2f2e28d764b5fe5736189c9a` | 116,792,992 |
| `resources/app/application.asar` | `49614e9542759bd84d5d69239f42382e7aa45d47b05f906026a51b4cf8c6ccda` | 31,163,228 |
| `resources/app/package.json` | `1b748f5b8acc1d496daf4abf390ee424cd66c67197be415bd2f517bf86e0ded4` | 2,156 |
| `resources/app/app_launcher/index.js` | `1c3f92e9da772b2578803f0e2847d3667363165b7f8a77e4869c060ce21596ab` | 56 |
| `resources/app/app_launcher/launcher.js` | `73fead6127b61333019a68c07a148b7760d1d26f4408512a740be38fd6934404` | 59 |

最终镜像 `caligo-linux-login:3.2.36-55723`
`sha256:38d6315045f09f323233d2503121ab1a857f05d3dbf53f7aa607e9d9ead49cef`；卷内
`qq-sha256.txt` 逐项与上表一致；镜像 `dpkg-query` 388 件包清单在 ignored 证据
`image-dpkg-packages.txt`。构建为规避本机到 `deb.debian.org` 的低速连接显式使用
`CALIGO_APT_MIRROR=mirrors.ustc.edu.cn`（新增 Dockerfile build arg，默认仍
`deb.debian.org`）；Debian apt 包未做时间点快照固定，沿用 P2 边界。

## 实现位置

| 层 | 文件 | 行为 |
|---|---|---|
| 固定清单 | [docs/contracts/linux-qq-3.2.36-55723.manifest.json](../contracts/linux-qq-3.2.36-55723.manifest.json) | 7 项精确 SHA-256/大小、`baseline_id`/`platform`、`reject_before_native_call` 策略；与 Windows 清单独立 |
| Rust 准入/报告 | [crates/caligo-linux/src/manifest.rs](../../crates/caligo-linux/src/manifest.rs) | 嵌入清单解析/形状校验、流式 SHA-256 根树核对、`AdmissionReport`、agent `AgentAdmission` 信任判定（必须 pinned baseline + ok） |
| Linux 只读核对 | [crates/caligo-linux/src/inspect.rs](../../crates/caligo-linux/src/inspect.rs) | `/proc/<pid>` stat/status/cmdline/maps/exe 解析、启动 tick/UTC/uid 代次、映射 `wrapper.node`/`major.node` 实际哈希、路径与删除/缺失拒绝 |
| CLI | [crates/caligo-linux/src/main.rs](../../crates/caligo-linux/src/main.rs) | `verify-qq [--root]`（0/2）、`inspect-qq --pid [--root]`（0/2/1）只读 JSON 报告 |
| 控制面接线 | [crates/caligo-linux/src/ipc.rs](../../crates/caligo-linux/src/ipc.rs)、[control.rs](../../crates/caligo-linux/src/control.rs)、[login.rs](../../crates/caligo-model/src/login.rs) | Hello 可选 `admission` 校验/登记；管理面 `agent.admission`（`trusted`、`pinned_baseline_id`）；账本 `admission_verified`/`admission_rejected`；不信任准入时 manager 也拒绝 refresh/verify/rebind；`LoginDetail::AdmissionRejected` |
| 注入 agent | [scripts/linux-login/login-agent.js](../../scripts/linux-login/login-agent.js) | 启动时在任意 native 绑定/监听/命令前核对清单；`original-fs` 绕过 Electron asar 目录假象；`resources/app/../app/package.json` 别名绕过 P2 loader shim 内存改写；失败只上报固定 reason/角色标签并拒绝观察者与命令 |
| 镜像/上下文 | [scripts/linux-login/Dockerfile](../../scripts/linux-login/Dockerfile)、[run.sh](../../scripts/linux-login/README.md) | 构建阶段嵌入清单、运行期只读 `/opt/caligo/linux-qq-manifest.json`；可选 `CALIGO_APT_MIRROR` |

## 现场轮次与修复（原始证据在本机 ignored `local-evidence/gap-20270101/`）

| 轮次 | 结果 |
|---|---|
| 失败尝试 | 首次 agent 准入把 `application.asar`（Electron asar patch 将 `.asar` 报为目录）与 `package.json`（P2 loader shim 把读取重定向到 2147 B 改写副本）判为 `module_not_regular`；第二次用 `path.join` 生成别名被归一化回原路径导致 `app-package` `module_size_mismatch`；第三次仅 `inspect-qq` 坏根 reason 为 `root_root_unavailable` 且 verify JSON 追加退出行。修复后均保留尝试在 ignored 子目录。 |
| `gen4`（正常，容器 `29316c72…`，镜像 `38d63150…`） | fresh 卷健康启动：agent 核验 7 文件 358 ms `ok` → `observer-armed epoch=1`；账本 `admission_verified` + `waiting_qr` 修订 #2；overview `trusted=true`；`verify-qq` 官方 0；`inspect-qq` 对 PID 52 退出 0、三模块加载哈希均 `ok`、`process_generation=52@1798790983920`；坏根退出 2 `root_unavailable`；停止 `Exited (0)`。 |
| 拒绝容器（`088e4a03…`，同镜像） | 仅注入期望清单 `wrapper.node` 哈希错一位：healthy、`admission ok=false reason=module_hash_mismatch`、`observer-arm-refused`、账本 `admission_rejected` + `failed/admission_rejected`、overview `trusted=false`、无 `observer-armed`、停止 `Exited (0)`。 |
| 篡改/缺失 `verify-qq` | 复制 `/opt/QQ` 后改 `wrapper.node` 首字节：退出 2 `module_hash_mismatch`（仅 `session-shell-wrapper`）；删除 `major.node`：退出 2 `module_missing`（仅 `business-js-native`）。 |

## 验证命令与结果

- Windows 宿主：`cargo test -p caligo-linux --offline --target-dir target-harness`
  （`TEMP/TMP` 指向可写 `target-harness/test-tmp`）→ **25 passed / 0 failed**；
  `cargo test -p caligo-model --lib ...` → **36 passed / 0 failed**；
  `CARGO_PROFILE_DEV_DEBUG=0 cargo check -p caligo-core -p caligo-bridge -p caligo-cli ...`
  → 通过（`cligod`/bridge/CLI 编译回归）。
- Linux 目标：`docker run --rm -v "$PWD:/src" -w /src rust@sha256:0e2bcaef…4a97
  cargo test -p caligo-linux --locked --target-dir /tmp/target`（`RUSTUP_TOOLCHAIN=1.97.1`）
  → **30 passed / 0 failed**（含 5 项 Unix socket IPC/管理测试，新增
  `admission_summary_from_hello_is_validated_and_journaled`）。
- Node agent：`node --check scripts/linux-login/login-agent.js` 与
  `node --test scripts/linux-login/login-agent.test.mjs` → **4 passed / 0 failed**；覆盖
  篡改/缺失清单零绑定拒绝、Electron asar + loader shim 重定向下仍按原始字节核验、
  正常观察/命令/不泄露。
- 镜像：`CALIGO_APT_MIRROR=mirrors.ustc.edu.cn bash scripts/linux-login/run.sh build
  local-evidence/…/QQ_3.2.36_261216_amd64_01.deb` → DEB SHA-256 `OK`，最终
  `image_id=sha256:38d63150…49cef`；现场结果见上表与 ignored
  `local-evidence/gap-20270101/`（`verify-qq-*.json`、`inspect-qq*.json`、
  `gen4/`、`gen4-*.log/jsonl/txt`、`overview.json`、`reject-*.json/log/txt`）。
- 文档：`node scripts/check-docs.mjs`、`git diff --check`（见 progress）。
