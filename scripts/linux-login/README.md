# Caligo Linux 有头登录控制面（issue #42 / P2）

固定官方 Linux QQNT `3.2.36-55723`（DEB SHA-256
`68da7d61a0798f79e65788fb8c07497e1800954c3b7110e510a576d21312f48c`）在
Xvfb + session DBus + Openbox 中有头运行；loader 把
[`login-agent.js`](login-agent.js) 注入官方 Electron 主进程，复用
[`login_observer.js`](../../crates/caligo-bridge/src/login_observer.js)
状态机，通过私有 Unix domain socket 把内存登录状态/二维码交给
[`caligo-linux`](../../crates/caligo-linux) 控制面（回环管理 HTTP/WebUI、
受审计反向代理、终端入口与生命周期账本）。**范围仅 P2 登录控制面**；
消息桥接/OneBot/发送账本属于 P3。

文档：[使用与安全指南](../../docs/guides/linux-login-docker.md)、
[验收记录](../../docs/acceptance/2027-01-01-issue42-linux-login-docker.md)。

## 构建

```bash
bash scripts/linux-login/run.sh build <official-qq.deb>
# 检查 DEB SHA-256 后构建 caligo-linux-login:3.2.36-55723
```

构建上下文在 ignored `local-evidence/linux-login-image-context` 临时组装并在构建
完成后删除。基础镜像/构建镜像按 digest 固定；`/opt/QQ` 只读，固定模块哈希写入卷内
`logs/qq-sha256.txt`。

## 启动与操作

```bash
bash scripts/linux-login/run.sh start local-evidence/linux-login-issue42/gen1 \
  --account <测试账号uin> --confirm-designated-test-instance
# 默认命名卷 caligo-qq-home(/home/qq) 与 caligo-linux-data(/var/lib/caligo)；
# 也可 --data-dir/--data-volume、--caligo-dir/--caligo-volume、--public-port、--vnc、
# --hostname、--container。浏览器仅宿主回环：http://127.0.0.1:57600/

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
- 终止容器（`docker stop`/`run.sh stop`）按 manager → QQ → VNC → Openbox →
  DBus → Xvfb 顺序停止；管理 HTTP 只监听容器回环，浏览器只经反向代理访问。

## 验证

```bash
# 本机/Windows（非 Unix socket 测试：16 项；Linux 运行 20 项含 IPC）
cargo test -p caligo-linux --locked --offline --target-dir target-harness
# 容器（Linux 目标含 Unix socket IPC）示例：
docker run --rm -v "$PWD:/src" -w /src rust:1.97.1-bookworm \
  cargo test -p caligo-linux --target-dir /tmp/target
node --test scripts/linux-login/login-agent.test.mjs
node --check scripts/linux-login/login-loader.js
node --check scripts/linux-login/login-agent.js
bash -n scripts/linux-login/entrypoint.sh scripts/linux-login/run.sh
```

## 边界

- 一容器一 QQ 账号；配置固定为 `config.json`（`version:1` + `account`）。
- 二维码只在内存中保留，经已鉴权 `GET /v1/accounts/{id}/login` 返回；不写入
  日志、卷、镜像层或仓库；离开等待/已扫描阶段立即清除。
- 显式刷新有 2s 冷却和单飞限制；确认后拒绝刷新；`rebind` 是显式撤权/重新登录入口。
- LoginInfo 核验以只读 profile 服务尝试；不可用时如实显示不可用，不伪装成功；
  绑定核对由共享 observer 对 `onQRCodeLoginSucceed` 的 `uin/uid` 执行。
- 生命周期账本只记录固定标签与 revision；消息账本/发送/未确认请求规则属于 P3。
