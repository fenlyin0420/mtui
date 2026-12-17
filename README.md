# mtui

mihomo 内核的 Rust TUI 外壳：**实时监控 + 节点/策略组切换 + 运行时配置操作**。
数据面全部走 mihomo external-controller API（REST + WebSocket）；
接口清单与坑位见 `docs/api.md`，设计规格见 `docs/spec.md`。

## 依赖

- [ratatui](https://ratatui.rs) / [crossterm](https://github.com/crossterm-rs/crossterm) — TUI 渲染与终端
- [tokio](https://tokio.rs) — 多线程 runtime（WS 流 / REST 轮询 / UI 各一路任务）
- [reqwest](https://seanmonstar.com/reqwest) — REST 客户端
- [tokio-tungstenite](https://github.com/snapview/tokio-tungstenite) — WebSocket（无 TLS feature）
- serde / serde_json / toml / anyhow / time / clap / futures

```sh
cargo build --release
./target/release/mtui          # 启动 TUI
./target/release/mtui doctor   # 无头自检
```

## 配置

`mtui [CONFIG]`；CONFIG 发现顺序：argv 位置参数 → 文件不存在则用默认路径
`~/.config/mtui/config.toml`。首次启动若不存在则写出默认值并在状态栏提示路径。
环境变量 `MTUI_API` / `MTUI_SECRET` 覆盖文件同名字段。

```toml
api = "http://127.0.0.1:9090"   # external-controller（http/https）
secret = "hello world"          # Bearer token；空串 = 无认证
test_url = "http://www.gstatic.com/generate_204"
poll_secs = 5                   # REST 轮询间隔（/proxies /group /configs /providers）
log_level = "info"              # /logs 流级别：info|warning|error|debug
mihomo_config = ""              # mihomo 配置文件（E 键用）；空 = ~/.config/mihomo/config.yaml
```

注意：`Config` 视图里 `r/g/d/l` 走 `PATCH /configs`，**仅内存态，重启丢**；
`R` 重载（`PUT /configs?force=true`）才是文件 → 内存热切换，文件未改时等价 SIGHUP。

## 按键

| 范围 | 键 | 作用 |
| --- | --- | --- |
| 全局 | `1`–`5` | Dashboard / Proxies / Connections / Logs / Config |
| 全局 | `Tab` / `Shift+Tab` | 循环切视图 |
| 全局 | `?` | 帮助浮层（任意键关闭） |
| 全局 | `q` | 退出（恢复终端） |
| Proxies | `←`/`→`（`h`/`l`） | 左列策略组 / 右列成员换焦点 |
| Proxies | `↑`/`↓`（`k`/`j`） | 移动光标 |
| Proxies | `Enter` / `Space` | 切到成员（PUT select） |
| Proxies | `t` | 单点测速（订阅节点走 providers 路由） |
| Proxies | `T` | 整组测速（客户端 8 并发拉延迟，带进度，`c` 取消） |
| Proxies / Connections | `PgUp`/`PgDn`/`g`/`G` | 列表翻页 / 跳顶/底（视口跟随选中项） |
| 持久化 | `/storage/mtui-totals` | 累计上下行每 5s 写 mihomo storage、退出补写；启动恢复基线，mihomo 重启自动折基线 |
| Proxies | `d` | 清除该组 fixed 选择 |
| Proxies | `R` | 刷新该组 `all`（GET /proxies/{g}） |
| Connections | `↑`/`↓` | 移动光标 |
| Connections | `x` / `X` | 关选中 / 关全部（二次确认） |
| Logs | `↑`/`↓` | 滚动（到底 = 跟随最新），`Home` 回跟随 |
| Logs | `f` | 循环过滤级别（全部 → warning+ → error → 全部） |
| Config | `r` / `g` / `d` | mode 切 rule / global / direct |
| Config | `l` | 循环 log-level（PATCH） |
| Config | `u` | 刷新全部订阅（逐个 provider update） |
| Config | `D` / `F` | flush DNS / fake-ip 缓存 |
| Config | `R` | reload 配置（二次确认） |
| Config | `E` | `$EDITOR`（缺省 `vi`）打开 mihomo 配置文件，返回后不自动 reload |

## doctor

```sh
mtui doctor [CONFIG]
```

读配置 → `GET /version` → `GET /proxies`（组数/成员计数）→ `GET /configs`（mode）→
文本摘要；任一失败 exit 1 并打印 message。供脚本与人工排错。

## 截图

![dashboard](docs/screenshot-dashboard.png)
![proxies](docs/screenshot-proxies.png)

（占位：:99 桌面验收时补实拍图。）
