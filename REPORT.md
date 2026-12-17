# mtui v1 实施报告

mihomo 的 Rust TUI 外壳 v1，按 `docs/spec.md` 全量实现。质量线全绿，活体（:9090 本机
mihomo v1.19.30）核对过端点形状与启动冒烟。

## 实现清单

- **CLI 与配置发现**（`main.rs` / `config.rs`）：`mtui [CONFIG]`、`mtui doctor [CONFIG]`、
  `-V`；argv → 默认路径 `~/.config/mtui/config.toml` 的发现顺序；首次启动落盘默认值并
  在状态栏提示；`MTUI_API` / `MTUI_SECRET` 覆盖。
- **API 客户端**（`api.rs`）：spec §3 端点表全量封装（`version/proxies/group/group_list/
  select/unfixed/proxy_delay/group_delay/rules/disable_rules/providers/provider_update/
  provider_node_delay/close_conn(s)/configs/patch_configs/reload_config/flush_dns/
  flush_fakeip/restart`）；统一 Bearer 头、WS `?token=`、204 语义、`{"message"}` →
  `anyhow::Error`；URL path/query 全量 percent-encode（坑 3）。
- **运行时**（`ui/mod.rs`）：tokio 多线程 runtime；`traffic` / `connections` / `logs` 三路
  WS 任务 + `poll` REST 轮询（`/proxies` `/group` `/providers/proxies` `/configs`
  `/version`）+ UI 事件/渲染循环；WS 断线指数退避 1s→30s，断线期显示 stale 标记、数据
  不清空；所有错误进状态栏与错误环（不 panic、不静默丢）；启动即拉一轮，不等首个周期。
- **五视图**（`ui/views.rs`）：Dashboard（▁▂▄▆█ 自绘 60 点速率曲线 + 累计/内存/版本/mode/
  组数）；Proxies（左组右员，Enter/Space 切换、`t` 单点、`T` 整组、`d` 清 fixed、`R` 刷新
  `all`）；Connections（表格 + `x`/`X` 二次确认）；Logs（流式 + 级别着色 + `f` 过滤）；
  Config（mode/log-level PATCH、订阅刷新、flush DNS/fake-ip、reload 二次确认、`E` 编辑器
  往返：leave alt screen → 阻塞 `Command::status` → 恢复重绘）。
- **全局键**：`1`–`5`、`Tab`/`Shift+Tab`、`?` 帮助浮层、`q` 退出恢复终端。
- **doctor**（`doctor.rs`）：version → proxies（组数/成员计数逐组列出）→ configs，任一
  失败 exit 1。
- **坑位遵守**（spec §3）：成员名取 `group.all`（活体核对：`/proxies` 顶级 9 项，
  `Proxy`/`CleanIP` 各 80 员）；单点测速按节点名反查 provider 走
  `/providers/proxies/{p}/{px}/healthcheck`，非 provider 内建节点才走 `proxy_delay`；
  delay 默认 `timeout=5000&expected=204`；`PATCH /configs` 内存态 / `PUT /configs` 热
  切换在 Config 视图与状态栏文案中写明。
- **单元测试** 15 个：config 加载/落盘/env 覆盖、环形缓冲淘汰与顺序、节点名→provider
  反查、percent-encode、sparkline 归一/截断、日志过滤循环与匹配。
- **README.md**：依赖、配置、按键表、doctor 用法、截图占位。

## 偏离与决断

1. **Cargo.toml 加 `serde` 的 `derive` feature**——骨架依赖里 serde 无 derive，config
   derive 编译不过；最小改动补 feature，其余依赖未动。
2. **config.toml 增加可选字段 `mihomo_config`**（spec schema 之外）——`E` 键需要 mihomo
   配置文件路径，而 `GET /configs` 不返回路径；空值回退 `~/.config/mihomo/config.yaml`，
   不存在时状态栏报错不启动编辑器。
3. **Dashboard「内存 inuse」取 `/connections` 快照的 `memory` 字段**——spec §2 任务表未
   列 `/memory` WS 流，连接快照自带该值，避免加第四路流。
4. **日志 `f` 过滤按阈值语义**：全部 → warning+error → error → 全部（debug 档为最低级，
   语义上含全部）；spec 只给了循环顺序。
5. **Proxies 双列焦点用 `←`/`→`（`h`/`l`）切换**——spec 未定义列间焦点键；`Tab` 留给
   全局视图循环。右列聚焦时边框黄色提示。
6. **`u` 刷新订阅对全部 provider 串行执行，含内建 `default`**——活体核对
   `PUT /providers/proxies/default` 返回 204，无副作用。
7. **首落盘默认 secret 取 `"hello world"`**——照 spec schema 示例值，使联调靶子开箱即通。
8. **`rules()` / `disable_rules()` / `restart()` 封装保留但视图未用**（spec §3 表要求），
   标 `#[allow(dead_code)]` 注明。
9. **wss 限制**：tokio-tungstenite 无 TLS feature（骨架指定），`api` 为 https 时 WS 升级
   失败会持续 stale 重连提示，REST 轮询仍可用；见「已知缺口」。
10. **`expected` 固定 204、`timeout` 5000**，`test_url` 走配置（spec 坑 2 的默认值）。

## 质量线输出

```text
$ cargo fmt --check        # FMT-CLEAN（已应用）
$ cargo build              # 通过
$ cargo clippy --all-targets -- -D warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s)   # 零警告
$ cargo test
    running 15 tests
    test result: ok. 15 passed; 0 failed; 0 ignored
```

活体核对（curl，未重启/未改 mihomo）：`/version` = v1.19.30(meta)；`/proxies` 顶级 9 项、
3 个含 `all` 的组（80/4/80 员）；`/providers/proxies` = default/liangxinyun/spirit；
`/group/Proxy/delay` 返回 `{节点: ms}`；单节点 healthcheck 与 `PUT /configs` 类写端点
形状一致。pty 冒烟：五视图标题、帮助浮层、状态栏版本号均渲染，`q` 退出码 0。

## 已知缺口（v2 候选）

- **wss/TLS**：https external-controller 下 WS 三路不可用（无 TLS feature）；可换
  `tokio-tungstenite` 的 rustls feature 或降级为 GET chunked 轮询。
- **`/memory` 独立流**、**Rules 视图**（`rules/disable` 封装已备好未接 UI）。
- **订阅元信息展示**：provider 的 `updatedAt` / `subscriptionInfo` / 代理数未呈现。
- **配置安全应用环**：`mihomo -t` 校验 → 热切换 → 日志观察 → 失败回滚（spec 调研稿 §4
  建议，v1 只做了直接 reload）。
- **`/storage/{key}` 持久化** mtui 自有状态（窗口/选中组等）。
- **多实例配置**（多 controller 列表）与 braille 高精度曲线（现为块字符，spec 二选一）。
- 截图占位待 :99 验收补实拍。
