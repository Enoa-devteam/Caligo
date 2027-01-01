# Login 监听只读探针

用于 issue #40 的 Windows 研究探针。只在**新鲜、操作者指定的未登录/登录窗口 QQ 主根**上运行；
不发送 Caligo 消息，不调用 `initConfig`/`connect`，默认不调用 `getQRCodePicture()`。
仅在显式传 `-RequestQr` 时，若窗口内没有收到二维码回调，允许调用一次 `getQRCodePicture()` 并记录
返回值形状与随后的回调。该实验分支不进入默认产品 observer 路径。

## 前置

- 使用 research feature 构建的 `caligo.exe` 与 bridge（`--features caligo-cli/research`）。
- 固定构建 manifest 与已准入的 QQ 9.9.36-53644 实例；bridge 未映射到目标进程。
- 脚本自行核对目标 PID/创建时间、主根命令行、加载模块 hash、PE/backend 审计和只读唯一 `envscan`；
  `-Env` 可省略（自动扫描）或显式传入已核验的候选地址。
- 每个新 QQ 主根使用新的 `-Pack`（位于 ignored `local-evidence/` 下）。

## 运行

```powershell
.\scripts\login-probe\run.ps1 `
  -CaligoExe $researchCaligoExe `
  -TargetPid $qqPid `
  -ExpectedCreatedFiletime $qqCreatedFiletime `
  -Bridge $researchBridgeDll `
  -Manifest $manifestPath `
  -Pack local-evidence/issue40-login-probe-$date `
  -Account $expectedAccount `
  -WindowMs 120000 `
  -ConfirmDesignatedTestInstance
```
可显式加 `-Env 0x...` 复用已核验的 envscan 候选；默认由脚本运行只读 envscan。

若需要验证“QQ 已生成二维码后显式刷新一次”的行为，另取新鲜 QQ 主根与新的 probe pack 运行并加
`-RequestQr`；已消耗代次不得重跑或重接。

仅用于一次性实例的主动边界实验（必须显式传参，结果只写 `local-evidence`）：

- `-Call <op-or-sequence>`（需同时传 `-RequestQr`）：在二维码刷新后约 12 秒按逗号序列依次执行
  对应控制（最多 3 项，间隔 3 秒，最后一项后观察 8 秒），记录前后登录服务/MSF `getMsfStatus`
  与返回值形状。支持的基础方法与序列：
  `connect`、`cancel`、`abort-polling`、`msf-status`、`destroy`、
  `session-offline-sync-true`、`session-offline-sync-false`、`session-offline`、`session-online`、
  `msf-offline`、`msf-online`、`quick-login`、`password-login-empty`、`init-config-empty`，
  以及 `session-offline-sync-true-connect`、`session-offline-sync-false-connect`、
  `session-offline-connect`、`session-offline-online`、`destroy-connect`、`cancel-connect`、
  `msf-offline-connect`、`msf-offline-online`、`session-online-offline`、
  `session-online-offline-sync-true`、`session-online-offline-sync-false`、
  `session-online-msf-offline`、`session-online-msf-offline-online`。
  `session-*` 使用 `process._linkedBinding('QQNT').NodeIQQNTWrapperSession.getNTWrapperSession('nt_1')`
  的 1 参对象形状（`deviceInfo` / `userTrigger` / `onLineBusinessInfo`）；`msf-*` 经
  `session.getMSFService()`；`quick-login`/`password-login-empty`/`init-config-empty` 仅用于一次性
  边界实验，不进入产品默认路径；
- `-LogoutTest`：确认登录后保留 30 秒观察窗口，并在每个回调到达时增量写入结果文件，用于核验
  官方退出/重启前是否出现 `onLoginDisConnected` 等回调。

## 结果与边界

- `login-probe-result.private.json`: 方法表/arity、Proxy listener 注册返回值形状、
  `order`/`tid`、各回调参数的有界形状、状态、`control_result`/`control_results`/`control_promise`、
  `stop` 探针；`session-*`/`msf-*` 控制附带 `msf_before`/`msf_after` 形状；不含原始二维码、身份或设备值。
- `metadata.private.json`: 精确 PID、创建时间、已核验加载模块/envscan/审计报告、manifest/CLI/bridge
  SHA-256、退出码与结果摘要；`audit.private.json`/`envscan.private.json` 同目录保留。
- `owner-report.jsonl`: bridge 阶段日志；只使用固定标签，不含二维码/身份原文。
- 探针结束会调用 `removeKernelLoginListener` 并检查停止后合成回调不改变状态；移除失败会显式返回
  非零并不自动重试。bridge 仍保留在 QQ 进程内，不得热卸载或重接同一代次。
- `-LogoutTest` 遇到官方注销导致 QQ 进程退出时可能无法执行最终 stop，此时结果文件保留最近一次
  增量事件（`status=running`），不得把该代次当作干净停止或重试。
- 现场二维码原始结果如按仓库规则留档，只能保存在本机 `local-evidence/`，不得入库或写入普通报告。
