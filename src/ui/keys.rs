use crossterm::event::KeyCode;

pub const VIEW_NAMES: [&str; 5] = ["Dashboard", "Proxies", "Connections", "Logs", "Config"];

pub enum GlobalKey {
    View(usize),
    NextView,
    PrevView,
    Help,
    Quit,
}

/// 全局按键（spec §4）：1–5 切视图、Tab/BackTab 循环、? 帮助、q 退出。
pub fn global_key(code: KeyCode) -> Option<GlobalKey> {
    match code {
        KeyCode::Char(c) if ('1'..='5').contains(&c) => {
            Some(GlobalKey::View(c as usize - '1' as usize))
        }
        KeyCode::Tab => Some(GlobalKey::NextView),
        KeyCode::BackTab => Some(GlobalKey::PrevView),
        KeyCode::Char('?') => Some(GlobalKey::Help),
        KeyCode::Char('q') => Some(GlobalKey::Quit),
        _ => None,
    }
}

pub fn shift(view: usize, delta: isize, count: usize) -> usize {
    let n = view as isize + delta;
    n.rem_euclid(count as isize) as usize
}
