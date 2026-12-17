use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

mod api;
mod config;
mod doctor;
mod state;
mod ui;

use config::Config;

#[derive(Parser)]
#[command(name = "mtui", version, about = "mihomo 内核的 Rust TUI 外壳")]
struct Cli {
    /// 配置文件路径（缺省 ~/.config/mtui/config.toml，不存在则用默认路径）
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 无头自检：连通性 + 关键端点摘要
    Doctor {
        /// 配置文件路径
        config: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let arg = match &cli.command {
        Some(Command::Doctor { config }) => config.clone(),
        None => cli.config.clone(),
    };
    // 发现顺序：argv 位置参数 → 文件不存在则用默认路径
    let path = match arg {
        Some(p) if p.exists() => p,
        _ => match Config::default_path() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("定位默认配置失败: {e:#}");
                return ExitCode::FAILURE;
            }
        },
    };
    let (cfg, created) = match Config::load_or_create(&path) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("配置加载失败: {e:#}");
            return ExitCode::FAILURE;
        }
    };
    match cli.command {
        Some(Command::Doctor { .. }) => {
            let rt = match tokio::runtime::Runtime::new() {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("runtime: {e}");
                    return ExitCode::FAILURE;
                }
            };
            match rt.block_on(doctor::run(&cfg)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("doctor 失败: {e:#}");
                    ExitCode::FAILURE
                }
            }
        }
        None => {
            let notice = if created {
                format!("首次启动：已写出默认配置 {}", path.display())
            } else {
                format!("配置: {}", path.display())
            };
            match ui::run(cfg, Some(notice)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("mtui: {e:#}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}
