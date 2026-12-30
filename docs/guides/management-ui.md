# 本机管理 WebUI

适用：启动时选择账号、核验 QQ 登录、查看本地消息、调试 OneBot 动作以及管理账号配置。
HTTP/路由：[management_http.rs](../../crates/caligo-core/src/management_http.rs)；
嵌入资源白名单：[management_ui/mod.rs](../../crates/caligo-core/src/management_ui/mod.rs)；
页面入口：[index.html](../../crates/caligo-core/src/management_ui/index.html)、
[app.js](../../crates/caligo-core/src/management_ui/js/app.js)、
[app.css](../../crates/caligo-core/src/management_ui/app.css)；
离线合同：[management_http_lab.rs](../../crates/caligo-core/tests/management_http_lab.rs)。
管理器与账号配置合同见 [account-management.md](account-management.md)。

## 启动与装配
面向使用者的入口是 [`caligo.exe manage`](../../crates/caligo-core/src/commands/manager.rs)。
默认使用 `%LOCALAPPDATA%\Caligo`，可用 `--root <绝对路径>` 选择已有私有配置目录。
先打开终端显示的本机管理页，账号初始全部停止；添加 QQ 号后选中账号并点击「启动托管」。
已有配置直接列出账号；添加与移除仅在所有账号停止时可用。`caligo.exe manage --terminal`
在终端执行同样的首次添加和序号选择并自动输出日志。
`caligo.exe manager --root <路径> --select --management-bind 127.0.0.1:0` 也可从空闲列表启动；
省略 `--select` 保留旧命令的批量启动行为。

HTTP 组件装配接口为 `ManagementHttpServer::start(ManagementHttpConfig, Arc<Mutex<AccountManager>>)`；
`ManagementHttpConfig` 仅包含 `bind: SocketAddr` 与 `bearer_token: String`。
上层入口只允许本机回环监听，并从私有 `management.token` 读取独立管理凭据。
管理凭据必须是 64 位十六进制字符，不能进入账号 JSON、URL、日志、Cookie、浏览器存储或页面源码。
端口 0 可用于离线测试，`local_addr()` 返回实际地址。

## 页面结构与前端模块
页面为无构建依赖的原生 ES Module 应用，资源通过 `include_str!` 编入二进制，只从白名单
`/assets/*` 提供；不存在运行时读盘、CDN、外链字体或遥测请求。

| 模块 | 责任 |
|---|---|
| [api.js](../../crates/caligo-core/src/management_ui/js/api.js)、[ui.js](../../crates/caligo-core/src/management_ui/js/ui.js)、[store.js](../../crates/caligo-core/src/management_ui/js/store.js) | 同源 fetch/内存 token/401 回锁；安全 DOM 构造、格式化、状态映射、schema 模板、Toast、确认弹窗；最小状态容器 |
| [app.js](../../crates/caligo-core/src/management_ui/js/app.js) | 登录/锁定、hash 路由、侧栏、2 秒轮询、页面生命周期、主题切换 |
| `views/` | `overview` 统计/账号/最近消息/运行链路；`accounts` 详情/二维码/自动核验/移除；`messages` 只读过滤分页；`capabilities` 声明与动作调试；`settings` 表单/JSON 与回读；`system` 版本/安全/API/关闭 |

- 凭据仅保留在页面内存；输入后清空输入框，刷新、关闭或点击「锁定页面」后须重新输入。
- 无 localStorage/sessionStorage、无 `innerHTML`、无内联脚本/样式；所有外部数据经 `textContent`、
  `value` 与 DOM 节点显示，不拼接 HTML。
- 路由使用 hash（`#/overview`、`#/accounts/{id}`、`#/messages`、`#/capabilities`、
  `#/settings`、`#/system`），不向服务端发送查询参数；刷新页面回到锁定页。
- 每 2 秒轮询 `/v1/overview`，隐藏标签页暂停；深浅主题仅在当前页面内存并跟随系统初始值。
- 空账号配置可打开首页并引导添加首个账号；`ManagerConfig` 持久化仍要求 1..=128 个账号。

## 页面能力

「运行总览」聚合统计、账号卡片、跨运行中账号最近 12 条消息、版本/构建/运行时间与运行链路。
「账号与登录」支持添加 QQ 号、选择账号、启动/停止托管，显示运行阶段、连接标记、持久登录缓存、
待处理计数、配置规格与最近消息。选中账号运行后显示 QQ 登录面板（连接中/等待二维码/已扫描/已确认/
过期/失败/离线）。二维码只通过已鉴权 `GET /v1/accounts/{id}/login` 在内存返回；过期、失败、离线、
确认、断开或停止后清除，不写日志/账本/配置/仓库。无二维码且未确认时显示「刷新二维码」，
`POST /v1/accounts/{id}/login-refresh` 经 bridge owner pump 执行一次 `getQRCodePicture()`。
状态到「已确认」后自动执行 `verify-login`（最多 3 次），成功显示昵称；核验绑定 `connection_id`，
连接变化、停止或重连即失效。

「消息记录」只读查询运行中账号的持久账本（账号、会话类型、消息类型、关键词、游标分页），
由 `POST /v1/accounts/{id}/messages/query` 在已加载账本上过滤，不触发发送；停止时显示说明，
不自动启动核心。`GET /messages` 保留最近 100 条摘要兼容入口；`get_msg`/账本范围仍由既有入站和
确认发送链路决定。「能力与调试」列出真实 `ACTION_REGISTRY` 声明（读/写、canonical、handler、
schema），后端状态保持 `unknown`。动作调试台经 `POST /v1/accounts/{id}/actions/{action}` 调用与
HTTP/WS/SSE/MCP 相同的共享动作层：只读直接执行；写操作必须页面勾选、弹窗二次确认，并由后端再次
要求 `confirm=true`；结果原样展示 `status`/`retcode`/`data`/`wording`，失败不伪装成功、不自动重发。

「配置管理」提供表单与 JSON 两种独立草稿；运行中只读并禁用保存。表单按原始账号 ID 字符串构造
JSON，保留 64 位 QQ 号精度；JSON 模式保留原始文本且不自动格式化。保存由服务端严格校验、原子替换
与磁盘回读后返回，页面只显示真实结果。表单/账号页移除仅改配置，不删除私有目录账本、凭据与媒体配置。
「系统信息」展示版本、Core 构建、运行时间、回环范围、安全姿态、能力边界与 API 速查；关闭等同
已鉴权 `POST /v1/shutdown`，停止并 join 全部账号后结束进程。

## HTTP 合同

| 方法和路径 | 行为 |
|---|---|
| `GET /` | 静态管理页骨架，无账号数据，免 Bearer |
| `GET /assets/*` | 白名单 CSS/JS，免 Bearer；未知资源仍需鉴权并 404 |
| `GET /v1/overview` | 服务器信息、账号聚合、汇总计数与最近消息；不含二维码/token/root |
| `GET /v1/accounts` | 账号列表、运行/连接/核验/登录摘要与待处理计数 |
| `POST /v1/accounts` | 以 `{"account":"数字 QQ 号"}` 添加私有配置（全部停止时） |
| `GET /v1/accounts/{id}` | 单账号视图与配置规格 |
| `DELETE /v1/accounts/{id}` | 移除已停止账号配置，不删除私有文件；至少保留一个账号 |
| `POST /v1/accounts/{id}/start` | 按当前 manager 配置启动真实 core daemon |
| `POST /v1/accounts/{id}/stop` | 停止并 join 该账号的真实 core daemon |
| `POST /v1/accounts/{id}/verify-login` | 查询当前桥接 `LoginInfo`、核对账号并缓存当前连接核验 |
| `GET /v1/accounts/{id}/login` | 当前 bridge 的内存登录状态；仅等待/已扫描阶段含二维码 base64 |
| `POST /v1/accounts/{id}/login-refresh` | 显式请求一次 `getQRCodePicture()` |
| `GET /v1/accounts/{id}/messages` | 最近 100 条持久消息摘要 |
| `POST /v1/accounts/{id}/messages/query` | 过滤/分页；字段 `limit`、`before_id`、`chat_type`、`kind`、`query`、`peer`；`matched` 为过滤总数（不受 `before_id` 影响），`has_more`/`next_before_id` 只针对游标之前 |
| `GET /v1/accounts/{id}/capabilities` | `ACTION_REGISTRY` 声明与未知 backend 状态 |
| `POST /v1/accounts/{id}/actions/{action}` | 执行已声明动作；`{"params":{...},"confirm":bool}` |
| `GET /v1/config` | 实际 manager 配置，无管理/账号 token、无任意 root 字段 |
| `PUT /v1/config` | 严格 JSON 校验、原子保存、磁盘回读，返回回读配置 |
| `POST /v1/shutdown` | 停止全部账号并设置管理 HTTP stop flag |

所有 `/v1/*` 必须携带 `Authorization: Bearer 管理凭据`。POST/PUT 使用
`Content-Type: application/json`（允许 `; charset=utf-8`）和明确 Content-Length；
GET/DELETE 必须无请求体。start、stop、verify-login、login-refresh、shutdown 请求体必须是 `{}`；
消息查询与动作执行字段严格校验，拒绝未知字段。错误返回 JSON `error`：401 缺少或错误凭据、
403 Host/Origin 拒绝、409 运行中修改/冲突/端口冲突、400 非法 JSON/配置/查询/动作确认、
404 未知账号或动作、415 内容类型错误、422 路径拒绝、500 启停或落盘失败。底层含路径的错误细节
不直接返回浏览器。

Host 必须精确匹配实际监听地址及端口；Origin 若存在必须是同源 HTTP 地址；拒绝 cross-site/same-site
fetch 元数据，不提供 CORS。每连接只处理一条 HTTP/1.1 请求并关闭，禁止 Transfer-Encoding、Expect、
重复头与流水线。头部上限 16 KiB、正文 256 KiB、读期限 5 秒、最多 8 个 worker；满载时非阻塞尽力
返回 503。响应禁止缓存并设置 CSP（`default-src 'none'; script-src 'self'; style-src 'self';
img-src data:; connect-src 'self'`）、`frame-ancestors 'none'`、no-referrer、nosniff 与同源
COOP/CORP。CSP 仅额外允许 `img-src data:` 显示当前二维码，仍禁止外部资源与框架。

## 接入 QQ 与核验

「等待 QQ 桥接」表示选中的 Caligo core 已启动。真实 QQ 仍由官方客户端登录，并由操作者按
[原生研究边界](native-research.md)指定新鲜进程、核对模块 SHA-256 与接入合同。正式发布包内的
`caligo.exe` 和 `caligo_bridge.dll` 共用此链路；当前准入对象为固定 QQ 9.9.36-53644。
管理页只启动所选核心服务，不登录 QQ、不加载 bridge。先完成当次 PE/backend 审计和实例核对，
将已准入 PID 写入 `expect_client_pid`，使用对应账号、管道前缀和私有 `<data_dir>/auth.token`：

```powershell
.\caligo.exe cli qq-entry --pid $qqTargetPid --created-filetime $qqCreatedFiletime `
  --bridge $bridgePath --manifest $manifestPath --report $reportPath `
  --daemon-pipe $bridgePipe --daemon-auth-file $accountTokenPath --daemon-account $qqAccount `
  --confirm-designated-test-instance
```

`$qqCreatedFiletime` 取已准入进程快照中的 `StartTime.ToFileTimeUtc()`，bridge 路径使用绝对路径。
`$bridgePipe` 为 `\\.\pipe\<pipe_prefix>-bridge`，管理凭据与账号桥接凭据各自独立。
通过管理入口停止核心服务后，用同一 PID、创建时间、bridge、manifest、report 及确认标志执行
`cli qq-entry-stop` 停止 QQ 内 owner；关闭超时须保留已映射 bridge。

## 配置、能力与状态边界

配置保存在 manager 固定私有 root 下的 `accounts.json`；schema、路径/端口/重复账号检查复用
`ManagerConfig`。任一账号 running 时 PUT 全部拒绝为 409；管理端口与账号声明端口冲突也拒绝。
保存成功才替换内存配置；回读失败可能发生于已替换磁盘之后，应由本机检查恢复。

`running` 只表示 manager 持有的 daemon 线程仍运行；`session_active` 来自 daemon actor 当前连接。
`online` 保持 null；`verified`/`verified_nickname` 只对当前 `connection_id` 有效，存于 HTTP 组件
内存并在停止、重连、配置替换或移除时清除。`cached_login` 是持久登录缓存，页面明确标为
“上次确认身份”，不代表当前在线；`login` 摘要不含二维码，二维码仅由单独登录端点返回。
`capabilities.declared` 直接序列化真实 `ACTION_REGISTRY`；当前 daemon 没有广告快照 getter，
因此 `advertised:null`、`backend_state:"unknown"`。动作执行不旁路 QQ，执行失败的真实 retcode
原样返回。WebUI 不承诺生产 READY，也不代替 QQ 现场验收。

## 验证层级

定向命令：`cargo test -p caligo-core --test management_http_lab --locked --offline --target-dir target-harness`。
测试覆盖真实双账号 daemon 启停、概览聚合、持久消息与查询/分页、登录状态与临时二维码隔离、
当前连接核验缓存、动作确认与只读执行、移除配置保留私有文件、配置保存回读与磁盘拒写、
Bearer/Origin/Host/静态资源/JSON/HTTP 边界、worker 容量、读取期限与 shutdown。
浏览器层另验证登录/锁定、总览、账号增删与启停、设置保存、动作调试、深浅主题与移动布局；
真实 QQ 登录二维码、桥接核验与发送动作现场仍按对应验收合同单独取证。
