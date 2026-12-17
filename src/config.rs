use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const DEFAULT_API: &str = "http://127.0.0.1:9090";
pub const DEFAULT_SECRET: &str = "hello world";
pub const DEFAULT_TEST_URL: &str = "http://www.gstatic.com/generate_204";
pub const DEFAULT_POLL_SECS: u64 = 5;
pub const DEFAULT_LOG_LEVEL: &str = "info";

/// `/logs` 流可选级别，也是 Config 视图 `l` 键的循环顺序。
pub const LOG_LEVELS: [&str; 4] = ["info", "warning", "error", "debug"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// external-controller 地址（http/https）
    pub api: String,
    /// Bearer token；空串 = 无认证
    pub secret: String,
    pub test_url: String,
    /// REST 轮询间隔（秒）
    pub poll_secs: u64,
    /// /logs 流级别：info|warning|error|debug
    pub log_level: String,
    /// mihomo 配置文件路径（`E` 键编辑器用）；空 = 回退 ~/.config/mihomo/config.yaml
    pub mihomo_config: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            api: DEFAULT_API.to_string(),
            secret: DEFAULT_SECRET.to_string(),
            test_url: DEFAULT_TEST_URL.to_string(),
            poll_secs: DEFAULT_POLL_SECS,
            log_level: DEFAULT_LOG_LEVEL.to_string(),
            mihomo_config: String::new(),
        }
    }
}

impl Config {
    /// 默认配置路径：`~/.config/mtui/config.toml`。
    pub fn default_path() -> Result<PathBuf> {
        let home = std::env::var("HOME").context("HOME 未设置，无法定位默认配置")?;
        Ok(PathBuf::from(home).join(".config/mtui/config.toml"))
    }

    /// 从 TOML 文本解析（缺省字段走 [`Config::default`]）。
    pub fn from_toml(text: &str) -> Result<Self> {
        toml::from_str(text).context("解析 config.toml")
    }

    /// 写出 TOML 文本。
    pub fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).context("序列化 config.toml")
    }

    /// 加载配置：`path` 存在则读取，否则写出默认值并返回（路径, 配置, 是否新写出）。
    /// 环境变量 `MTUI_API` / `MTUI_SECRET` 覆盖同名字段。
    pub fn load_or_create(path: &Path) -> Result<(Self, bool)> {
        let (cfg, created) = if path.exists() {
            let text =
                fs::read_to_string(path).with_context(|| format!("读取 {}", path.display()))?;
            (Self::from_toml(&text)?, false)
        } else {
            let cfg = Self::default();
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("创建目录 {}", parent.display()))?;
            }
            fs::write(path, cfg.to_toml()?)
                .with_context(|| format!("写出默认配置 {}", path.display()))?;
            (cfg, true)
        };
        Ok((apply_env_overrides(cfg), created))
    }

    /// `E` 键要编辑的 mihomo 配置文件：配置项优先，缺省回退常见位置。
    pub fn mihomo_config_path(&self) -> PathBuf {
        if !self.mihomo_config.is_empty() {
            return PathBuf::from(&self.mihomo_config);
        }
        let home = std::env::var("HOME").unwrap_or_default();
        PathBuf::from(home).join(".config/mihomo/config.yaml")
    }
}

fn apply_env_overrides(mut cfg: Config) -> Config {
    let api = std::env::var("MTUI_API").unwrap_or_default();
    if !api.is_empty() {
        cfg.api = api;
    }
    // secret 空串合法（= 无认证），所以变量存在即覆盖
    if let Ok(v) = std::env::var("MTUI_SECRET") {
        cfg.secret = v;
    }
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_values() {
        let c = Config::default();
        assert_eq!(c.api, DEFAULT_API);
        assert_eq!(c.secret, DEFAULT_SECRET);
        assert_eq!(c.poll_secs, 5);
        assert_eq!(c.log_level, "info");
    }

    #[test]
    fn parse_partial_toml_fills_defaults() {
        let c = Config::from_toml("api = \"http://x:1\"\n").unwrap();
        assert_eq!(c.api, "http://x:1");
        assert_eq!(c.secret, DEFAULT_SECRET);
        assert_eq!(c.poll_secs, DEFAULT_POLL_SECS);
    }

    #[test]
    fn toml_roundtrip() {
        let c = Config {
            api: "http://a:1".into(),
            secret: "s".into(),
            test_url: "http://t".into(),
            poll_secs: 9,
            log_level: "warning".into(),
            mihomo_config: "/tmp/c.yaml".into(),
        };
        let text = c.to_toml().unwrap();
        assert_eq!(Config::from_toml(&text).unwrap(), c);
    }

    #[test]
    fn load_or_create_writes_file_when_missing() {
        let dir = std::env::temp_dir().join("mtui-test-create");
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        let (cfg, created) = Config::load_or_create(&path).unwrap();
        assert!(created);
        assert!(path.exists());
        assert_eq!(cfg, Config::default());
        // 第二次加载不再新建
        let (_, created2) = Config::load_or_create(&path).unwrap();
        assert!(!created2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn env_overrides_api_and_secret() {
        // SAFETY: 测试单线程串行跑 env 变量（cargo test 同进程并行，键名专用不冲突）
        unsafe {
            std::env::set_var("MTUI_API", "http://env:2");
            std::env::set_var("MTUI_SECRET", "envsecret");
        }
        let cfg = apply_env_overrides(Config::default());
        assert_eq!(cfg.api, "http://env:2");
        assert_eq!(cfg.secret, "envsecret");
        unsafe {
            std::env::remove_var("MTUI_API");
            std::env::remove_var("MTUI_SECRET");
        }
    }
}
