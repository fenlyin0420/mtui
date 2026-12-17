# mtui × mihomo 接口文档

mtui 全部数据面走 mihomo **external-controller**（`external-controller: :9090`），
REST 轮询 + WebSocket 推送两条通道。认证：REST 用
`Authorization: Bearer <secret>`；WS 升级地址用查询参数 `?token=<secret>`。
字段清单以本机内核 v1.19.30 实测为准。

## 1. 轮询 REST（启动首帧 + `poll_secs` 周期）

`poll_once` 并发拉以下四组 + version，喂给交互态：

| 方法 | 路径 | 关键响应字段 | mtui 消费点 |
| --- | --- | --- | --- |
| GET | `/version` | `version` | 状态栏/概览内核版本、doctor |
| GET | `/proxies` | `proxies[]` 的 `name` / `type` / `alive` | 顶级代理表（坑 1：`use:` 订阅节点**不在**其中）；doctor |
| GET | `/group` | `proxies[]` 的 `name` / `type` / `now` / `all[]` | Proxies 视图左栏组表、右栏成员表 |
| GET | `/providers/proxies` | `providers{}` 每组的 `proxies[].name` | 成员名 → 订阅源反查（测速路由依据） |
| GET | `/configs` | `mode` / `log-level` / `mixed-port` / `tun.enable` 等 | Config 视图面板、状态栏 mode |

## 2. WebSocket 流（`stream_task`，断线 1s→30s 指数退避，期间标 stale 不清数据）

| 路径 | 查询参数 | 推送字段 | mtui 消费点 |
| --- | --- | --- | --- |
| `/traffic` | — | `up` / `down`（本秒速率）、`upTotal` / `downTotal`（累计） | Dashboard 速率柱状图、累计流量（落盘基线见 §5） |
| `/connections` | `interval=1000` | `connections[]` 的 `id` / `host` / `process` / `rule` / `chains` / `upload` / `download` / `start`；`downloadTotal` / `uploadTotal` / `memory` | Connections 视图表格与汇总 |
| `/logs` | `level=<info\|warning\|error\|debug>` | `type`（级别）、`payload`（文本） | Logs 视图流式日志 |

## 3. 用户操作 REST（按键触发）

| 方法 | 路径 | 请求体 / 参数 | 键位 | 说明 |
| --- | --- | --- | --- | --- |
| PUT | `/proxies/{group}` | `{"name": node}` | Proxies Enter/Space | 切节点（selector） |
| DELETE | `/proxies/{group}` | — | Proxies `d` | 清 selector 的 fixed |
| PUT | `/providers/proxies/{p}` | — | Proxies `u` | 刷新订阅（provider update） |
| PATCH | `/configs` | `{"mode":…}` / `{"log-level":…}` | Config `r/g/d`、`l` | **仅内存态**，重启丢 |
| PUT | `/configs?force=true` | — | Config `R` | 文件→内存热切换（等价 SIGHUP） |
| DELETE | `/connections/{id}` | — | Connections `x` | 关单连接 |
| DELETE | `/connections` | — | Connections `X` | 关全部连接 |
| POST | `/cache/dns/flush` | — | Config `D` | 清 DNS 缓存 |
| POST | `/cache/fakeip/flush` | — | Config `F` | 清 fake-ip 缓存 |

配置生效三档：PATCH `/configs` 内存态 → PUT `?force=true` / SIGHUP 文件热切换 → 直接改 YAML 需 reload。

## 4. 测速（延迟）

| 方法 | 路径 | 参数 | 返回 |
| --- | --- | --- | --- |
| GET | `/proxies/{name}/delay` | `url` `timeout` `expected` | `{"delay": ms}` |
| GET | `/providers/proxies/{p}/{px}/healthcheck` | 同上 | `{"delay": ms}` |

- 订阅内节点（`use:` 并入 selector 的）走 provider 路由；内建节点走 `/proxies/{n}/delay`。
  路由依据 = §1 的 `/providers/proxies` 反查表。
- **参数必带**：缺 `timeout`/`url` 时内核回 400 `{"message":"Body invalid"}`。
- 503 `An error occurred in the delay test` = 该节点 dial 失败（真实死节点）。
- 整组测速**不用**服务端 `/group/{name}/delay`（内核串行，百成员组分钟级无反馈）；
  mtui 客户端 8 并发逐员打上面的单点端点，带进度与 `c` 取消。

## 5. 持久化（跨重启累计流量）

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/storage/mtui-totals` | 内核 cachefile 落盘 KV；空键返回 `null` |
| PUT | `/storage/mtui-totals` | body `{base_up, base_down, live_up, live_down}` |

启动恢复基线、每 5s 节流写、退出补写；内核计数器回退（内核重启）时把上次读数折进基线，累计保持单调。

## 6. 已封装未使用

`GET /proxies/{name}`（单代理详情）、`GET /rules`、`PATCH /rules/disable`、
`POST /restart` —— api.rs 内有 wrapper 带 `#[allow(dead_code)]`，v1 视图未接。

## 7. 视图/功能 → 接口速查

| 功能 | 接口 |
| --- | --- |
| Dashboard 速率/累计 | WS `/traffic`；累计另经 §5 |
| Proxies 组/成员 | REST `/group`、`/providers/proxies`；切换/清 fixed/刷订阅 §3 |
| 测速 | §4 两条 delay 端点 |
| Connections | WS `/connections`；关连接 §3 |
| Logs | WS `/logs` |
| Config 面板/热切换/缓存 | REST `/configs` 读、§3 写 |
| 累计流量持久化 | §5 |