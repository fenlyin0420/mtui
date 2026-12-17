use ratatui::style::{Color, Style};

use crate::state::LogLevel;

const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// 柱状图行：values 自左向右绘制（缓冲未满时最新值在右侧生长，满后滚动），按序列最大值归一，铺满 width×height；
/// 每列自底向上填充，顶端不足一行的部分用 ▁▂▄ 类部分块字符表示。
/// max == 0 时返回全空行。
pub fn column_chart(values: &[u64], width: usize, height: usize) -> Vec<String> {
    let start = values.len().saturating_sub(width);
    let slice = &values[start..];
    let max = slice.iter().copied().max().unwrap_or(0);
    let mut rows: Vec<Vec<char>> = vec![vec![' '; width]; height];
    if max == 0 {
        return rows.into_iter().map(|r| r.into_iter().collect()).collect();
    }
    for (i, v) in slice.iter().enumerate() {
        let x = i;
        if x >= width {
            break;
        }
        let frac = *v as f64 / max as f64; // 0..=1
        let filled = frac * height as f64; // 以行为单位的填充量
        let whole = (filled.floor() as usize).min(height);
        let part = filled - filled.floor();
        // 自底向上填整行
        for row in rows[(height - whole)..height].iter_mut() {
            row[x] = '█';
        }
        // 顶端部分块行
        if whole < height && part > 0.0 {
            let level = (part.ceil() * 8.0).clamp(1.0, 8.0) as usize - 1;
            rows[height - whole - 1][x] = BARS[level];
        }
    }
    rows.into_iter().map(|r| r.into_iter().collect()).collect()
}

pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} {}", UNITS[0])
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

pub fn human_rate(bytes_per_sec: u64) -> String {
    format!("{}/s", human_bytes(bytes_per_sec))
}

pub fn level_style(level: LogLevel) -> Style {
    let color = match level {
        LogLevel::Debug => Color::DarkGray,
        LogLevel::Info => Color::Gray,
        LogLevel::Warning => Color::Yellow,
        LogLevel::Error => Color::Red,
    };
    Style::default().fg(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_chart_shapes_and_alignment() {
        // 3 宽 2 高：值 [0, 0, max] → 最新列满高，其余空
        let rows = column_chart(&[0, 0, 8], 3, 2);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].chars().count(), 3);
        assert!(rows[1].starts_with("  ") || rows[1].starts_with('\u{a0}'));
        assert_eq!(rows[1].chars().last().unwrap(), '█');
        // 全 0 → 空行
        let zero = column_chart(&[0, 0], 4, 2);
        assert!(zero.iter().all(|r| r.chars().all(|c| c == ' ')));
    }

    #[test]
    fn column_chart_fills_from_left() {
        // 2 宽 3 高：只有一个样本时落在最左列
        let rows = column_chart(&[8], 2, 3);
        assert_eq!(rows[2].chars().count(), 2);
        assert!(matches!(
            rows[2].chars().next().unwrap(),
            '█' | '▁' | '▂' | '▃' | '▄' | '▅' | '▆' | '▇'
        ));
        assert_eq!(rows[2].chars().last().unwrap(), ' ');
    }

    #[test]
    fn human_units() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1024), "1.0 KB");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_rate(2048), "2.0 KB/s");
    }
}
