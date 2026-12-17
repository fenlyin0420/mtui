use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use reqwest::header::{AUTHORIZATION, HeaderMap};
use serde_json::{Value, json};

use crate::config::Config;

/// URL path 段 / query 值的 percent-encode（保留 unreserved 字符）。
/// 节点名含空格、emoji、`|`、`[`、`]`，必须编码后才能进 URL。
pub fn pencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn query(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={}", pencode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// delay 类端点的默认查询参数（spec §3 坑 2）。
fn delay_query(test_url: &str) -> Vec<(&'static str, String)> {
    vec![
        ("url", test_url.to_string()),
        ("timeout", "5000".to_string()),
        ("expected", "204".to_string()),
    ]
}

#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    headers: HeaderMap,
    base: String,
    test_url: String,
}

impl Api {
    pub fn new(cfg: &Config) -> Self {
        let mut headers = HeaderMap::new();
        if !cfg.secret.is_empty() {
            headers.insert(
                AUTHORIZATION,
                format!("Bearer {}", cfg.secret)
                    .parse()
                    .expect("secret 可作 header 值"),
            );
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .expect("reqwest client");
        Api {
            http,
            headers,
            base: cfg.api.trim_end_matches('/').to_string(),
            test_url: cfg.test_url.clone(),
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    fn url(&self, path: &str, qs: &str) -> String {
        if qs.is_empty() {
            format!("{}{}", self.base, path)
        } else {
            format!("{}{}?{}", self.base, path, qs)
        }
    }

    /// WS 升级地址：http→ws、https→wss，并带 `?token=<secret>`。
    pub fn ws_url(&self, path: &str, extra: &[(&str, String)]) -> String {
        let base = self
            .base
            .strip_prefix("https://")
            .map(|r| format!("wss://{r}"))
            .or_else(|| {
                self.base
                    .strip_prefix("http://")
                    .map(|r| format!("ws://{r}"))
            })
            .unwrap_or_else(|| self.base.clone());
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if let Some(tok) = self.headers.get(AUTHORIZATION) {
            let secret = tok.to_str().unwrap_or_default();
            pairs.push((
                "token",
                secret
                    .strip_prefix("Bearer ")
                    .unwrap_or_default()
                    .to_string(),
            ));
        }
        pairs.extend_from_slice(extra);
        format!("{}{}?{}", base, path, query(&pairs))
    }

    async fn send(
        &self,
        method: reqwest::Method,
        url: String,
        body: Option<Value>,
    ) -> Result<Value> {
        let mut req = self.http.request(method.clone(), &url);
        req = req.headers(self.headers.clone());
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req
            .send()
            .await
            .with_context(|| format!("{} {}", method, url))?;
        let status = resp.status();
        let text = resp.text().await?;
        if status == reqwest::StatusCode::NO_CONTENT || text.trim().is_empty() {
            return Ok(Value::Null);
        }
        if !status.is_success() {
            let msg = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| format!("{status} {text}"));
            return Err(anyhow!(msg));
        }
        serde_json::from_str(&text).with_context(|| format!("解析 {url} 响应"))
    }

    // ---- spec §3 端点表 ----

    pub async fn version(&self) -> Result<Value> {
        self.send(reqwest::Method::GET, self.url("/version", ""), None)
            .await
    }

    pub async fn proxies(&self) -> Result<Value> {
        self.send(reqwest::Method::GET, self.url("/proxies", ""), None)
            .await
    }

    pub async fn group(&self, name: &str) -> Result<Value> {
        self.send(
            reqwest::Method::GET,
            self.url(&format!("/proxies/{}", pencode(name)), ""),
            None,
        )
        .await
    }

    pub async fn group_list(&self) -> Result<Value> {
        self.send(reqwest::Method::GET, self.url("/group", ""), None)
            .await
    }

    pub async fn select(&self, group: &str, node: &str) -> Result<Value> {
        self.send(
            reqwest::Method::PUT,
            self.url(&format!("/proxies/{}", pencode(group)), ""),
            Some(json!({ "name": node })),
        )
        .await
    }

    pub async fn unfixed(&self, group: &str) -> Result<Value> {
        self.send(
            reqwest::Method::DELETE,
            self.url(&format!("/proxies/{}", pencode(group)), ""),
            None,
        )
        .await
    }

    pub async fn proxy_delay(&self, name: &str) -> Result<Value> {
        let qs = query(&delay_query(&self.test_url));
        self.send(
            reqwest::Method::GET,
            self.url(&format!("/proxies/{}/delay", pencode(name)), &qs),
            None,
        )
        .await
    }

    #[allow(dead_code)] // spec §3 表内封装，v1 视图未用到
    pub async fn rules(&self) -> Result<Value> {
        self.send(reqwest::Method::GET, self.url("/rules", ""), None)
            .await
    }

    #[allow(dead_code)] // spec §3 表内封装，v1 视图未用到
    pub async fn disable_rules(&self, map: Value) -> Result<Value> {
        self.send(
            reqwest::Method::PATCH,
            self.url("/rules/disable", ""),
            Some(map),
        )
        .await
    }

    pub async fn providers(&self) -> Result<Value> {
        self.send(
            reqwest::Method::GET,
            self.url("/providers/proxies", ""),
            None,
        )
        .await
    }

    pub async fn provider_update(&self, p: &str) -> Result<Value> {
        self.send(
            reqwest::Method::PUT,
            self.url(&format!("/providers/proxies/{}", pencode(p)), ""),
            None,
        )
        .await
    }

    /// 订阅内单节点测速（spec §3 坑 1：use: 节点走这条）。
    pub async fn provider_node_delay(&self, p: &str, px: &str) -> Result<Value> {
        let qs = query(&delay_query(&self.test_url));
        let path = format!(
            "/providers/proxies/{}/{}/healthcheck",
            pencode(p),
            pencode(px)
        );
        self.send(reqwest::Method::GET, self.url(&path, &qs), None)
            .await
    }

    /// /storage/{key}：mihomo 侧落盘的 KV（跨 mihomo 重启存活），空键返回 null。
    pub async fn get_storage(&self, key: &str) -> Result<Value> {
        self.send(
            reqwest::Method::GET,
            self.url(&format!("/storage/{}", pencode(key)), ""),
            None,
        )
        .await
    }

    pub async fn put_storage(&self, key: &str, body: Value) -> Result<Value> {
        self.send(
            reqwest::Method::PUT,
            self.url(&format!("/storage/{}", pencode(key)), ""),
            Some(body),
        )
        .await
    }

    pub async fn close_conn(&self, id: &str) -> Result<Value> {
        self.send(
            reqwest::Method::DELETE,
            self.url(&format!("/connections/{}", pencode(id)), ""),
            None,
        )
        .await
    }

    pub async fn close_all_conn(&self) -> Result<Value> {
        self.send(reqwest::Method::DELETE, self.url("/connections", ""), None)
            .await
    }

    pub async fn configs(&self) -> Result<Value> {
        self.send(reqwest::Method::GET, self.url("/configs", ""), None)
            .await
    }

    /// 内存态补丁（重启丢，spec §3 坑 4）。
    pub async fn patch_configs(&self, patch: Value) -> Result<Value> {
        self.send(
            reqwest::Method::PATCH,
            self.url("/configs", ""),
            Some(patch),
        )
        .await
    }

    /// 文件 → 内存热切换（等价 SIGHUP）。
    pub async fn reload_config(&self) -> Result<Value> {
        self.send(
            reqwest::Method::PUT,
            self.url("/configs", "force=true"),
            Some(json!({ "path": "", "payload": "" })),
        )
        .await
    }

    pub async fn flush_dns(&self) -> Result<Value> {
        self.send(
            reqwest::Method::POST,
            self.url("/cache/dns/flush", ""),
            None,
        )
        .await
    }

    pub async fn flush_fakeip(&self) -> Result<Value> {
        self.send(
            reqwest::Method::POST,
            self.url("/cache/fakeip/flush", ""),
            None,
        )
        .await
    }

    #[allow(dead_code)] // spec §3 表内封装，v1 视图未用到
    pub async fn restart(&self) -> Result<Value> {
        self.send(reqwest::Method::POST, self.url("/restart", ""), None)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pencode_basics() {
        assert_eq!(pencode("abc"), "abc");
        assert_eq!(pencode("a b"), "a%20b");
        assert_eq!(pencode("a|b"), "a%7Cb");
        assert_eq!(pencode("[x]"), "%5Bx%5D");
        assert_eq!(pencode("🇭🇰"), "%F0%9F%87%AD%F0%9F%87%B0");
        assert_eq!(pencode("hk-1_2.3~4"), "hk-1_2.3~4");
        assert_eq!(pencode("/"), "%2F");
    }

    #[test]
    fn provider_reverse_lookup() {
        use crate::state::ProviderView;
        let providers = vec![
            ProviderView {
                name: "spirit".into(),
                nodes: vec![("[spirit] 港01".to_string(), true)],
            },
            ProviderView {
                name: "liangxinyun".into(),
                nodes: vec![("[liangxinyun] 日高速01|CTCU|0.5x".to_string(), true)],
            },
        ];
        assert_eq!(
            crate::state::provider_for_node(&providers, "[spirit] 港01"),
            Some("spirit")
        );
        assert_eq!(
            crate::state::provider_for_node(&providers, "[liangxinyun] 日高速01|CTCU|0.5x"),
            Some("liangxinyun")
        );
        assert_eq!(crate::state::provider_for_node(&providers, "DIRECT"), None);
    }
}
