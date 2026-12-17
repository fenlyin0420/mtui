use anyhow::Result;

use crate::api::Api;
use crate::config::Config;
use crate::state::GroupView;

fn count_groups(proxies: &serde_json::Value) -> (usize, usize) {
    let mut groups = 0;
    let mut members = 0;
    if let Some(map) = proxies
        .get("proxies")
        .and_then(serde_json::Value::as_object)
    {
        for v in map.values() {
            if let Some(all) = v.get("all").and_then(serde_json::Value::as_array) {
                groups += 1;
                members += all.len();
            }
        }
    }
    (groups, members)
}

fn summarize(proxies: &serde_json::Value) -> Vec<GroupView> {
    let mut out = Vec::new();
    if let Some(map) = proxies
        .get("proxies")
        .and_then(serde_json::Value::as_object)
    {
        for (name, v) in map {
            if let Some(all) = v.get("all").and_then(serde_json::Value::as_array) {
                out.push(GroupView {
                    name: name.clone(),
                    ptype: v
                        .get("type")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("?")
                        .to_string(),
                    now: v
                        .get("now")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                    all: all
                        .iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// 无头自检：读配置 → /version → /proxies → /configs → 打印摘要。
/// 任一失败返回 Err（main 里 exit 1）。
pub async fn run(cfg: &Config) -> Result<()> {
    let api = Api::new(cfg);
    println!(
        "配置 API: {} (secret: {})",
        api.base(),
        if cfg.secret.is_empty() {
            "无"
        } else {
            "已设"
        }
    );

    let version = api.version().await?;
    let ver = version
        .get("version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("?");
    let meta = version
        .get("meta")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    println!("版本: {ver}{}", if meta { " (meta)" } else { "" });

    let proxies = api.proxies().await?;
    let top = proxies
        .get("proxies")
        .and_then(serde_json::Value::as_object)
        .map_or(0, |m| m.len());
    let (groups, members) = count_groups(&proxies);
    println!("/proxies: 顶级 {top} 项 · 策略组 {groups} 个 · 成员合计 {members}");
    for g in summarize(&proxies) {
        let now = g.now.as_deref().unwrap_or("—");
        println!(
            "  - {} ({}) now={now} 成员={}",
            g.name,
            g.ptype,
            g.all.len()
        );
    }

    let configs = api.configs().await?;
    let mode = configs
        .get("mode")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("?");
    let log_level = configs
        .get("log-level")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("?");
    println!("/configs: mode={mode} log-level={log_level}");

    println!("全部通过 ✓");
    Ok(())
}
