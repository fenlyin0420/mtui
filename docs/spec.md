# mtui 规格（v1）

mtui = mihomo 内核的 Rust TUI 外壳：**实时监控 + 节点/策略组切换 + 运行时配置操作**。
不重做 Web UI；数据面全部走 mihomo external-controller API（见 `~/Jarvis/mihomo-cli-api.md`）。
联调靶子：本机 mihomo v1.19.30，`http://127.0.0.1:9090`，secret `hello world`。

## 1. CLI 与配置发现

- `mtui [CONFIG]` 启动 TUI；`mtui doctor [CONFIG]` 无头自检；`mtui -V/--version`。
- CONFIG 发现顺序：argv 位置参数 → 文件不存在则用默认路径。
- 默认配置路径：`~/.config/mtui/config.toml`；首次启动若不存在则**写出默认值**并在状态栏提示路径。
- 环境变量 `MTUI_API` / `MTUI_SECRET` 覆盖文件同名字段。

config.toml schema：

```toml
api = "http://127.0.0.1:9090"   # external-controller（http/https）
secret = "hello world"          # Bearer token；空串 = 无认证
test_url = "http://www.gstatic.com/generate_204"
poll_secs = 5                   # REST 轮询间隔（/proxies /group /configs）
log_level = "info"              # /logs 流级别：info|warning|error|debug
```

## 2. 运行时架构

tokio 多线程 runtime。任务划分：

| 任务 | 通道 | 说明 |
| --- | --- | --- |
| `traffic` | WS `/traffic?token=` | 每秒样本入环形缓冲（保留 60 点） |
| `connections` | WS `/connections?token=&interval=1000` | 连接快照推给 UI |
| `logs` | WS `/logs?token=&level=` | 日志环形缓冲（500 条） |
| `poll` | REST 循环 | 每 poll_secs 拉 `/proxies`、`/configs`、`/version` |
| `ui` | crossterm | 事件 + 渲染 tick；持有 `AppState`；命令经 `tokio::sync::mpsc` 发给 `api` 调用方（UI 任务内 `await` 亦可，注意不阻塞渲染） |

- WS 断线指数退避重连 1s→30s；断线期间视图显示「stale + 重连中」标记，不清空数据。
- 所有 REST/WS 错误进状态栏与日志缓冲，**不 panic、不静默丢**（状态栏显示最近错误）。
- 退出：`q`；恢复终端（leave alternate screen、show cursor）。

## 3. API 客户端（`api.rs`）

统一带 `Authorization: Bearer <secret>`；WS 升级用 `?token=<secret>`。204 = 成功；
错误体 `{"message": "…"}` → `anyhow::Error` 带 message。

| 封装 | 端点 |
| --- | --- |
| `version()` | GET `/version` |
| `proxies()` | GET `/proxies` |
| `group(name)` | GET `/proxies/{name}` |
| `select(group, node)` | PUT `/proxies/{group}` body `{"name": node}` |
| `unfixed(group)` | DELETE `/proxies/{group}` |
| `proxy_delay(name)` | GET `/proxies/{name}/delay?url&timeout&expected` |
| `group_delay(name)` | GET `/group/{name}/delay?url&timeout&expected` |
| `rules()` | GET `/rules` |
| `disable_rules(map)` | PATCH `/rules/disable` |
| `providers()` | GET `/providers/proxies` |
| `provider_update(p)` | PUT `/providers/proxies/{p}` |
| `provider_node_delay(p, px)` | GET `/providers/proxies/{p}/{px}/healthcheck` |
| `close_conn(id)` / `close_all_conn()` | DELETE `/connections/{id}` / `/connections` |
| `configs()` | GET `/configs` |
| `patch_configs(json)` | PATCH `/configs` |
| `reload_config()` | PUT `/configs?force=true` body `{"path":"","payload":""}` |
| `flush_dns()` / `flush_fakeip()` | POST `/cache/dns/flush` / `/cache/fakeip/flush` |
| `restart()` | POST `/restart` |

坑（务必遵守）：

1. `use:` 订阅的节点**不进 `/proxies` 顶级表**（本机实测仅 9 项）。成员全名取
   `/proxies/{group}` 的 `all`；节点级测速走 `provider_node_delay`（provider 名从
   `/providers/proxies` 的列表里按节点名反查）；非 provider 内建节点（DIRECT 等）才用 `proxy_delay`。
2. delay 类 `expected` 默认 `200/204`；`timeout` 默认 5000。
3. URL path 段要做 percent-encode（节点名含空格/emoji/`|`）。
4. `PATCH /configs` 是内存态（重启丢）；`reload_config()` 是文件→内存热切换。状态栏/帮助里要写明。

## 4. 视图与按键

全局：`1`–`5` 切视图；`Tab`/`Shift+Tab` 循环；`?` 帮助浮层；`q` 退出。
底部全局状态栏：api 地址 · 版本 · mode · 连接数 · 实时 up/down · 最近错误。

1. **Dashboard**：up/down 速率曲线（自绘，▁▂▄▆█ 或 braille，60 点）；累计 up/down、
   内存 inuse、版本、当前 mode、策略组数。
2. **Proxies**：左列策略组（name · type · now · 成员数）；右列成员（name · 最近延迟 · alive）。
   - `Enter` / `Space`：切到成员（PUT select，成功后状态栏确认 + 下次 poll 自愈）；
   - `t`：单点测速（按坑 1 选端点），结果写进成员行；
   - `T`：整组测速（group_delay），刷新全部成员延迟；
   - `d`：清除该组 fixed 选择；
   - `R`：刷新该组 `all`（GET group）。
3. **Connections**：表格：host/process/rule/节点链/上传/下载/开始时间；`x` 关选中，
   `X` 关全部（二次确认）。
4. **Logs**：流式渲染、级别着色；`f` 循环过滤级别（info→warning→error→debug）。
5. **Config**（运行时操作面板）：
   - `r` / `g` / `d`：mode 切 `rule` / `global` / `direct`（PATCH）；
   - `l`：循环 log-level（PATCH）；
   - `u`：刷新全部订阅（对每个 provider `provider_update`，串行即可）；
   - `D` / `F`：flush DNS / fake-ip 缓存；
   - `R`：reload 配置（PUT `/configs?force=true`，二次确认，提示「文件未改时等价于 SIGHUP」）；
   - `E`：用 `$EDITOR`（缺省 `vi`）打开 mihomo 配置文件：临时 leave alternate screen →
     `std::process::Command::status()` 阻塞等待 → 回到 TUI 重绘；保存与否不自动 reload；
   - 面板展示当前 `/configs`：mode、log-level、allow-lan、mixed-port、tun.enable 等。

UI 字符串用中文。

## 5. doctor

读配置 → GET `/version` → GET `/proxies`（组数/成员计数）→ GET `/configs`（mode）→
文本摘要打印；任一失败 exit 1 并打印 message。供脚本与人工排错。

## 6. 质量线

- `cargo clippy --all-targets -- -D warnings` 零警告；`cargo fmt` 已应用。
- 单元测试：config 加载/覆盖、环形缓冲、节点名→provider 反查、percent-encode。
- `README.md`：依赖、配置、按键表、doctor 用法、截图占位。
- 模块划分建议：`main.rs`（cli/入口）、`config.rs`、`api.rs`、`state.rs`、`ui/`（mod、views、widgets、keys）、`doctor.rs`。

## 7. 人工验收清单（:99 桌面）

- [ ] 启动后速率曲线随真实流量动；
- [ ] Proxies 视图切一个节点后，`curl /proxies/{group}` 的 `now` 随之变化；
- [ ] Config 视图切 mode 后 `/configs` 响应变化；
- [ ] Logs 有流式条目、Connections 表有活动连接（先制造流量）；
- [ ] `mtui doctor` 全绿；`q` 退出终端状态干净；
- [ ] `E` 打开编辑器往返正常。
