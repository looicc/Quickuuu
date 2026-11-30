//! 运行时状态（仅内存，不持久化）

use crate::matcher::{Matcher, MatcherConfig, Phase};
use crate::model::{GroupsFile, Settings};
use std::sync::{Mutex, OnceLock};

/// 应用级运行状态。
#[derive(Debug)]
pub struct RuntimeState {
    pub groups: GroupsFile,
    pub settings: Settings,
    pub matcher: Matcher,
    /// 钩子是否运行。
    pub hooked: bool,
    /// 命中前缀时记录的前台窗口句柄，注入前用于校验焦点未变化。
    pub armed_hwnd: isize,
}

impl RuntimeState {
    pub fn new(groups: GroupsFile, settings: Settings) -> Self {
        let config = MatcherConfig {
            prefix: settings.trigger.prefix_char.chars().next().unwrap_or('u'),
            second_max_len: settings.trigger.second_char_max_len,
            reset_ms: settings.behavior.buffer_reset_ms,
            menu_max_items: settings.behavior.menu_max_items,
            fuzzy: settings.behavior.fuzzy_filter,
        };
        Self {
            groups,
            settings,
            matcher: Matcher::new(config),
            hooked: false,
            armed_hwnd: 0,
        }
    }

    /// 重启匹配器以应用最新配置。
    pub fn sync_matcher_config(&mut self) {
        let config = MatcherConfig {
            prefix: self
                .settings
                .trigger
                .prefix_char
                .chars()
                .next()
                .unwrap_or('u'),
            second_max_len: self.settings.trigger.second_char_max_len,
            reset_ms: self.settings.behavior.buffer_reset_ms,
            menu_max_items: self.settings.behavior.menu_max_items,
            fuzzy: self.settings.behavior.fuzzy_filter,
        };
        self.matcher.set_config(config);
    }

    pub fn phase(&self) -> Phase {
        self.matcher.phase()
    }
}

static STATE: OnceLock<Mutex<RuntimeState>> = OnceLock::new();

/// 初始化全局状态（重复调用返回已有实例）。
pub fn init(groups: GroupsFile, settings: Settings) -> &'static Mutex<RuntimeState> {
    STATE.get_or_init(|| Mutex::new(RuntimeState::new(groups, settings)))
}

/// 获取全局状态；未初始化时返回 None。
pub fn try_get() -> Option<&'static Mutex<RuntimeState>> {
    STATE.get()
}

/// 在状态锁内执行闭包。
pub fn with_state<R>(f: impl FnOnce(&mut RuntimeState) -> R) -> Option<R> {
    let lock = STATE.get()?;
    match lock.lock() {
        Ok(mut guard) => Some(f(&mut guard)),
        Err(poisoned) => {
            let mut guard = poisoned.into_inner();
            Some(f(&mut guard))
        }
    }
}

/// 状态快照（用于前端与诊断展示）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct StateSnapshot {
    pub phase: String,
    pub second_chars: String,
    pub filter_query: String,
    pub buffer: String,
    pub candidate_count: usize,
    pub group_count: usize,
    pub hooked: bool,
}

impl StateSnapshot {
    pub fn from_state(state: &RuntimeState, hooked: bool) -> Self {
        Self {
            phase: state.matcher.phase().as_str().to_string(),
            second_chars: state.matcher.second_chars().to_string(),
            filter_query: state.matcher.filter_query().to_string(),
            buffer: state.matcher.buffer_snapshot(),
            candidate_count: state.matcher.candidates().len(),
            group_count: state.groups.groups.len(),
            hooked,
        }
    }
}
