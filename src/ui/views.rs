use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Clear, List, ListItem, ListState, Paragraph, Row, Table, TableState, Wrap,
};

use super::keys::VIEW_NAMES;
use super::widgets::{column_chart, human_bytes, human_rate, level_style};
use crate::state::AppState;

pub fn render(f: &mut Frame, st: &mut AppState) {
    let area = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(area);
    match st.view {
        1 => proxies(f, chunks[0], st),
        2 => connections(f, chunks[0], st),
        3 => logs(f, chunks[0], st),
        4 => config(f, chunks[0], st),
        _ => dashboard(f, chunks[0], st),
    }
    status_bar(f, chunks[1], st);
    if st.confirm.is_some() {
        confirm_popup(f, st);
    }
    if st.help {
        help_popup(f);
    }
}

fn title(view: usize, extra: &str) -> String {
    format!(" {} {} · {}", view + 1, VIEW_NAMES[view], extra)
}

// ---- Dashboard ----

fn dashboard(f: &mut Frame, area: Rect, st: &AppState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(5), Constraint::Length(8)])
        .split(area);
    let up: Vec<u64> = st.traffic.iter().map(|s| s.up).collect();
    let down: Vec<u64> = st.traffic.iter().map(|s| s.down).collect();
    let block = Block::default()
        .title(title(0, "实时速率（60 点）"))
        .borders(Borders::ALL);
    let inner = block.inner(chunks[0]);
    f.render_widget(block, chunks[0]);
    if inner.height >= 4 {
        // 上/下两条峰值标签 + 各自铺满的柱状图，共占 inner 全高
        let w = inner.width as usize;
        let h = inner.height as usize;
        let chart_h = (h - 2) / 2;
        let mut lines: Vec<Line> = Vec::with_capacity(h);
        let up_peak = human_rate(up.iter().copied().max().unwrap_or(0));
        let down_peak = human_rate(down.iter().copied().max().unwrap_or(0));
        lines.push(Line::from(Span::styled(
            format!("↑ 峰值 {up_peak}"),
            Style::default().fg(Color::LightBlue),
        )));
        for row in column_chart(&up, w, chart_h) {
            lines.push(Line::from(Span::styled(
                row,
                Style::default().fg(Color::LightBlue),
            )));
        }
        lines.push(Line::from(Span::styled(
            format!("↓ 峰值 {down_peak}"),
            Style::default().fg(Color::Green),
        )));
        for row in column_chart(&down, w, h - 2 - chart_h) {
            lines.push(Line::from(Span::styled(
                row,
                Style::default().fg(Color::Green),
            )));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }
    let stale = st.stale[0];
    let stats = [
        kv("累计上行", human_bytes(st.totals.0)),
        kv("累计下行", human_bytes(st.totals.1)),
        kv("内存 inuse", human_bytes(st.mem_used)),
        kv("版本", st.version.as_deref().unwrap_or("—")),
        kv("mode", st.mode()),
        kv("策略组", st.groups.len().to_string()),
    ];
    let mut lines: Vec<Line> = stats
        .chunks(3)
        .map(|row| {
            let mut spans = Vec::new();
            for (i, (k, v)) in row.iter().enumerate() {
                if i > 0 {
                    spans.push(Span::raw("    "));
                }
                spans.push(Span::styled(
                    format!("{k}: "),
                    Style::default().fg(Color::DarkGray),
                ));
                spans.push(Span::styled(
                    v.to_string(),
                    Style::default().add_modifier(Modifier::BOLD),
                ));
            }
            Line::from(spans)
        })
        .collect();
    if stale {
        lines.push(Line::from(Span::styled(
            "流量流重连中（数据为断线前残留）",
            Style::default().fg(Color::Yellow),
        )));
    }
    f.render_widget(
        Paragraph::new(lines).block(Block::default().title(" 概览 ").borders(Borders::ALL)),
        chunks[1],
    );
}

fn kv(k: &str, v: impl Into<String>) -> (String, String) {
    (k.to_string(), v.into())
}

// ---- Proxies ----

fn proxies(f: &mut Frame, area: Rect, st: &mut AppState) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
        .split(area);
    let gblock = Block::default()
        .title(title(1, "策略组（← → 换列）"))
        .borders(Borders::ALL)
        .border_style(if st.member_focus {
            Style::default()
        } else {
            Style::default().fg(Color::Yellow)
        });
    let ginner = gblock.inner(cols[0]);
    f.render_widget(gblock, cols[0]);
    let gh = ginner.height as usize;
    keep_visible(st.group_sel, &mut st.group_offset, gh, st.groups.len());
    let items: Vec<ListItem> = st
        .groups
        .iter()
        .skip(st.group_offset)
        .take(gh)
        .map(|g| {
            let now = g.now.as_deref().unwrap_or("—");
            ListItem::new(format!(
                "{} · {} · now: {} · {}员",
                g.name,
                g.ptype,
                now,
                g.all.len()
            ))
        })
        .collect();
    let mut gstate = ListState::default();
    gstate.select(Some(st.group_sel.saturating_sub(st.group_offset)));
    f.render_stateful_widget(
        List::new(items)
            .highlight_style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
                    .bg(Color::DarkGray),
            )
            .highlight_symbol("▶ "),
        ginner,
        &mut gstate,
    );

    let mblock = Block::default()
        .title(title(
            1,
            match st.member_focus {
                true => "成员（Enter 切换 · t 测速）",
                false => "成员",
            },
        ))
        .borders(Borders::ALL)
        .border_style(if st.member_focus {
            Style::default().fg(Color::Yellow)
        } else {
            Style::default()
        });
    let minner = mblock.inner(cols[1]);
    f.render_widget(mblock, cols[1]);
    let mh = minner.height as usize;
    let member_count = st.selected_group().map_or(0, |g| g.all.len());
    keep_visible(st.member_sel, &mut st.member_offset, mh, member_count);
    let Some(group) = st.selected_group() else {
        return;
    };
    let items: Vec<ListItem> = group
        .all
        .iter()
        .enumerate()
        .skip(st.member_offset)
        .take(mh)
        .map(|(idx, node)| {
            let delay = st
                .delays
                .get(node)
                .map(|ms| format!("{ms} ms"))
                .unwrap_or_else(|| "—".to_string());
            let alive = match st.node_alive(node) {
                Some(true) => "✓",
                Some(false) => "✗",
                None => "?",
            };
            let mark = if st.member_sel == idx { "▶ " } else { "  " };
            let current = group.now.as_deref() == Some(node.as_str());
            let style = if current {
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let line = Line::from(vec![
                Span::raw(mark),
                Span::styled(node.clone(), style),
                Span::raw(format!("  {delay:>8}  {alive}")),
            ]);
            let line = if st.member_sel == idx {
                line.style(Style::default().bg(Color::DarkGray))
            } else {
                line
            };
            ListItem::new(line)
        })
        .collect();
    f.render_widget(List::new(items), minner);
}

/// 把视口偏移调到选中项可见，并夹在 [0, len-h]。
fn keep_visible(sel: usize, off: &mut usize, h: usize, len: usize) {
    let h = h.max(1);
    if sel < *off {
        *off = sel;
    } else if sel + 1 >= *off + h {
        *off = sel + 1 - h;
    }
    *off = (*off).min(len.saturating_sub(h));
}

// ---- Connections ----

fn connections(f: &mut Frame, area: Rect, st: &mut AppState) {
    let block = Block::default()
        .title(title(2, "连接（x 关选中 · X 关全部）"))
        .borders(Borders::ALL);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let header = Row::new(["主机", "进程", "规则", "链路", "上行", "下载", "开始"])
        .style(Style::default().add_modifier(Modifier::BOLD));
    let visible = inner.height.saturating_sub(2) as usize;
    keep_visible(st.conn_sel, &mut st.conn_offset, visible, st.conns.len());
    let rows: Vec<Row> = st
        .conns
        .iter()
        .skip(st.conn_offset)
        .take(visible)
        .map(|c| {
            Row::new([
                c.host.clone(),
                c.process.clone(),
                c.rule.clone(),
                c.chains.join(" → "),
                human_bytes(c.upload),
                human_bytes(c.download),
                short_start(&c.start),
            ])
        })
        .collect();
    let widths = [
        Constraint::Percentage(26),
        Constraint::Percentage(10),
        Constraint::Percentage(14),
        Constraint::Percentage(26),
        Constraint::Percentage(8),
        Constraint::Percentage(8),
        Constraint::Percentage(8),
    ];
    let mut state = TableState::default();
    if !st.conns.is_empty() {
        state.select(Some(st.conn_sel.saturating_sub(st.conn_offset)));
    }
    f.render_stateful_widget(
        Table::new(rows, widths)
            .header(header)
            .column_spacing(1)
            .row_highlight_style(Style::default().bg(Color::DarkGray)),
        inner,
        &mut state,
    );
}

fn short_start(s: &str) -> String {
    // "2026-12-17T15:22:23.543+08:00" → "12-17 15:22:23"
    let b = s.as_bytes();
    if b.len() >= 19 {
        format!("{} {}", &s[5..16], &s[11..19])
    } else {
        s.to_string()
    }
}

// ---- Logs ----

fn logs(f: &mut Frame, area: Rect, st: &AppState) {
    let block = Block::default()
        .title(title(
            3,
            &format!("过滤: {}（f 切换）", st.log_filter.label()),
        ))
        .borders(Borders::ALL);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let entries: Vec<_> = st
        .logs
        .iter()
        .filter(|e| st.log_filter.matches(e.level))
        .collect();
    let height = inner.height as usize;
    let end = entries.len().saturating_sub(st.log_scroll);
    let start = end.saturating_sub(height);
    let lines: Vec<Line> = entries[start..end]
        .iter()
        .map(|e| {
            Line::from(vec![
                Span::styled(format!("[{}] ", e.level.label()), level_style(e.level)),
                Span::raw(e.text.clone()),
            ])
        })
        .collect();
    let footer = if st.stale[2] {
        Line::from(Span::styled(
            " 日志流重连中",
            Style::default().fg(Color::Yellow),
        ))
    } else {
        Line::from(Span::styled(
            format!(" 共 {} 条", entries.len()),
            Style::default().fg(Color::DarkGray),
        ))
    };
    let mut all = lines;
    all.push(footer);
    f.render_widget(Paragraph::new(all).wrap(Wrap { trim: false }), inner);
}

// ---- Config ----

fn cfg_val(st: &AppState, key: &str) -> String {
    st.configs
        .as_ref()
        .and_then(|v| v.get(key))
        .map(|v| match v {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_else(|| "—".to_string())
}

fn config(f: &mut Frame, area: Rect, st: &AppState) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);
    let tun_enable = st
        .configs
        .as_ref()
        .and_then(|v| v.get("tun"))
        .and_then(|t| t.get("enable"))
        .and_then(serde_json::Value::as_bool);
    let left = vec![
        heading("当前 /configs"),
        kv_line("mode", st.mode()),
        kv_line("log-level", st.log_level()),
        kv_line("allow-lan", &cfg_val(st, "allow-lan")),
        kv_line("mixed-port", &cfg_val(st, "mixed-port")),
        kv_line(
            "tun.enable",
            &tun_enable
                .map(|b| b.to_string())
                .unwrap_or_else(|| "—".into()),
        ),
        Line::from(""),
        Line::from(Span::styled(
            "注意：r/g/d/l 走 PATCH /configs，仅内存态，重启丢；",
            Style::default().fg(Color::Yellow),
        )),
        Line::from(Span::styled(
            "R 重载 = 文件 → 内存热切换（等价 SIGHUP）。",
            Style::default().fg(Color::Yellow),
        )),
    ];
    let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".to_string());
    let right = vec![
        heading("运行时操作"),
        Line::from(" r / g / d   mode → rule / global / direct"),
        Line::from(" l           循环 log-level（PATCH）"),
        Line::from(" u           刷新全部订阅（逐个 provider update）"),
        Line::from(" D / F       flush DNS / fake-ip 缓存"),
        Line::from(" R           reload 配置（二次确认）"),
        Line::from(" E           $EDITOR 打开 mihomo 配置文件"),
        Line::from(""),
        Line::from(Span::styled(
            format!(" mihomo 配置: {}", st.cfg.mihomo_config_path().display()),
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            format!(" $EDITOR: {editor}"),
            Style::default().fg(Color::DarkGray),
        )),
    ];
    f.render_widget(
        Paragraph::new(left).block(
            Block::default()
                .title(title(4, "配置"))
                .borders(Borders::ALL),
        ),
        cols[0],
    );
    f.render_widget(
        Paragraph::new(right).block(Block::default().title(" 按键 ").borders(Borders::ALL)),
        cols[1],
    );
}

fn heading(s: &str) -> Line<'static> {
    Line::from(Span::styled(
        s.to_string(),
        Style::default().add_modifier(Modifier::BOLD),
    ))
}

fn kv_line(k: &str, v: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!(" {k}: "), Style::default().fg(Color::DarkGray)),
        Span::styled(v.to_string(), Style::default().add_modifier(Modifier::BOLD)),
    ])
}

// ---- 状态栏 / 弹层 ----

fn status_bar(f: &mut Frame, area: Rect, st: &AppState) {
    let mut spans = vec![Span::styled(
        format!(" {} ", st.cfg.api),
        Style::default().fg(Color::DarkGray),
    )];
    let mut push = |s: String, style: Style| {
        spans.push(Span::styled(" · ", Style::default().fg(Color::DarkGray)));
        spans.push(Span::styled(s, style));
    };
    // 定宽槽位：字段内容变化不推动后续字段移位
    push(format!("mode {:<6}", st.mode()), Style::default());
    push(format!("{:>4} 连接", st.conns.len()), Style::default());
    let rate = st.traffic.last();
    push(
        format!(
            "↑{:>10} ↓{:>10}",
            human_rate(rate.map_or(0, |s| s.up)),
            human_rate(rate.map_or(0, |s| s.down))
        ),
        Style::default(),
    );
    let stale_names = ["流量", "连接", "日志"];
    for (i, name) in stale_names.iter().enumerate() {
        if st.stale[i] {
            push(format!("⟳{name}重连"), Style::default().fg(Color::Yellow));
        }
    }
    let msg = if !st.status.is_empty() {
        Some((st.status.clone(), st.status_err))
    } else {
        st.last_error().map(|e| (e.to_string(), true))
    };
    if let Some((msg, err)) = msg {
        let style = if err {
            Style::default().fg(Color::Red)
        } else {
            Style::default().fg(Color::Green)
        };
        spans.push(Span::styled(format!("  {msg}"), style));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn popup_rect(area: Rect, w: u16, h: u16) -> Rect {
    Rect {
        x: area.x + area.width.saturating_sub(w) / 2,
        y: area.y + area.height.saturating_sub(h) / 2,
        width: w.min(area.width),
        height: h.min(area.height),
    }
}

fn popup(f: &mut Frame, title: &str, lines: Vec<Line<'static>>) {
    let area = popup_rect(f.area(), 72, lines.len() as u16 + 4);
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .title(format!(" {title} "))
                    .borders(Borders::ALL)
                    .style(Style::default().bg(Color::Black)),
            )
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn confirm_popup(f: &mut Frame, st: &AppState) {
    let prompt = st.confirm.map_or("", |c| c.prompt());
    popup(
        f,
        "确认",
        vec![
            Line::from(format!(" {prompt}")),
            Line::from(Span::styled(
                " y/Enter 确认 · n/Esc 取消",
                Style::default().fg(Color::DarkGray),
            )),
        ],
    );
}

fn help_popup(f: &mut Frame) {
    let keys = [
        ("全局", "1–5 切视图 · Tab/Shift+Tab 循环 · ? 帮助 · q 退出"),
        (
            "Proxies",
            "← → 切列 · ↑↓ 移动 · PgUp/PgDn/g/G 翻页 · Enter/Space 切节点 · t 单点测速 · T 整组测速（c 取消） · d 清 fixed · R 刷新组",
        ),
        ("Connections", "↑↓ 移动 · x 关选中 · X 关全部"),
        ("Logs", "↑↓ 滚动（0 = 跟随最新） · f 循环过滤"),
        (
            "Config",
            "r/g/d mode · l log-level · u 刷新订阅 · D/F flush · R reload · E 编辑器",
        ),
        (
            "说明",
            "PATCH /configs 仅内存态；R reload 为文件→内存热切换；订阅节点测速走 providers 路由",
        ),
    ];
    let lines: Vec<Line> = keys
        .iter()
        .map(|(k, v)| {
            Line::from(vec![
                Span::styled(format!(" {k:<12}"), Style::default().fg(Color::Cyan)),
                Span::raw(v.to_string()),
            ])
        })
        .collect();
    popup(f, "帮助（任意键关闭）", lines);
}

/// 供 ui::mod 在日志视图判断是否可滚动。
pub fn log_max_scroll(st: &AppState) -> usize {
    st.logs.len().saturating_sub(1)
}
