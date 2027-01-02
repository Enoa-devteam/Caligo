# 开发与验证

适用：修改 Rust、测试、验证脚本或本地构建方式。
依据：[Cargo.toml](../../Cargo.toml)、[toolchain](../../rust-toolchain.toml)、
[执行台账](../execution/2026-10-09-snowluma-parity/ledger.md) 的 N0 及后续测试记录。
工具链、features 或测试布局变化时更新本页；成功次数写入进度，不在本页缓存。

## 环境与初始化

Windows x64 + Rust MSVC 工具链；安装所需 Rust/Windows SDK 是环境准备，
验证脚本不安装依赖、不访问 QQ。Node.js 用于本仓库文档检查、skill/仓库脚本与 Linux 登录/桥接测试。
运行 `.\init.ps1 -Mode docs` 可验证文档；Git Bash 的 `./init.sh` 委托同一脚本。
[.gitattributes](../../.gitattributes) 固定 init.sh 使用 LF，避免 Windows checkout 破坏 Bash 入口。

| Mode | 执行内容 |
|---|---|
| docs（默认） | 文档链接、入口长度、feature 状态/依赖和 skill 锁文件检查 |
| default | docs + 普通构建 workspace 测试 |
| research | docs + research workspace 离线测试 |
| all | docs + default + research；Rust 公共合同修改的验证入口 |

脚本从自身路径定位仓库、检查外部命令退出码，任一步失败返回非零。
所有 Cargo 命令使用 `--locked --offline --target-dir target-harness`。
此目录已受 `/target*` 忽略规则覆盖，与历史现场 DLL 目录分离。
缺离线依赖时保留失败结果，再根据任务明确准备依赖。

## GitHub Actions test / release

[Test](../../.github/workflows/test.yml) 在面向 `main` 的 PR、`main` 推送、手动触发
和 reusable 调用时运行。Windows 2025 x64 MSVC runner 使用仓库 toolchain 与 Node.js 24，
先 `cargo fetch --locked` 准备干净 runner，再由单个 `Windows x64 / formal bridge` 作业
执行 `init.ps1 -Mode default` 和 Node 脚本测试（capability tooling 与 `scripts/linux-login/` 登录/桥接/媒体回归）。正式桥的命名管道、core 重启、
文本编解码、原生 adapter 和模块指纹回归都在默认构建运行。研究探针的本地入口为
`init.ps1 -Mode research`。没有参考源码或指定 registry 二进制时，
Node 测试中的两项可选核验会 skip；这不构成参考源码完整性或现场验收证据。
旧 bridge FFI fixture 使用共享静态对象，因此 CI 设置 `RUST_TEST_THREADS=1`，测试内部显式
创建的并发线程照常执行。[runner 入口](../../.github/scripts/run-tests.ps1) 在当前测试进程
将 Windows token 默认文件 owner 临时设为当前用户 SID，文件 owner 预检通过后调用 init，
finally 恢复原默认 owner；不修改 DACL、不跳过账号隔离断言。首次托管运行的并发访问冲突与
管理员 owner 失败保留在 progress 的 CI 记录，不用后续成功覆盖。
固定 SHA 的 capability inventory 通过 `.gitattributes` 使用 LF，防止 Windows checkout
改变证据字节；CI 不重新生成清单或替换其预期 SHA。

[Release](../../.github/workflows/release.yml) 在 `v*` 标签推送或手动触发时先复用同一个 Test
作业，再构建一套普通 Windows x64 发布包。标签必须为 workspace
版本的 `v<version>` 或 `v<version>-<prerelease>`。改版本时同步 Cargo manifests 和 lock
后再打标签。手动运行上传保留 14 天的 Actions artifact。标签运行将同一 ZIP 和
SHA-256 文件发布为 GitHub release（最新版）。
[CodeQL Advanced](../../.github/workflows/codeql.yml) 在 `main` 推送/PR 与每周计划分析 actions、c-cpp、javascript-typescript、python、rust；[Dependabot](../../.github/dependabot.yml) 每周为 Cargo workspace、GitHub Actions 与两处 Linux Docker 基础镜像提交分组更新 PR（vendored rust-silk 除外）；合并前须通过 Test/CodeQL 检查，Docker 基础镜像变更需重跑容器验收。 [Docker Release](../../.github/workflows/docker-release.yml) 在 `v*` 标签或手动 `workflow_dispatch`（输入版本，checkout 对应 tag）时校验 workspace 版本与固定 QQ DEB SHA-256，构建镜像并推送 GHCR `ghcr.io/<owner>/caligo-docker-package` 的 `<version>`/`3.2.36-55723` 标签（非预发布另推 `latest`）。

`caligo-<版本>-windows-x64.zip` 内的唯一 EXE 为 `caligo.exe`。包还包含
`caligo_bridge.dll`、README、LICENSE 和 build-info.json。build-info 记录源码 commit、
工具链、target、research 开关和包内文件 SHA-256。启动方式见[中文快速开始](../../README.md#windows-快速开始)
或 [Quick start on Windows](../../README.en.md#quick-start-on-windows)。ZIP 中仅附中文 README。
正式 bridge 编译 owner、V8 适配、daemon 客户端及作用域查询。显式启用
`caligo-cli/research` 会启用 bridge 和 core 的研究入口。已验证的托管链路在默认构建中运行。

在干净的目标目录中复现同一发布包：

```powershell
$env:CARGO_BUILD_TARGET = 'x86_64-pc-windows-msvc'
cargo build --release --locked --offline --target-dir target-harness -p caligo-cli --bin caligo -p caligo-bridge --lib
./.github/scripts/package-release.ps1
```

源码构建仍可生成 `caligod`、`caligo-manager`、`caligo-media`、`caligo-cli` 和
历史研究入口 `onebotd`。需要 research 的开发者可从源码启用对应 feature，
现场操作仍由[当前原生准入合同](native-research.md)约束。

## 命令行入口

| 用途 | 发布包命令 |
|---|---|
| 浏览器或终端管理 | `.\caligo.exe manage` 或 `.\caligo.exe manage --terminal` |
| 单账号服务 | `.\caligo.exe daemon --pipe-prefix <name> --journal <path> --baseline <id> --account <uin>` |
| 多账号管理 | `.\caligo.exe manager --root <私有配置目录的绝对路径>` |
| 媒体工具 | `.\caligo.exe media --help` |
| 诊断与控制 | `.\caligo.exe cli --help` |

### 只读 CLI 与可选开发工具

使用下文的 workspace 默认调试构建后，在仓库根目录运行。将 `$modulePath` 设为本机模块路径。

```powershell
.\target-harness\debug\caligo-cli.exe process
.\target-harness\debug\caligo-cli.exe exports $modulePath --all
.\target-harness\debug\caligo-cli.exe verify-manifest docs/contracts/version-adapter-manifest.json
```

[适配清单](../contracts/version-adapter-manifest.json)记录历史构建。正式接入时另按
[管理指南](management-ui.md#接入-qq-与核验)核验当次进程及模块。

维护协作指令时，可用 `npx skills add walkinglabs/learn-harness-engineering --skill harness-creator`
安装 [harness-creator](https://github.com/walkinglabs/learn-harness-engineering/blob/main/skills/harness-creator/SKILL.md)。
干净检出与 CI 仅校验[来源锁文件](../../skills-lock.json)。

## 单项命令

```powershell
node scripts/check-docs.mjs
cargo build --workspace --locked --offline --target-dir target-harness
cargo test --workspace --locked --offline --target-dir target-harness
cargo test --workspace --features caligo-core/research,caligo-cli/research --locked --offline --target-dir target-harness
cargo build --release --workspace --locked --offline --target-dir target-harness
```

Linux P2/P3 登录控制面与桥接平台（issue #42/#43）：

```powershell
cargo test -p caligo-linux --locked --offline --target-dir target-harness
node --test scripts/linux-login/login-agent.test.mjs scripts/linux-login/bridge-agent.test.mjs scripts/linux-login/bridge-agent-media.test.mjs
bash scripts/linux-login/run.sh build <official-qq.deb>   # Git Bash；镜像与现场命令见 [Linux 登录 Docker](linux-login-docker.md)
# Linux 目标（容器/镜像）：cargo test -p caligo-core --lib -p caligo-linux --locked --target-dir /tmp/target
```

release 构建在发布/构建问题相关任务中执行，不作为纯文档修改必跑项。
测试已编译对应目标；无需为获取更大检查数量重复运行相同套件。
研究构建启用代码供离线合同测试，不改变现场准入。

## 选择相关测试

| 改动 | 测试入口（路径均已存在） |
|---|---|
| 文本编码 | [qq_wire_golden](../../crates/caligo-model/tests/qq_wire_golden.rs)、[qq_text_codec](../../crates/caligo-core/tests/qq_text_codec.rs) |
| 默认研究门控 | [legacy_gate](../../crates/caligo-cli/tests/legacy_gate.rs)、[onebotd_gate](../../crates/caligo-core/tests/onebotd_gate.rs) |
| 原生 adapter、生命周期 | [native_adapter_contract](../../crates/caligo-bridge/tests/native_adapter_contract.rs)、[resident_lifecycle](../../crates/caligo-bridge/tests/resident_lifecycle.rs) |
| IPC、恢复、持久化 | [ipc_contract](../../crates/caligo-core/tests/ipc_contract.rs)、[runtime_contract](../../crates/caligo-core/tests/runtime_contract.rs)、[recovery_contract](../../crates/caligo-core/tests/recovery_contract.rs) |
| daemon 进程与管道 | [caligod_smoke](../../crates/caligo-core/tests/caligod_smoke.rs)、[daemon_chain](../../crates/caligo-core/tests/daemon_chain.rs)、[daemon_client_lab](../../crates/caligo-core/tests/daemon_client_lab.rs) |
| OneBot 解析/HTTP | [onebot.rs](../../crates/caligo-core/src/onebot.rs)、[onebot_http.rs](../../crates/caligo-core/src/onebot_http.rs) 内的测试 |

定向运行示例：

```powershell
cargo test -p caligo-model --test qq_wire_golden --locked --offline --target-dir target-harness
cargo test -p caligo-bridge --test native_adapter_contract --features research --locked --offline --target-dir target-harness
```

## 结果与失败

在 [progress](../../progress.md) 记录命令、HEAD、日期、结果和验证层级。
受沙箱 ACL 限制时，可为 `manager_smoke` 设置绝对路径环境变量
`CALIGO_TEST_EVIDENCE_DIR` 重定向测试夹具目录（默认仍为 ignored `local-evidence/`）；
该开关不改变产品行为或权限。
代码任务检查相应基线，报告新增失败与已有失败；先定位原因再扩大改动。
台账曾记录一次 `STATUS_ACCESS_VIOLATION` 后未复现；若再次发生保留原始结果，
按同一二进制/并发条件缩小复现范围，不能用重跑成功覆盖失败。
Linux P2/P3 与 Docker 现场不属于上述 Windows 命名管道测试；Unix socket IPC/transport 测试需 Linux
目标（镜像或 `rust:1.101.0-bookworm` 容器）：Windows `caligo-linux` 25 项、Linux 31 项（含 IPC/relay），
`caligo-core` 保留 Windows named pipe 合同；`onebotd` 旧入口在 Unix 显式不支持。
LAB/fake/合成身份测试只证明合同范围；真实 QQ 接收、发送、停止、长期存活与 OneBot 应用互通另由现场验收。
