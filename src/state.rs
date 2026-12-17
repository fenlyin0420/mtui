use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use serde_json::Value;

use crate::config::Config;

pub const TRAFFIC_CAP: usize = 60;
pub const LOG_CAP: usize = 500;
pub const ERROR_CAP: usize = 50;

/// 定容环形缓冲：满后淘汰最旧元素。
#[derive(Debug)]
pub struct Ring<T> {
    buf: VecDeque<T>,
    cap: usize,
}

impl<T> Ring<T> {
    pub fn new(cap: usize) -> Self {
        Ring {
            buf: VecDeque::with_capacity(cap.min(64)),
            cap,
        }
    }

    pub fn push(&mut self, v: T) {
        if self.buf.len() == self.cap {
            self.buf.pop_front();
        }
        self.buf.push_back(v);
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// 旧 → 新遍历。
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.buf.iter()
    }

    pub fn last(&self) -> Option<&T> {
        self.buf.back()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warning,
    Error,
}

impl LogLevel {
    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "debug" => LogLevel::Debug,
            "warning" => LogLevel::Warning,
            "error" => LogLevel::Error,
            _ => LogLevel::Info,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            LogLevel::Debug => "debug",
            LogLevel::Info => "info",
            LogLevel::Warning => "warning",
            LogLevel::Error => "error",
        }
    }
}

/// `f` 键循环的日志过滤档（spec §4.5 之上自行决断为阈值式：
/// info=全部、warning=warning+error、error=error、debug=全部最低级）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFilter {
    Info,
    Warning,
    Error,
    Debug,
}

impl LogFilter {
    pub const ORDER: [LogFilter; 4] = [
        LogFilter::Info,
        LogFilter::Warning,
        LogFilter::Error,
        LogFilter::Debug,
    ];

    pub fn cycle(self) -> Self {
        let i = Self::ORDER.iter().position(|f| *f == self).unwrap_or(0);
        Self::ORDER[(i + 1) % Self::ORDER.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            LogFilter::Info => "全部",
            LogFilter::Warning => "warning+",
            LogFilter::Error => "error",
            LogFilter::Debug => "debug(全部)",
        }
    }

    pub fn matches(self, level: LogLevel) -> bool {
        match self {
            LogFilter::Info | LogFilter::Debug => true,
            LogFilter::Warning => matches!(level, LogLevel::Warning | LogLevel::Error),
            LogFilter::Error => matches!(level, LogLevel::Error),
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub level: LogLevel,
    pub text: String,
}

#[derive(Debug, Clone, Copy)]
pub struct TrafficSample {
    pub up: u64,
    pub down: u64,
}

#[derive(Debug, Clone)]
pub struct ConnItem {
    pub id: String,
    pub host: String,
    pub process: String,
    pub rule: String,
    pub chains: Vec<String>,
    pub upload: u64,
    pub download: u64,
    pub start: String,
}

#[derive(Debug, Clone)]
pub struct ProxyBrief {
    pub alive: bool,
}

#[derive(Debug, Clone)]
pub struct GroupView {
    pub name: String,
    pub ptype: String,
    pub now: Option<String>,
    pub all: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ProviderView {
    pub name: String,
    /// (节点全名, alive)
    pub nodes: Vec<(String, bool)>,
}

/// 节点名 → provider 名反查（spec §3 坑 1）。
pub fn provider_for_node<'a>(providers: &'a [ProviderView], node: &str) -> Option<&'a str> {
    providers
        .iter()
        .find(|p| p.nodes.iter().any(|(n, _)| n == node))
        .map(|p| p.name.as_str())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Confirm {
    CloseAllConns,
    ReloadConfig,
}

impl Confirm {
    pub fn prompt(&self) -> &'static str {
        match self {
            Confirm::CloseAllConns => "关闭全部连接？(y/n)",
            Confirm::ReloadConfig => "重载配置？文件未改时等价于 SIGHUP (y/n)",
        }
    }
}

/// 三路 WS 流的连接状态槽位（true = 断开重连中）。
pub const STALE_TRAFFIC: usize = 0;
pub const STALE_CONNS: usize = 1;
pub const STALE_LOGS: usize = 2;

pub struct AppState {
    pub cfg: Config,
    // ---- 数据面 ----
    pub version: Option<String>,
    /// /proxies 顶级表（坑 1：订阅节点不在其中）
    pub proxies: BTreeMap<String, ProxyBrief>,
    /// GET /group 的策略组（含 all 成员表）
    pub groups: Vec<GroupView>,
    pub providers: Vec<ProviderView>,
    pub configs: Option<Value>,
    /// 节点全名 → 最近一次测速毫秒
    pub delays: HashMap<String, u64>,
    pub traffic: Ring<TrafficSample>,
    /// 展示用累计 = base + live；base 经 /storage 落盘跨重启保留
    pub totals: (u64, u64),
    pub totals_base: (u64, u64),
    pub totals_prev: Option<(u64, u64)>,
    pub totals_last_write: Option<Instant>,
    pub logs: Ring<LogEntry>,
    pub conns: Vec<ConnItem>,
    pub conn_totals: (u64, u64),
    pub mem_used: u64,
    pub stale: [bool; 3],
    pub errors: VecDeque<String>,
    // ---- 交互态 ----
    pub status: String,
    pub status_err: bool,
    pub view: usize,
    pub help: bool,
    pub confirm: Option<Confirm>,
    pub group_sel: usize,
    /// 右列焦点：true = 成员列表（Enter/t 作用于成员）
    pub member_focus: bool,
    pub member_sel: usize,
    /// 三个列表的视口滚动偏移（首行下标）
    pub group_offset: usize,
    pub member_offset: usize,
    pub conn_offset: usize,
    pub conn_sel: usize,
    /// 整组测速：已完成数 / 总数 / 取消开关（c 键）
    pub test_done: usize,
    pub test_total: usize,
    pub test_cancel: Arc<AtomicBool>,
    /// 日志视图自底部的滚动行数（0 = 跟随最新）
    pub log_scroll: usize,
    pub log_filter: LogFilter,
}

impl AppState {
    pub fn new(cfg: Config) -> Self {
        AppState {
            cfg,
            version: None,
            proxies: BTreeMap::new(),
            groups: Vec::new(),
            providers: Vec::new(),
            configs: None,
            delays: HashMap::new(),
            traffic: Ring::new(TRAFFIC_CAP),
            totals: (0, 0),
            totals_base: (0, 0),
            totals_prev: None,
            totals_last_write: None,
            logs: Ring::new(LOG_CAP),
            conns: Vec::new(),
            conn_totals: (0, 0),
            mem_used: 0,
            stale: [true; 3],
            errors: VecDeque::new(),
            status: String::new(),
            status_err: false,
            view: 0,
            help: false,
            confirm: None,
            group_sel: 0,
            member_focus: false,
            member_sel: 0,
            group_offset: 0,
            member_offset: 0,
            conn_offset: 0,
            conn_sel: 0,
            test_done: 0,
            test_total: 0,
            test_cancel: Arc::new(AtomicBool::new(false)),
            log_scroll: 0,
            log_filter: LogFilter::Info,
        }
    }

    /// mihomo 计数器单调递增；若发现回退即 mihomo 重启，把上次读数折进基线。
    pub fn advance_totals(&mut self, live: (u64, u64)) -> (u64, u64) {
        if let Some(p) = self.totals_prev {
            if live.0 < p.0 {
                self.totals_base.0 += p.0;
            }
            if live.1 < p.1 {
                self.totals_base.1 += p.1;
            }
        }
        self.totals_prev = Some(live);
        (self.totals_base.0 + live.0, self.totals_base.1 + live.1)
    }

    pub fn set_status(&mut self, msg: impl Into<String>, err: bool) {
        self.status = msg.into();
        self.status_err = err;
    }

    pub fn push_error(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        self.errors.push_back(msg.clone());
        while self.errors.len() > ERROR_CAP {
            self.errors.pop_front();
        }
        self.set_status(msg, true);
    }

    pub fn last_error(&self) -> Option<&str> {
        self.errors.back().map(String::as_str)
    }

    pub fn mode(&self) -> &str {
        self.configs
            .as_ref()
            .and_then(|v| v.get("mode"))
            .and_then(Value::as_str)
            .unwrap_or("—")
    }

    pub fn log_level(&self) -> &str {
        self.configs
            .as_ref()
            .and_then(|v| v.get("log-level"))
            .and_then(Value::as_str)
            .unwrap_or("—")
    }

    /// 节点行展示：最近延迟 + alive。
    pub fn node_alive(&self, node: &str) -> Option<bool> {
        if let Some(b) = self.proxies.get(node) {
            return Some(b.alive);
        }
        self.providers
            .iter()
            .find_map(|p| p.nodes.iter().find(|(n, _)| n == node).map(|(_, a)| *a))
    }

    pub fn selected_group(&self) -> Option<&GroupView> {
        self.groups.get(self.group_sel)
    }
}

/// 测试用：路径编码稳定性（api::pencode 的集成面）。
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_fold_on_counter_reset() {
        let mut st = AppState::new(crate::config::Config::default());
        assert_eq!(st.advance_totals((100, 200)), (100, 200));
        assert_eq!(st.advance_totals((150, 260)), (150, 260));
        // mihomo 重启：计数器回退 → 上次读数折进基线，累计保持单调
        assert_eq!(st.advance_totals((10, 20)), (160, 280));
        assert_eq!(st.advance_totals((15, 25)), (165, 285));
    }

    #[test]
    fn totals_baseline_from_storage() {
        let mut st = AppState::new(crate::config::Config::default());
        st.totals_base = (5, 7);
        st.totals_prev = Some((5, 7));
        // 同一段 mihomo 生命周期：读数不变 → 累计 = 持久化总量
        assert_eq!(st.advance_totals((5, 7)), (10, 14));
        // mihomo 也重启过：回退折进基线
        assert_eq!(st.advance_totals((3, 2)), (13, 16));
    }

    #[test]
    fn ring_evicts_oldest() {
        let mut r = Ring::new(3);
        for i in 0..5 {
            r.push(i);
        }
        assert_eq!(r.len(), 3);
        let v: Vec<_> = r.iter().copied().collect();
        assert_eq!(v, vec![2, 3, 4]);
        assert_eq!(r.last(), Some(&4));
    }

    #[test]
    fn ring_under_cap_keeps_all() {
        let mut r = Ring::new(5);
        r.push(1);
        r.push(2);
        assert_eq!(r.iter().copied().collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn log_filter_cycle_and_match() {
        assert_eq!(LogFilter::Info.cycle(), LogFilter::Warning);
        assert_eq!(LogFilter::Warning.cycle(), LogFilter::Error);
        assert_eq!(LogFilter::Error.cycle(), LogFilter::Debug);
        assert_eq!(LogFilter::Debug.cycle(), LogFilter::Info);
        assert!(LogFilter::Warning.matches(LogLevel::Error));
        assert!(!LogFilter::Warning.matches(LogLevel::Info));
        assert!(LogFilter::Error.matches(LogLevel::Error));
        assert!(!LogFilter::Error.matches(LogLevel::Warning));
    }

    #[test]
    fn pencode_via_api_module() {
        // state 内使用 pencode 的地方仅 re-export 校验
        assert_eq!(crate::api::pencode("a b|c"), "a%20b%7Cc");
    }
}
