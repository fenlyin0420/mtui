use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use crossterm::{cursor, execute};
use futures::StreamExt;
use ratatui::backend::CrosstermBackend;
use ratatui::{DefaultTerminal, Frame, Terminal};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use crate::api::Api;
use crate::config::{Config, LOG_LEVELS};
use crate::state::{
    AppState, Confirm, ConnItem, GroupView, LogEntry, LogLevel, ProviderView, ProxyBrief,
    STALE_CONNS, STALE_LOGS, STALE_TRAFFIC, provider_for_node,
};

type Shared = Arc<Mutex<AppState>>;

mod keys;
mod views;
mod widgets;

pub fn run(cfg: Config, notice: Option<String>) -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(app(cfg, notice))
}

async fn app(cfg: Config, notice: Option<String>) -> Result<()> {
    let api = Api::new(&cfg);
    let state: Shared = Arc::new(Mutex::new(AppState::new(cfg)));
    if let Some(n) = notice {
        state.lock().unwrap().set_status(n, false);
    }
    // 首帧数据不等第一个轮询周期
    restore_totals(api.clone(), state.clone()).await;
    poll_once(&api, &state).await;
    tokio::spawn(poll_loop(api.clone(), state.clone()));
    tokio::spawn(stream_task(
        api.clone(),
        state.clone(),
        STALE_TRAFFIC,
        "/traffic",
        vec![],
        handle_traffic,
    ));
    tokio::spawn(stream_task(
        api.clone(),
        state.clone(),
        STALE_CONNS,
        "/connections",
        vec![("interval", "1000".to_string())],
        handle_connections,
    ));
    let level = state.lock().unwrap().cfg.log_level.clone();
    tokio::spawn(stream_task(
        api.clone(),
        state.clone(),
        STALE_LOGS,
        "/logs",
        vec![("level", level)],
        handle_logs,
    ));
    run_ui(api, state).await
}

// ---- 后台任务 ----

async fn poll_loop(api: Api, state: Shared) {
    let period = Duration::from_secs(state.lock().unwrap().cfg.poll_secs.max(1));
    loop {
        tokio::time::sleep(period).await;
        poll_once(&api, &state).await;
    }
}

async fn poll_once(api: &Api, state: &Shared) {
    let joined = futures::try_join!(
        api.proxies(),
        api.group_list(),
        api.providers(),
        api.configs(),
        api.version()
    );
    let mut st = state.lock().unwrap();
    match joined {
        Ok((proxies, groups, providers, configs, version)) => {
            if let Some(map) = proxies.get("proxies").and_then(Value::as_object) {
                let mut out = std::collections::BTreeMap::new();
                for (name, v) in map {
                    out.insert(
                        name.clone(),
                        ProxyBrief {
                            alive: v.get("alive").and_then(Value::as_bool).unwrap_or(false),
                        },
                    );
                }
                st.proxies = out;
            }
            if let Some(list) = groups.get("proxies").and_then(Value::as_array) {
                let mut out = Vec::new();
                for v in list {
                    let Some(all) = v.get("all").and_then(Value::as_array) else {
                        continue;
                    };
                    out.push(GroupView {
                        name: v
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("?")
                            .to_string(),
                        ptype: v
                            .get("type")
                            .and_then(Value::as_str)
                            .unwrap_or("?")
                            .to_string(),
                        now: v.get("now").and_then(Value::as_str).map(str::to_string),
                        all: all
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect(),
                    });
                }
                out.sort_by(|a, b| a.name.cmp(&b.name));
                st.group_sel = st.group_sel.min(out.len().saturating_sub(1));
                st.groups = out;
            }
            if let Some(map) = providers.get("providers").and_then(Value::as_object) {
                let mut out = Vec::new();
                for (name, v) in map {
                    let nodes = v
                        .get("proxies")
                        .and_then(Value::as_array)
                        .map(|list| {
                            list.iter()
                                .filter_map(|p| {
                                    let n = p.get("name").and_then(Value::as_str)?;
                                    Some((
                                        n.to_string(),
                                        p.get("alive").and_then(Value::as_bool).unwrap_or(false),
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    out.push(ProviderView {
                        name: name.clone(),
                        nodes,
                    });
                }
                st.providers = out;
            }
            st.configs = Some(configs);
            st.version = version
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        Err(e) => st.push_error(format!("轮询失败: {e}")),
    }
}

fn handle_traffic(st: &mut AppState, v: &Value, api: &Api, _state: &Shared) {
    let sample = crate::state::TrafficSample {
        up: v.get("up").and_then(Value::as_u64).unwrap_or(0),
        down: v.get("down").and_then(Value::as_u64).unwrap_or(0),
    };
    st.traffic.push(sample);
    if let (Some(u), Some(d)) = (v.get("upTotal"), v.get("downTotal")) {
        let live = (u.as_u64().unwrap_or(0), d.as_u64().unwrap_or(0));
        st.totals = st.advance_totals(live);
        persist_totals_throttled(api, st);
    }
}

/// 累计流量经 mihomo /storage 落盘：5s 节流写一次，退出时再补一次。
const TOTALS_KEY: &str = "mtui-totals";

fn totals_snapshot(st: &AppState) -> Value {
    json!({
        "base_up": st.totals_base.0,
        "base_down": st.totals_base.1,
        "live_up": st.totals_prev.map_or(0, |p| p.0),
        "live_down": st.totals_prev.map_or(0, |p| p.1),
    })
}

fn persist_totals_throttled(api: &Api, st: &mut AppState) {
    let now = Instant::now();
    if st
        .totals_last_write
        .is_some_and(|t| now.duration_since(t) < Duration::from_secs(5))
    {
        return;
    }
    st.totals_last_write = Some(now);
    let body = totals_snapshot(st);
    let api = api.clone();
    tokio::spawn(async move {
        let _ = api.put_storage(TOTALS_KEY, body).await;
    });
}

/// 启动时恢复基线：base + 上次 live；mihomo 计数器若已回退由 advance_totals 折基线。
async fn restore_totals(api: Api, state: Shared) {
    let v = match api.get_storage(TOTALS_KEY).await {
        Ok(v) => v,
        Err(_) => return,
    };
    if v.is_null() {
        return;
    }
    let base = (
        v.get("base_up").and_then(Value::as_u64).unwrap_or(0),
        v.get("base_down").and_then(Value::as_u64).unwrap_or(0),
    );
    let live = (
        v.get("live_up").and_then(Value::as_u64).unwrap_or(0),
        v.get("live_down").and_then(Value::as_u64).unwrap_or(0),
    );
    let mut st = state.lock().unwrap();
    st.totals_base = base;
    st.totals_prev = Some(live);
    st.totals = (base.0 + live.0, base.1 + live.1);
}

fn handle_connections(st: &mut AppState, v: &Value, _api: &Api, _state: &Shared) {
    st.conn_totals = (
        v.get("downloadTotal").and_then(Value::as_u64).unwrap_or(0),
        v.get("uploadTotal").and_then(Value::as_u64).unwrap_or(0),
    );
    st.mem_used = v.get("memory").and_then(Value::as_u64).unwrap_or(0);
    let mut out = Vec::new();
    if let Some(list) = v.get("connections").and_then(Value::as_array) {
        for c in list {
            let meta = c.get("metadata").cloned().unwrap_or(Value::Null);
            let host = meta
                .get("host")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| meta.get("destinationIP").and_then(Value::as_str))
                .unwrap_or("?");
            out.push(ConnItem {
                id: c
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                host: host.to_string(),
                process: meta
                    .get("process")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                rule: c
                    .get("rule")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                chains: c
                    .get("chains")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
                upload: c.get("upload").and_then(Value::as_u64).unwrap_or(0),
                download: c.get("download").and_then(Value::as_u64).unwrap_or(0),
                start: c
                    .get("start")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            });
        }
    }
    st.conn_sel = st.conn_sel.min(out.len().saturating_sub(1));
    st.conns = out;
}

fn handle_logs(st: &mut AppState, v: &Value, _api: &Api, _state: &Shared) {
    let level = LogLevel::parse(v.get("type").and_then(Value::as_str).unwrap_or("info"));
    let text = v
        .get("payload")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    st.logs.push(LogEntry { level, text });
}

/// 三路 WS 通用骨架：连接 → 消费消息 → 断线指数退避（1s→30s），
/// 断线期间 stale[slot] = true，数据不清空。
async fn stream_task(
    api: Api,
    state: Shared,
    slot: usize,
    path: &'static str,
    extra: Vec<(&'static str, String)>,
    handler: fn(&mut AppState, &Value, &Api, &Shared),
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        let url = api.ws_url(path, &extra);
        let conn = tokio_tungstenite::connect_async(&url).await;
        let mut ws = match conn {
            Ok((ws, _)) => {
                {
                    let mut st = state.lock().unwrap();
                    st.stale[slot] = false;
                }
                backoff = Duration::from_secs(1);
                ws
            }
            Err(e) => {
                {
                    let mut st = state.lock().unwrap();
                    st.stale[slot] = true;
                    st.push_error(format!("{path} 流连接失败: {e}"));
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
                continue;
            }
        };
        while let Some(msg) = ws.next().await {
            match msg {
                Ok(Message::Text(t)) => {
                    let text = t.as_str();
                    match serde_json::from_str::<Value>(text) {
                        Ok(v) => {
                            let mut st = state.lock().unwrap();
                            handler(&mut st, &v, &api, &state);
                        }
                        Err(e) => {
                            let mut st = state.lock().unwrap();
                            st.push_error(format!("{path} 消息解析失败: {e}"));
                        }
                    }
                }
                Ok(Message::Close(_)) | Err(_) => break,
                Ok(_) => {}
            }
        }
        // 流结束（对端关闭 / 读错误）一律按断线处理
        {
            let mut st = state.lock().unwrap();
            st.stale[slot] = true;
            st.push_error(format!("{path} 流断开，重连中"));
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

// ---- UI 主循环 ----

async fn run_ui(api: Api, state: Shared) -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = std::io::stdout();
    execute!(stdout, EnterAlternateScreen, cursor::Hide)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let result = event_loop(&mut terminal, api.clone(), state.clone()).await;
    let snap = {
        let st = state.lock().unwrap();
        totals_snapshot(&st)
    };
    let _ = tokio::time::timeout(Duration::from_secs(3), api.put_storage(TOTALS_KEY, snap)).await;
    execute!(terminal.backend_mut(), LeaveAlternateScreen, cursor::Show)?;
    terminal.backend_mut().flush()?;
    disable_raw_mode()?;
    result
}

async fn event_loop(terminal: &mut DefaultTerminal, api: Api, state: Shared) -> Result<()> {
    loop {
        terminal.draw(|f: &mut Frame| {
            let mut st = state.lock().unwrap();
            views::render(f, &mut st);
        })?;
        if crossterm::event::poll(Duration::from_millis(250))?
            && let crossterm::event::Event::Key(k) = crossterm::event::read()?
            && matches!(k.kind, KeyEventKind::Press | KeyEventKind::Repeat)
            && handle_key(terminal, &api, &state, k)?
        {
            return Ok(());
        }
    }
}

fn handle_key(
    terminal: &mut DefaultTerminal,
    api: &Api,
    state: &Shared,
    k: KeyEvent,
) -> Result<bool> {
    // 帮助浮层：任意键关闭
    if state.lock().unwrap().help {
        state.lock().unwrap().help = false;
        return Ok(false);
    }
    if let Some(g) = keys::global_key(k.code) {
        match g {
            keys::GlobalKey::Quit => return Ok(true),
            keys::GlobalKey::Help => {
                state.lock().unwrap().help = true;
                return Ok(false);
            }
            keys::GlobalKey::View(n) => {
                state.lock().unwrap().view = n;
                return Ok(false);
            }
            keys::GlobalKey::NextView => {
                let mut st = state.lock().unwrap();
                st.view = keys::shift(st.view, 1, 5);
                return Ok(false);
            }
            keys::GlobalKey::PrevView => {
                let mut st = state.lock().unwrap();
                st.view = keys::shift(st.view, -1, 5);
                return Ok(false);
            }
        }
    }
    // 确认浮层：y/Enter 确认，n/Esc 取消，其余吞掉
    let confirm = state.lock().unwrap().confirm;
    if let Some(c) = confirm {
        match k.code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                state.lock().unwrap().confirm = None;
                run_confirm(api.clone(), state.clone(), c);
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                state.lock().unwrap().confirm = None;
            }
            _ => {}
        }
        return Ok(false);
    }

    let mut st = state.lock().unwrap();
    match st.view {
        1 => proxies_key(&mut st, k.code, api, state),
        2 => connections_key(&mut st, k.code, api, state),
        3 => logs_key(&mut st, k.code),
        4 => config_key(&mut st, k.code, api, state, terminal),
        _ => {}
    }
    Ok(false)
}

// ---- Proxies 按键 ----

fn proxies_key(st: &mut AppState, code: KeyCode, api: &Api, state: &Shared) {
    let api = api.clone();
    let state = state.clone();
    let group_count = st.groups.len();
    let member_count = st.selected_group().map_or(0, |g| g.all.len());
    match code {
        KeyCode::Left | KeyCode::Char('h') => st.member_focus = false,
        KeyCode::Right | KeyCode::Char('l') => st.member_focus = true,
        KeyCode::Up | KeyCode::Char('k') => {
            if st.member_focus {
                st.member_sel = st.member_sel.saturating_sub(1);
            } else {
                st.group_sel = st.group_sel.saturating_sub(1);
                st.member_sel = 0;
            }
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if st.member_focus {
                st.member_sel = (st.member_sel + 1).min(member_count.saturating_sub(1));
            } else {
                st.group_sel = (st.group_sel + 1).min(group_count.saturating_sub(1));
                st.member_sel = 0;
            }
        }
        KeyCode::PageUp | KeyCode::Home => {
            if st.member_focus {
                st.member_sel = st.member_sel.saturating_sub(10);
            } else {
                st.group_sel = if code == KeyCode::Home {
                    0
                } else {
                    st.group_sel.saturating_sub(10)
                };
                st.member_sel = 0;
            }
        }
        KeyCode::PageDown | KeyCode::End => {
            if st.member_focus {
                st.member_sel = (st.member_sel + 10).min(member_count.saturating_sub(1));
            } else {
                st.group_sel = if code == KeyCode::End {
                    group_count.saturating_sub(1)
                } else {
                    (st.group_sel + 10).min(group_count.saturating_sub(1))
                };
                st.member_sel = 0;
            }
        }
        KeyCode::Char('g') => {
            if st.member_focus {
                st.member_sel = 0;
            } else {
                st.group_sel = 0;
                st.member_sel = 0;
            }
        }
        KeyCode::Char('G') => {
            if st.member_focus {
                st.member_sel = member_count.saturating_sub(1);
            } else {
                st.group_sel = group_count.saturating_sub(1);
                st.member_sel = 0;
            }
        }
        KeyCode::Char('c') => {
            if st.test_total > 0 {
                st.test_cancel.store(true, Ordering::Relaxed);
                st.set_status("取消整组测速…", false);
            }
        }
        KeyCode::Enter | KeyCode::Char(' ') => {
            if !st.member_focus {
                st.member_focus = true;
            } else if let Some(g) = st.selected_group()
                && let Some(node) = g.all.get(st.member_sel)
            {
                let (node, group) = (node.clone(), g.name.clone());
                select_node(api.clone(), state.clone(), group, node);
            }
        }
        KeyCode::Char('t') => {
            if let Some(node) = st.selected_group().and_then(|g| g.all.get(st.member_sel)) {
                let node = node.clone();
                let provider = provider_for_node(&st.providers, &node).map(str::to_string);
                test_one(api.clone(), state.clone(), node, provider);
            }
        }
        KeyCode::Char('T') => {
            if let Some(g) = st.selected_group() {
                let name = g.name.clone();
                let pairs: Vec<(Option<String>, String)> = g
                    .all
                    .iter()
                    .map(|n| {
                        (
                            provider_for_node(&st.providers, n).map(str::to_string),
                            n.clone(),
                        )
                    })
                    .collect();
                let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
                st.test_cancel = cancel.clone();
                st.test_done = 0;
                st.test_total = pairs.len();
                st.set_status(
                    format!("{name} 整组测速 0/{}（c 取消）", pairs.len()),
                    false,
                );
                test_group(api.clone(), state.clone(), name, pairs, cancel);
            }
        }
        KeyCode::Char('d') => {
            if let Some(g) = st.selected_group() {
                let name = g.name.clone();
                tokio::spawn(async move {
                    let r = api.unfixed(&name).await;
                    let mut st = state.lock().unwrap();
                    match r {
                        Ok(_) => st.set_status(format!("已清除 {name} 的 fixed 选择"), false),
                        Err(e) => st.push_error(format!("清除 fixed 失败: {e}")),
                    }
                });
            }
        }
        KeyCode::Char('R') => {
            if let Some(g) = st.selected_group() {
                let name = g.name.clone();
                refresh_group(api.clone(), state.clone(), name);
            }
        }
        _ => {}
    }
}

// ---- 其余视图按键 ----

fn connections_key(st: &mut AppState, code: KeyCode, api: &Api, state: &Shared) {
    let api = api.clone();
    let state = state.clone();
    let n = st.conns.len();
    match code {
        KeyCode::Up | KeyCode::Char('k') => st.conn_sel = st.conn_sel.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => {
            st.conn_sel = (st.conn_sel + 1).min(n.saturating_sub(1))
        }
        KeyCode::PageUp | KeyCode::Home => {
            st.conn_sel = if code == KeyCode::Home {
                0
            } else {
                st.conn_sel.saturating_sub(10)
            }
        }
        KeyCode::PageDown | KeyCode::End => {
            st.conn_sel = (st.conn_sel + 10).min(n.saturating_sub(1))
        }
        KeyCode::Char('g') => st.conn_sel = 0,
        KeyCode::Char('G') => st.conn_sel = n.saturating_sub(1),
        KeyCode::Char('x') => {
            if let Some(c) = st.conns.get(st.conn_sel) {
                let id = c.id.clone();
                tokio::spawn(async move {
                    let r = api.close_conn(&id).await;
                    let mut st = state.lock().unwrap();
                    match r {
                        Ok(_) => st.set_status("已关闭连接", false),
                        Err(e) => st.push_error(format!("关闭连接失败: {e}")),
                    }
                });
            }
        }
        KeyCode::Char('X') => st.confirm = Some(Confirm::CloseAllConns),
        _ => {}
    }
}

fn logs_key(st: &mut AppState, code: KeyCode) {
    match code {
        KeyCode::Char('f') => st.log_filter = st.log_filter.cycle(),
        KeyCode::Up => {
            let max = views::log_max_scroll(st);
            st.log_scroll = (st.log_scroll + 1).min(max);
        }
        KeyCode::Down => st.log_scroll = st.log_scroll.saturating_sub(1),
        KeyCode::Home => st.log_scroll = 0,
        _ => {}
    }
}

fn config_key(
    st: &mut AppState,
    code: KeyCode,
    api: &Api,
    state: &Shared,
    terminal: &mut DefaultTerminal,
) {
    let api = api.clone();
    let state = state.clone();
    match code {
        KeyCode::Char('r') | KeyCode::Char('g') | KeyCode::Char('d') => {
            let mode = match code {
                KeyCode::Char('r') => "rule",
                KeyCode::Char('g') => "global",
                _ => "direct",
            };
            patch_configs(
                api.clone(),
                state.clone(),
                json!({ "mode": mode }),
                format!("mode → {mode}"),
            );
        }
        KeyCode::Char('l') => {
            let cur = st.log_level().to_string();
            let idx = LOG_LEVELS.iter().position(|l| *l == cur).unwrap_or(0);
            let next = LOG_LEVELS[(idx + 1) % LOG_LEVELS.len()];
            patch_configs(
                api.clone(),
                state.clone(),
                json!({ "log-level": next }),
                format!("log-level → {next}"),
            );
        }
        KeyCode::Char('u') => {
            let names: Vec<String> = st.providers.iter().map(|p| p.name.clone()).collect();
            tokio::spawn(async move {
                let mut ok = 0;
                let mut errs = Vec::new();
                for p in &names {
                    match api.provider_update(p).await {
                        Ok(_) => ok += 1,
                        Err(e) => errs.push(format!("{p}: {e}")),
                    }
                }
                let mut st = state.lock().unwrap();
                if errs.is_empty() {
                    st.set_status(format!("已刷新 {ok} 个订阅"), false);
                } else {
                    st.push_error(format!(
                        "订阅刷新 {ok}/{} 成功；{}",
                        names.len(),
                        errs.join("; ")
                    ));
                }
            });
        }
        KeyCode::Char('D') => {
            tokio::spawn(async move {
                let r = api.flush_dns().await;
                let mut st = state.lock().unwrap();
                match r {
                    Ok(_) => st.set_status("DNS 缓存已清空", false),
                    Err(e) => st.push_error(format!("flush DNS 失败: {e}")),
                }
            });
        }
        KeyCode::Char('F') => {
            tokio::spawn(async move {
                let r = api.flush_fakeip().await;
                let mut st = state.lock().unwrap();
                match r {
                    Ok(_) => st.set_status("fake-ip 缓存已清空", false),
                    Err(e) => st.push_error(format!("flush fake-ip 失败: {e}")),
                }
            });
        }
        KeyCode::Char('R') => st.confirm = Some(Confirm::ReloadConfig),
        KeyCode::Char('E') => {
            let path = st.cfg.mihomo_config_path();
            if !path.exists() {
                st.set_status(format!("配置文件不存在: {}", path.display()), true);
            } else {
                // 持有借用期间直接写状态：open_editor 阻塞期间不再碰 state 锁，
                // 避免同线程二次加锁死锁
                match open_editor(terminal, &path) {
                    Ok(()) => st.set_status("编辑器已返回（保存与否不自动 reload）", false),
                    Err(e) => st.push_error(format!("编辑器: {e}")),
                }
            }
        }
        _ => {}
    }
}

fn patch_configs(api: Api, state: Shared, patch: Value, label: String) {
    let merge = patch.as_object().cloned().unwrap_or_default();
    tokio::spawn(async move {
        let r = api.patch_configs(patch).await;
        let mut st = state.lock().unwrap();
        match r {
            Ok(_) => {
                if let Some(obj) = st.configs.as_mut().and_then(Value::as_object_mut) {
                    for (k, v) in merge {
                        obj.insert(k, v);
                    }
                }
                st.set_status(format!("{label}（内存态，重启丢）"), false);
            }
            Err(e) => st.push_error(format!("{label} 失败: {e}")),
        }
    });
}

fn run_confirm(api: Api, state: Shared, c: Confirm) {
    match c {
        Confirm::CloseAllConns => {
            tokio::spawn(async move {
                let r = api.close_all_conn().await;
                let mut st = state.lock().unwrap();
                match r {
                    Ok(_) => st.set_status("已关闭全部连接", false),
                    Err(e) => st.push_error(format!("关闭全部连接失败: {e}")),
                }
            });
        }
        Confirm::ReloadConfig => {
            tokio::spawn(async move {
                let r = api.reload_config().await;
                let mut st = state.lock().unwrap();
                match r {
                    Ok(_) => st.set_status("配置已重载（文件 → 内存热切换）", false),
                    Err(e) => st.push_error(format!("重载失败: {e}")),
                }
            });
        }
    }
}

// ---- 异步动作 ----

fn select_node(api: Api, state: Shared, group: String, node: String) {
    tokio::spawn(async move {
        let r = api.select(&group, &node).await;
        let mut st = state.lock().unwrap();
        match r {
            Ok(_) => st.set_status(format!("已切换 {group} → {node}"), false),
            Err(e) => st.push_error(format!("切换失败: {e}")),
        }
    });
}

fn test_one(api: Api, state: Shared, node: String, provider: Option<String>) {
    tokio::spawn(async move {
        // 坑 1：provider 内节点走 providers 路由，内建节点才走 /proxies/{n}/delay
        let r = match &provider {
            Some(p) => api.provider_node_delay(p, &node).await,
            None => api.proxy_delay(&node).await,
        };
        let mut st = state.lock().unwrap();
        match r {
            Ok(v) => match v.get("delay").and_then(Value::as_u64) {
                Some(ms) => {
                    st.delays.insert(node.clone(), ms);
                    st.set_status(format!("{node}: {ms} ms"), false);
                }
                None => st.push_error(format!("{node}: 测速响应异常 {v}")),
            },
            Err(e) => st.push_error(format!("{node} 测速失败: {e}")),
        }
    });
}

/// 整组测速：客户端 8 并发逐员拉延迟（服务端 /group/delay 是串行的，
/// 百成员组会挂几分钟无反馈），带进度与 c 取消。
/// 整组测速：调用方（持锁线程）已算好 pairs 与取消开关；这里只 spawn。
fn test_group(
    api: Api,
    state: Shared,
    name: String,
    pairs: Vec<(Option<String>, String)>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
) {
    let total = pairs.len();
    tokio::spawn(async move {
        let done = Arc::new(AtomicUsize::new(0));
        let results = futures::stream::iter(pairs)
            .map(|(provider, node)| {
                let api = api.clone();
                let cancel = cancel.clone();
                let done = done.clone();
                let state = state.clone();
                let name = name.clone();
                async move {
                    let ms = if cancel.load(Ordering::Relaxed) {
                        None
                    } else {
                        let r = match &provider {
                            Some(p) => api.provider_node_delay(p, &node).await,
                            None => api.proxy_delay(&node).await,
                        };
                        r.ok().and_then(|v| v.get("delay").and_then(Value::as_u64))
                    };
                    let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if d.is_multiple_of(10) || d == total {
                        let mut st = state.lock().unwrap();
                        st.test_done = d;
                        st.set_status(format!("{name} 整组测速 {d}/{total}（c 取消）"), false);
                    }
                    (node, ms)
                }
            })
            .buffer_unordered(8)
            .collect::<Vec<_>>()
            .await;
        let mut st = state.lock().unwrap();
        let mut ok = 0;
        for (node, ms) in results {
            if let Some(ms) = ms {
                st.delays.insert(node, ms);
                ok += 1;
            }
        }
        st.test_done = st.test_total;
        st.set_status(format!("{name} 整组测速完成：{ok}/{total} 有延迟"), false);
    });
}

fn refresh_group(api: Api, state: Shared, name: String) {
    tokio::spawn(async move {
        let r = api.group(&name).await;
        let mut st = state.lock().unwrap();
        match r {
            Ok(v) => {
                let all = v.get("all").and_then(Value::as_array).cloned();
                match all {
                    Some(all) => {
                        if let Some(g) = st.groups.iter_mut().find(|g| g.name == name) {
                            g.all = all
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect();
                            g.now = v.get("now").and_then(Value::as_str).map(str::to_string);
                            let n = g.all.len();
                            st.set_status(format!("已刷新 {name} 成员表（{n} 员）"), false);
                        } else {
                            st.push_error(format!("刷新 {name} 失败：组不在列表"));
                        }
                    }
                    None => st.push_error(format!("刷新 {name} 失败：响应缺 all")),
                }
            }
            Err(e) => st.push_error(format!("刷新 {name} 失败: {e}")),
        }
    });
}

fn open_editor(terminal: &mut DefaultTerminal, path: &std::path::Path) -> Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen, cursor::Show)?;
    terminal.backend_mut().flush()?;
    let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".to_string());
    let status = std::process::Command::new(&editor).arg(path).status();
    execute!(terminal.backend_mut(), EnterAlternateScreen, cursor::Hide)?;
    terminal.backend_mut().flush()?;
    enable_raw_mode()?;
    terminal.clear()?;
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(anyhow::anyhow!("{editor} 退出码 {s}")),
        Err(e) => Err(anyhow::anyhow!("启动编辑器失败: {e}")),
    }
}
