//! 触发匹配状态机（纯逻辑，不依赖 Win32，便于单元测试）
//!
//! 状态：Idle → PrefixArmed → Selecting → MenuOpen（N>1）/ DirectInject（N=1）→ Injecting → Idle
//!
//! 该模块只做「按键事件 → 决策」的转换，实际回删与文本注入由 inject 模块完成，
//! 窗口与菜单由 window / menu 模块负责。

use crate::model::{Group, Item};
use pinyin::ToPinyin;
use std::sync::atomic::{AtomicBool, Ordering};

/// 输入缓冲区有效容量（字符）。
pub const BUFFER_CAPACITY: usize = 64;

/// 菜单是否处于「接管键盘」状态。
///
/// 菜单打开期间状态机需要独占导航键与过滤字符，键盘钩子据此决定是否吞键。
/// 用原子量而非直接读取状态机，是因为钩子回调运行在系统钩子线程，
/// 拿不到匹配线程里的状态锁，也不能在回调里阻塞。
static MENU_CAPTURE: AtomicBool = AtomicBool::new(false);

/// 菜单当前是否接管键盘（供键盘钩子判定是否吞键）。
pub fn menu_capture_active() -> bool {
    MENU_CAPTURE.load(Ordering::SeqCst)
}

/// 状态机阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// 空闲，等待前缀字符。
    Idle,
    /// 已输入前缀字符，等待二级触发字符。
    PrefixArmed,
    /// 正在输入二级触发字符，尚存在前缀匹配的组。
    Selecting,
    /// 候选菜单已打开（组内存在多条可用条目）。
    MenuOpen,
    /// 唯一命中，准备直接注入。
    DirectInject,
    /// 正在执行回删与注入。
    Injecting,
}

impl Phase {
    pub fn as_str(&self) -> &'static str {
        match self {
            Phase::Idle => "Idle",
            Phase::PrefixArmed => "PrefixArmed",
            Phase::Selecting => "Selecting",
            Phase::MenuOpen => "MenuOpen",
            Phase::DirectInject => "DirectInject",
            Phase::Injecting => "Injecting",
        }
    }
}

/// 重置原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetReason {
    /// 超过 buffer_reset_ms 未输入。
    Timeout,
    /// 按下 Esc。
    Escape,
    /// 不可打印按键（方向键、功能键等）。
    NonPrintable,
    /// 焦点窗口切换。
    FocusChange,
    /// 鼠标点击。
    MouseClick,
    /// 输入法开始合成。
    ImeComposition,
    /// 不存在匹配的组触发字符。
    NoCandidate,
    /// 组合键（Ctrl/Alt/Win + 字符）。
    ModifierCombo,
    /// 主动取消。
    Manual,
}

impl ResetReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            ResetReason::Timeout => "timeout",
            ResetReason::Escape => "escape",
            ResetReason::NonPrintable => "non_printable",
            ResetReason::FocusChange => "focus_change",
            ResetReason::MouseClick => "mouse_click",
            ResetReason::ImeComposition => "ime_composition",
            ResetReason::NoCandidate => "no_candidate",
            ResetReason::ModifierCombo => "modifier_combo",
            ResetReason::Manual => "manual",
        }
    }
}

/// 规范化后的按键事件（由 hook 模块转换得到）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeyEvent {
    /// 虚拟键码。
    pub vk: u32,
    /// 可直接参与触发的字符（仅小写字母/数字等可打印字符）。
    pub ch: Option<char>,
    pub ctrl: bool,
    pub alt: bool,
    pub win: bool,
    /// 事件时间戳（毫秒，单调递增）。
    pub timestamp_ms: u64,
    /// 是否为程序注入的事件（LLKHF_INJECTED），必须忽略。
    pub injected: bool,
    /// 该按键是否已被键盘钩子在系统层吞掉（不落进目标编辑区）。
    ///
    /// 菜单打开期间，导航键与过滤字符由钩子直接吞掉，目标程序收不到这些按键，
    /// 因此回删数与尾部核对都必须把它们排除，否则会多删字符、删掉用户已有内容。
    pub swallowed: bool,
}

impl KeyEvent {
    pub fn char(ch: char, timestamp_ms: u64) -> Self {
        Self {
            vk: 0,
            ch: Some(ch),
            ctrl: false,
            alt: false,
            win: false,
            timestamp_ms,
            injected: false,
            swallowed: false,
        }
    }

    pub fn backspace(timestamp_ms: u64) -> Self {
        Self {
            vk: 0x08,
            ch: None,
            ctrl: false,
            alt: false,
            win: false,
            timestamp_ms,
            injected: false,
            swallowed: false,
        }
    }

    pub fn escape(timestamp_ms: u64) -> Self {
        Self {
            vk: 0x1B,
            ..Default::default()
        }
        .with_timestamp(timestamp_ms)
    }

    pub fn with_timestamp(mut self, timestamp_ms: u64) -> Self {
        self.timestamp_ms = timestamp_ms;
        self
    }

    fn is_backspace(&self) -> bool {
        self.vk == 0x08
    }

    fn is_escape(&self) -> bool {
        self.vk == 0x1B
    }

    pub(crate) fn is_up(&self) -> bool {
        self.vk == 0x26
    }

    pub(crate) fn is_down(&self) -> bool {
        self.vk == 0x28
    }

    pub(crate) fn is_enter(&self) -> bool {
        self.vk == 0x0D
    }

    /// 数字键 1..=9 对应的菜单序号，其他按键返回 None。
    pub(crate) fn menu_digit(&self) -> Option<usize> {
        match self.vk {
            0x31..=0x39 => Some((self.vk - 0x30) as usize),
            _ => match self.ch {
                Some(c) if ('1'..='9').contains(&c) => Some(c as usize - '0' as usize),
                _ => None,
            },
        }
    }
}

/// 下发给菜单的候选条数硬上限。
///
/// 「菜单最多条目」不再用于截断候选（那会让组内超出的条目永远看不到），
/// 改为控制菜单窗口的可见行数，其余候选在菜单内滚动查看。这里保留一个
/// 防御性上限，避免异常数据量撑爆菜单窗口与键盘导航。
pub const MAX_CANDIDATES: usize = 500;

/// 匹配配置（由 Settings 映射而来）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatcherConfig {
    pub prefix: char,
    pub second_max_len: usize,
    pub reset_ms: u64,
    pub menu_max_items: usize,
    pub fuzzy: bool,
}

impl Default for MatcherConfig {
    fn default() -> Self {
        Self {
            prefix: 'u',
            second_max_len: 10,
            reset_ms: 5000,
            menu_max_items: 9,
            fuzzy: true,
        }
    }
}

/// 候选条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub group_id: String,
    pub group_name: String,
    pub trigger: String,
    pub item_id: String,
    pub label: String,
    /// 条目正文，仅用于菜单展示行的描述文字（与软件内预览页保持一致）。
    pub desc: String,
    pub score: i32,
    /// 菜单序号，1-based。
    pub index: usize,
}

/// 注入计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectPlan {
    pub group_id: String,
    pub trigger: String,
    pub item_id: String,
    pub label: String,
    pub content: String,
    /// 需要回删的字符数（前缀 + 二级触发字符 + 菜单过滤字符）。
    pub backspaces: usize,
    /// 用户实际敲下的触发字符序列，注入端据此核对目标文本尾部。
    pub typed_tail: String,
}

/// 状态机输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// 未产生任何状态变化。
    Ignored,
    /// 已进入 Prefix 状态。
    Armed { prefix: char },
    /// 正在选字阶段，尚未命中。
    Selecting {
        second_chars: String,
        candidates: Vec<Candidate>,
        backspaces: usize,
    },
    /// 命中多条，需要弹出候选菜单。
    MenuOpen {
        second_chars: String,
        candidates: Vec<Candidate>,
        backspaces: usize,
    },
    /// 命中唯一一条，直接注入。
    DirectInject { plan: InjectPlan },
    /// 已取消并重置。
    Cancelled { reason: ResetReason },
}

impl Outcome {
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Outcome::Cancelled { .. })
    }
}

/// 定长环形字符缓冲区。
#[derive(Debug, Clone)]
pub struct RingBuffer {
    capacity: usize,
    data: std::collections::VecDeque<char>,
}

impl RingBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            data: std::collections::VecDeque::with_capacity(capacity),
        }
    }

    pub fn push(&mut self, ch: char) {
        if self.data.len() == self.capacity {
            self.data.pop_front();
        }
        self.data.push_back(ch);
    }

    pub fn clear(&mut self) {
        self.data.clear();
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn snapshot(&self) -> String {
        self.data.iter().collect()
    }
}

/// 触发匹配状态机。
#[derive(Debug, Clone)]
pub struct Matcher {
    config: MatcherConfig,
    phase: Phase,
    buffer: RingBuffer,
    second_chars: String,
    filter_query: String,
    candidates: Vec<Candidate>,
    /// 菜单当前高亮项下标（0-based）。
    selected: usize,
    /// 未进入 `filter_query`、但已真实落进目标编辑区的字符数。
    ///
    /// 典型场景：菜单态按数字键直接选号，该数字会先被目标程序写入编辑区，
    /// 但它不是过滤字符，若不计入回删数就会少删一个字符，导致触发前缀残留。
    /// 除过滤字符外、也实际落进编辑区的额外字符（如菜单数字选号）。
    extra_chars: String,
    /// 菜单打开期间被钩子吞掉、并未落进目标编辑区的字符数。
    ///
    /// 菜单打开后钩子会吞掉导航键与过滤字符，这些字符只存在于状态机里；
    /// 回删数与尾部核对必须扣除它们，否则会多删用户已有内容。
    swallowed_chars: usize,
    armed_at_ms: u64,
    last_key_at_ms: u64,
}

impl Matcher {
    pub fn new(config: MatcherConfig) -> Self {
        Self {
            config,
            phase: Phase::Idle,
            buffer: RingBuffer::new(BUFFER_CAPACITY),
            second_chars: String::new(),
            filter_query: String::new(),
            candidates: Vec::new(),
            selected: 0,
            extra_chars: String::new(),
            swallowed_chars: 0,
            armed_at_ms: 0,
            last_key_at_ms: 0,
        }
    }

    pub fn with_defaults() -> Self {
        Self::new(MatcherConfig::default())
    }

    pub fn config(&self) -> &MatcherConfig {
        &self.config
    }

    pub fn set_config(&mut self, config: MatcherConfig) {
        self.config = config;
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// 切换阶段并同步「菜单接管键盘」标志。
    ///
    /// 所有阶段变更都必须走这里，否则钩子可能在本该接管时放行按键
    /// （表现为 ↑↓ 动光标、过滤字符漏进编辑区），或在菜单已关闭后
    /// 继续吞掉用户正常输入。
    fn set_phase(&mut self, phase: Phase) {
        self.phase = phase;
        MENU_CAPTURE.store(phase == Phase::MenuOpen, Ordering::SeqCst);
    }

    pub fn second_chars(&self) -> &str {
        &self.second_chars
    }

    pub fn filter_query(&self) -> &str {
        &self.filter_query
    }

    pub fn candidates(&self) -> &[Candidate] {
        &self.candidates
    }

    /// 菜单当前高亮项下标（0-based）。
    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn buffer_snapshot(&self) -> String {
        self.buffer.snapshot()
    }

    /// 用户在目标程序中实际敲下、且真正落进编辑区的触发字符个数。
    ///
    /// 触发前缀 1 个 + 二级字符 + 菜单过滤字符，正常情况下都会落进目标编辑区，
    /// 因此回删数必须与这个计数严格相等，否则就会出现「ukf 只替换了 kf、
    /// 前缀 u 残留」这类错位。菜单打开后钩子会吞掉导航键与过滤字符，
    /// 这部分由 [`Self::swallowed_chars`] 记录并在末尾扣除。
    pub fn typed_chars(&self) -> usize {
        let typed = 1
            + self.second_chars.chars().count()
            + self.filter_query.chars().count()
            + self.extra_chars.chars().count();
        typed.saturating_sub(self.swallowed_chars)
    }

    /// 需要回删的字符数（与 [`Self::typed_chars`] 恒等）。
    pub fn backspaces(&self) -> usize {
        self.typed_chars()
    }

    /// 用户在目标编辑区留下的触发字符序列（按敲击顺序拼接）。
    ///
    /// 注入前会用它核对目标文本尾部，确认「要删的确实是这些字符」，
    /// 并识别回车确认额外插入的换行。被钩子吞掉的字符不会出现在这里。
    pub fn typed_tail(&self) -> String {
        let full: Vec<char> = format!(
            "{}{}{}{}",
            self.config.prefix, self.second_chars, self.filter_query, self.extra_chars
        )
        .chars()
        .collect();
        let keep = full.len().saturating_sub(self.swallowed_chars);
        full[..keep].iter().collect()
    }

    /// 重置状态机并清空缓冲区。
    pub fn reset(&mut self, reason: ResetReason) -> Outcome {
        let was_active = self.phase != Phase::Idle;
        self.set_phase(Phase::Idle);
        self.second_chars.clear();
        self.filter_query.clear();
        self.candidates.clear();
        self.selected = 0;
        self.extra_chars.clear();
        self.swallowed_chars = 0;
        self.armed_at_ms = 0;
        self.buffer.clear();
        if was_active {
            Outcome::Cancelled { reason }
        } else {
            Outcome::Ignored
        }
    }

    /// 内部状态重置但不产生 Cancelled 输出（用于非活动状态下清理）。
    fn clear_state(&mut self) {
        self.set_phase(Phase::Idle);
        self.second_chars.clear();
        self.filter_query.clear();
        self.candidates.clear();
        self.selected = 0;
        self.extra_chars.clear();
        self.swallowed_chars = 0;
        self.armed_at_ms = 0;
    }

    /// 处理单个按键事件。
    pub fn feed(&mut self, ev: &KeyEvent, groups: &[Group]) -> Outcome {
        // 注入事件一律忽略，避免自身注入被再次识别。
        if ev.injected {
            return Outcome::Ignored;
        }

        // 超时重置（仅活动状态下生效）。
        if self.phase != Phase::Idle
            && self.last_key_at_ms > 0
            && ev.timestamp_ms.saturating_sub(self.last_key_at_ms) > self.config.reset_ms
        {
            self.last_key_at_ms = ev.timestamp_ms;
            return self.reset(ResetReason::Timeout);
        }
        self.last_key_at_ms = ev.timestamp_ms;

        match self.phase {
            Phase::Idle => self.feed_idle(ev),
            Phase::PrefixArmed | Phase::Selecting => self.feed_second(ev, groups),
            Phase::MenuOpen => self.feed_menu(ev, groups),
            Phase::DirectInject | Phase::Injecting => {
                // 注入流程进行中不接受新的触发，先重置。
                self.reset(ResetReason::Manual)
            }
        }
    }

    fn feed_idle(&mut self, ev: &KeyEvent) -> Outcome {
        if ev.is_escape() {
            return Outcome::Ignored;
        }
        if let Some(ch) = ev.ch {
            let lowered = ch.to_ascii_lowercase();
            if lowered == self.config.prefix && !ev.ctrl && !ev.alt && !ev.win {
                self.clear_state();
                self.set_phase(Phase::PrefixArmed);
                self.armed_at_ms = ev.timestamp_ms;
                self.buffer.push(lowered);
                return Outcome::Armed {
                    prefix: self.config.prefix,
                };
            }
            self.buffer.push(lowered);
        }
        Outcome::Ignored
    }

    fn feed_second(&mut self, ev: &KeyEvent, groups: &[Group]) -> Outcome {
        if ev.is_escape() {
            return self.reset(ResetReason::Escape);
        }

        if ev.is_backspace() {
            if self.second_chars.pop().is_none() {
                return self.reset(ResetReason::Manual);
            }
            self.buffer.push('⌫');
            if self.second_chars.is_empty() {
                self.set_phase(Phase::PrefixArmed);
                return Outcome::Selecting {
                    second_chars: String::new(),
                    candidates: Vec::new(),
                    backspaces: self.backspaces(),
                };
            }
            return self.evaluate(groups);
        }

        // 组合键（Ctrl/Alt/Win + 字符）不参与触发，直接取消。
        if (ev.ctrl || ev.alt || ev.win) && ev.ch.is_some() {
            return self.reset(ResetReason::ModifierCombo);
        }

        let ch = match ev.ch {
            Some(ch) => ch.to_ascii_lowercase(),
            None => return self.reset(ResetReason::NonPrintable),
        };

        if !(ch.is_ascii_alphanumeric()) {
            return self.reset(ResetReason::NonPrintable);
        }

        if self.second_chars.chars().count() >= self.config.second_max_len {
            return self.reset(ResetReason::NoCandidate);
        }

        self.second_chars.push(ch);
        self.buffer.push(ch);
        self.evaluate(groups)
    }

    fn feed_menu(&mut self, ev: &KeyEvent, groups: &[Group]) -> Outcome {
        // 菜单期钩子会吞掉字符键，这些字符不会落进目标编辑区。
        // 被吞字符的记账放在真正把它写进过滤串的分支里做（见下方匹配尾部），
        // 否则数字选号这类「被吞但本来就不进过滤串」的按键会被重复扣减。

        if ev.is_escape() {
            return self.reset(ResetReason::Escape);
        }

        // 方向键在候选项间循环移动高亮，不改变过滤串。
        if ev.is_up() || ev.is_down() {
            let len = self.candidates.len();
            if len == 0 {
                return Outcome::MenuOpen {
                    second_chars: self.second_chars.clone(),
                    candidates: Vec::new(),
                    backspaces: self.backspaces(),
                };
            }
            if ev.is_up() {
                self.selected = (self.selected + len - 1) % len;
            } else {
                self.selected = (self.selected + 1) % len;
            }
            return Outcome::MenuOpen {
                second_chars: self.second_chars.clone(),
                candidates: self.candidates.clone(),
                backspaces: self.backspaces(),
            };
        }

        // 回车确认当前高亮项。
        if ev.is_enter() {
            let index = self.candidates.get(self.selected).map(|c| c.index);
            return match index.and_then(|i| self.select(i, groups)) {
                Some(plan) => Outcome::DirectInject { plan },
                None => self.reset(ResetReason::Manual),
            };
        }

        // 数字键直接选号注入；超出候选数量时退化为过滤字符。
        if let Some(n) = ev.menu_digit() {
            if n <= self.candidates.len() {
                // 菜单打开期间数字键已被钩子吞掉、不会落进目标编辑区，
                // 此时既不进过滤串也不额外回删，无需任何补账；
                // 只有放行（未吞）的极端情况才需要补删一个字符。
                self.extra_chars = if ev.swallowed {
                    String::new()
                } else {
                    ev.ch
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| n.to_string())
                };
                if let Some(plan) = self.select(n, groups) {
                    return Outcome::DirectInject { plan };
                }
                self.extra_chars.clear();
            }
        }

        if ev.is_backspace() {
            if self.filter_query.pop().is_none() {
                return self.reset(ResetReason::Manual);
            }
            self.selected = 0;
            let group = find_matching_group(groups, &self.second_chars);
            self.candidates = group
                .map(|g| self.build_candidates(g, &self.filter_query))
                .unwrap_or_default();
            return Outcome::MenuOpen {
                second_chars: self.second_chars.clone(),
                candidates: self.candidates.clone(),
                backspaces: self.backspaces(),
            };
        }

        if (ev.ctrl || ev.alt || ev.win) && ev.ch.is_some() {
            return self.reset(ResetReason::ModifierCombo);
        }

        match ev.ch.map(|c| c.to_ascii_lowercase()) {
            Some(ch) if ch.is_ascii_alphanumeric() => {
                self.filter_query.push(ch);
                self.buffer.push(ch);
                // 该字符若已被钩子吞掉，就没有落进目标编辑区，
                // 回删数与尾部核对都要把它扣掉。
                if ev.swallowed {
                    self.swallowed_chars += 1;
                }
                self.selected = 0;
                let group = find_matching_group(groups, &self.second_chars);
                self.candidates = group
                    .map(|g| self.build_candidates(g, &self.filter_query))
                    .unwrap_or_default();
                Outcome::MenuOpen {
                    second_chars: self.second_chars.clone(),
                    candidates: self.candidates.clone(),
                    backspaces: self.backspaces(),
                }
            }
            Some(_) => self.reset(ResetReason::NonPrintable),
            None => self.reset(ResetReason::NonPrintable),
        }
    }

    /// 根据当前二级触发字符求值。
    fn evaluate(&mut self, groups: &[Group]) -> Outcome {
        if let Some(group) = find_matching_group(groups, &self.second_chars) {
            let candidates = self.build_candidates(group, &self.filter_query);
            if candidates.is_empty() {
                return self.reset(ResetReason::NoCandidate);
            }
            if candidates.len() == 1 {
                let candidate = candidates[0].clone();
                let plan = self.build_plan(group, &candidate);
                self.clear_state();
                return Outcome::DirectInject { plan };
            }
            self.set_phase(Phase::MenuOpen);
            self.candidates = candidates.clone();
            return Outcome::MenuOpen {
                second_chars: self.second_chars.clone(),
                candidates,
                backspaces: self.backspaces(),
            };
        }

        // 没有精确命中，但存在以当前输入开头的组 → 继续等待后续字符。
        if has_prefix_group(groups, &self.second_chars) {
            self.set_phase(Phase::Selecting);
            self.candidates = self.collect_prefix_candidates(groups);
            return Outcome::Selecting {
                second_chars: self.second_chars.clone(),
                candidates: self.candidates.clone(),
                backspaces: self.backspaces(),
            };
        }

        self.reset(ResetReason::NoCandidate)
    }

    fn build_plan(&self, group: &Group, candidate: &Candidate) -> InjectPlan {
        let content = group
            .items
            .iter()
            .find(|i| i.id == candidate.item_id)
            .map(|i| i.content.clone())
            .unwrap_or_default();
        InjectPlan {
            group_id: group.id.clone(),
            trigger: group.trigger.clone(),
            item_id: candidate.item_id.clone(),
            label: candidate.label.clone(),
            content,
            backspaces: self.backspaces(),
            typed_tail: self.typed_tail(),
        }
    }

    /// 单条条目的匹配打分：原文匹配优先，其次拼音（首字母 / 全拼）。
    fn item_score(&self, item: &Item, query: &str) -> Option<i32> {
        let literal = if self.config.fuzzy {
            fuzzy_score(query, &item.label)
        } else if item.label.to_lowercase().contains(&query.to_lowercase()) {
            // 非模糊模式：仅允许子串匹配。
            Some(0)
        } else {
            None
        };
        if literal.is_some() {
            return literal;
        }
        pinyin_score(query, &item.label)
    }

    fn build_candidates(&self, group: &Group, query: &str) -> Vec<Candidate> {
        let mut scored: Vec<(i32, &Item)> = Vec::new();
        for item in group.ordered_items() {
            let score = if query.is_empty() {
                0
            } else {
                match self.item_score(item, query) {
                    Some(score) => score,
                    None => continue,
                }
            };
            scored.push((score, item));
        }

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.order.cmp(&b.1.order))
                .then_with(|| a.1.created_at.cmp(&b.1.created_at))
        });
        // 不按 menu_max_items 截断：该设置改为控制菜单可见行数，剩余条目在菜单内滚动。
        scored.truncate(MAX_CANDIDATES);

        scored
            .into_iter()
            .enumerate()
            .map(|(idx, (score, item))| Candidate {
                group_id: group.id.clone(),
                group_name: group.name.clone(),
                trigger: group.trigger.clone(),
                item_id: item.id.clone(),
                label: item.label.clone(),
                desc: item.content.clone(),
                score,
                index: idx + 1,
            })
            .collect()
    }

    fn collect_prefix_candidates(&self, groups: &[Group]) -> Vec<Candidate> {
        let mut result = Vec::new();
        for group in groups {
            if !group.enabled {
                continue;
            }
            let trigger = group.trigger.to_ascii_lowercase();
            if trigger.starts_with(&self.second_chars) && trigger.len() > self.second_chars.len() {
                if let Some(item) = group.ordered_items().first() {
                    result.push(Candidate {
                        group_id: group.id.clone(),
                        group_name: group.name.clone(),
                        trigger: group.trigger.clone(),
                        item_id: item.id.clone(),
                        label: item.label.clone(),
                        desc: item.content.clone(),
                        score: 0,
                        index: result.len() + 1,
                    });
                }
            }
        }
        result
    }

    /// 菜单中按序号选择条目（1-based）。
    pub fn select(&mut self, index: usize, groups: &[Group]) -> Option<InjectPlan> {
        if self.phase != Phase::MenuOpen {
            return None;
        }
        let candidate = self.candidates.iter().find(|c| c.index == index)?.clone();
        let group = find_matching_group(groups, &self.second_chars)?;
        let plan = self.build_plan(group, &candidate);
        self.set_phase(Phase::Injecting);
        self.selected = 0;
        Some(plan)
    }

    /// 菜单中按条目 ID 选择。
    pub fn select_by_item(&mut self, item_id: &str, groups: &[Group]) -> Option<InjectPlan> {
        let index = self
            .candidates
            .iter()
            .find(|c| c.item_id == item_id)
            .map(|c| c.index)?;
        self.select(index, groups)
    }

    /// 完成注入后回到空闲态。
    pub fn finish_inject(&mut self) {
        self.clear_state();
    }

    /// 焦点窗口切换或鼠标点击时调用。
    pub fn on_focus_change(&mut self) -> Outcome {
        self.reset(ResetReason::FocusChange)
    }

    /// 鼠标点击时调用。
    pub fn on_mouse_click(&mut self) -> Outcome {
        self.reset(ResetReason::MouseClick)
    }

    /// 输入法进入合成态时调用。
    pub fn on_ime_start(&mut self) -> Outcome {
        self.reset(ResetReason::ImeComposition)
    }
}

/// 精确查找触发字符命中的组（大小写不敏感，优先 enabled）。
fn find_matching_group<'a>(groups: &'a [Group], second: &str) -> Option<&'a Group> {
    if second.is_empty() {
        return None;
    }
    groups.iter().find(|g| {
        g.enabled && !g.ordered_items().is_empty() && g.trigger.to_ascii_lowercase() == second
    })
}

/// 是否存在以当前输入为前缀（但更长）的可用组。
fn has_prefix_group(groups: &[Group], second: &str) -> bool {
    if second.is_empty() {
        return false;
    }
    groups.iter().any(|g| {
        g.enabled
            && !g.ordered_items().is_empty()
            && g.trigger.to_ascii_lowercase().starts_with(second)
            && g.trigger.to_ascii_lowercase().len() > second.len()
    })
}

/// 生成条目文字的拼音索引：(首字母串, 全拼串)。
///
/// 汉字取拼音，非汉字（字母/数字/符号）原样保留为小写，空白字符丢弃，
/// 这样 "延安万达广场店" → ("yawdgc", "yananwandaguangchangdian")，
/// "IMG_01" → ("img01", "img01")。
pub fn pinyin_index(text: &str) -> (String, String) {
    let mut initials = String::new();
    let mut full = String::new();
    for ch in text.chars() {
        match ch.to_pinyin() {
            Some(py) => {
                let plain = py.plain();
                full.push_str(plain);
                if let Some(first) = plain.chars().next() {
                    initials.push(first);
                }
            }
            None => {
                if ch.is_whitespace() {
                    continue;
                }
                for low in ch.to_lowercase() {
                    full.push(low);
                    initials.push(low);
                }
            }
        }
    }
    (initials, full)
}

/// 拼音匹配打分：首字母/全拼的前缀优先于中包含，整体权重低于原文匹配。
///
/// 返回 None 表示不匹配；query 含非 ASCII 字符时直接放弃拼音通道，
/// 交回原文匹配处理（中文输入法直接输入的汉字不属于拼音场景）。
pub fn pinyin_score(query: &str, target: &str) -> Option<i32> {
    let q: String = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase();
    if q.is_empty() || !q.is_ascii() {
        return None;
    }
    let (initials, full) = pinyin_index(target);
    if initials.is_empty() && full.is_empty() {
        return None;
    }
    if initials.starts_with(&q) {
        return Some(700 - (initials.len() as i32 - q.len() as i32).max(0) * 2);
    }
    if full.starts_with(&q) {
        return Some(690 - (full.len() as i32 - q.len() as i32).max(0) * 2);
    }
    if initials.contains(&q) {
        return Some(520);
    }
    if full.contains(&q) {
        return Some(500);
    }
    None
}

/// 模糊匹配打分。
///
/// 排序权重：完全相等 > 前缀匹配 > 连续子串 > 词首匹配 > 子序列匹配。
/// 返回 None 表示不匹配。
pub fn fuzzy_score(query: &str, target: &str) -> Option<i32> {
    let query = query.to_lowercase();
    let target = target.to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    if target == query {
        return Some(1000);
    }
    if let Some(pos) = target.find(&query) {
        if pos == 0 {
            return Some(800);
        }
        return Some(600 - (pos as i32).min(200));
    }
    if let Some(words) = word_initial_match(&query, &target) {
        return Some(words);
    }
    if is_subsequence(&query, &target) {
        return Some(250);
    }
    None
}

/// 词首匹配：query 的每个字符恰好命中 target 中某个词的首字符。
fn word_initial_match(query: &str, target: &str) -> Option<i32> {
    let initials: Vec<char> = target
        .chars()
        .enumerate()
        .filter(|(idx, ch)| {
            if *idx == 0 {
                return !ch.is_whitespace();
            }
            let prev = target.chars().nth(idx - 1).unwrap_or(' ');
            (prev.is_whitespace() || prev == '-' || prev == '_' || prev == '·') && !ch.is_whitespace()
        })
        .map(|(_, ch)| ch)
        .collect();
    let query_chars: Vec<char> = query.chars().collect();
    if query_chars.is_empty() {
        return None;
    }
    if query_chars.iter().all(|c| initials.contains(c)) {
        return Some(450);
    }
    None
}

/// 子序列匹配：query 的字符按序出现在 target 中（可不连续）。
fn is_subsequence(query: &str, target: &str) -> bool {
    let mut target_chars = target.chars();
    for qc in query.chars() {
        loop {
            match target_chars.next() {
                Some(tc) if tc == qc => break,
                Some(_) => continue,
                None => return false,
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Item, ItemStats};

    fn item(id: &str, label: &str, content: &str, order: i64) -> Item {
        Item {
            id: id.to_string(),
            label: label.to_string(),
            content: content.to_string(),
            remark: None,
            enabled: true,
            order,
            hotkey_hint: None,
            completion: false,
            created_at: format!("2026-11-27T10:{:02}:00+08:00", order),
            updated_at: "2026-11-27T10:00:00+08:00".to_string(),
            stats: ItemStats::default(),
        }
    }

    fn group(id: &str, trigger: &str, name: &str, items: Vec<Item>) -> Group {
        Group {
            id: id.to_string(),
            trigger: trigger.to_string(),
            name: name.to_string(),
            description: None,
            enabled: true,
            order: 1,
            created_at: "2026-11-27T10:00:00+08:00".to_string(),
            updated_at: "2026-11-27T10:00:00+08:00".to_string(),
            items,
        }
    }

    fn sx_single() -> Group {
        group(
            "g_7f3a1c",
            "sx",
            "陕西出差",
            vec![item("i_2b9e04", "西安办公室地址", "陕西省西安市雁塔区科技路 XX 号", 1)],
        )
    }

    fn sx_multi() -> Group {
        group(
            "g_7f3a1c",
            "sx",
            "陕西出差",
            vec![
                item("i_1", "西安办公室地址", "地址正文", 1),
                item("i_2", "西安联系人", "联系人正文", 2),
                item("i_3", "西安酒店", "酒店正文", 3),
            ],
        )
    }

    #[test]
    fn prefix_arms_state_machine() {
        let mut m = Matcher::with_defaults();
        let out = m.feed(&KeyEvent::char('u', 1), &[]);
        assert_eq!(out, Outcome::Armed { prefix: 'u' });
        assert_eq!(m.phase(), Phase::PrefixArmed);
    }

    #[test]
    fn prefix_is_case_insensitive() {
        let mut m = Matcher::with_defaults();
        let out = m.feed(&KeyEvent::char('U', 1), &[]);
        assert_eq!(out, Outcome::Armed { prefix: 'u' });
    }

    #[test]
    fn single_item_direct_inject() {
        let groups = vec![sx_single()];
        let mut m = Matcher::with_defaults();
        assert_eq!(m.feed(&KeyEvent::char('u', 10), &groups), Outcome::Armed { prefix: 'u' });
        assert_eq!(
            m.feed(&KeyEvent::char('s', 20), &groups),
            Outcome::Selecting {
                second_chars: "s".to_string(),
                candidates: vec![Candidate {
                    group_id: "g_7f3a1c".to_string(),
                    group_name: "陕西出差".to_string(),
                    trigger: "sx".to_string(),
                    item_id: "i_2b9e04".to_string(),
                    label: "西安办公室地址".to_string(),
                    desc: "陕西省西安市雁塔区科技路 XX 号".to_string(),
                    score: 0,
                    index: 1,
                }],
                backspaces: 2,
            }
        );
        let out = m.feed(&KeyEvent::char('x', 30), &groups);
        match out {
            Outcome::DirectInject { plan } => {
                assert_eq!(plan.item_id, "i_2b9e04");
                assert_eq!(plan.content, "陕西省西安市雁塔区科技路 XX 号");
                assert_eq!(plan.backspaces, 3, "u + sx 共 3 个字符需要回删");
            }
            other => panic!("期望 DirectInject，实际 {:?}", other),
        }
        assert_eq!(m.phase(), Phase::Idle);
    }

    #[test]
    fn multi_item_opens_menu_sorted_by_order() {
        let groups = vec![sx_multi()];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        m.feed(&KeyEvent::char('s', 20), &groups);
        let out = m.feed(&KeyEvent::char('x', 30), &groups);
        match out {
            Outcome::MenuOpen {
                second_chars,
                candidates,
                backspaces,
            } => {
                assert_eq!(second_chars, "sx");
                assert_eq!(candidates.len(), 3);
                assert_eq!(candidates[0].label, "西安办公室地址");
                assert_eq!(candidates[2].index, 3);
                assert_eq!(backspaces, 3);
            }
            other => panic!("期望 MenuOpen，实际 {:?}", other),
        }
        assert_eq!(m.phase(), Phase::MenuOpen);
    }

    #[test]
    fn menu_select_returns_plan_with_backspaces() {
        let groups = vec![sx_multi()];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        m.feed(&KeyEvent::char('s', 20), &groups);
        m.feed(&KeyEvent::char('x', 30), &groups);
        let plan = m.select(2, &groups).expect("应能选中第 2 项");
        assert_eq!(plan.item_id, "i_2");
        assert_eq!(plan.content, "联系人正文");
        assert_eq!(plan.backspaces, 3);
        assert_eq!(m.phase(), Phase::Injecting);
    }

    #[test]
    fn menu_filter_narrows_candidates_and_counts_backspaces() {
        let groups = vec![sx_multi()];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        m.feed(&KeyEvent::char('s', 20), &groups);
        m.feed(&KeyEvent::char('x', 30), &groups);
        let out = m.feed(&KeyEvent::char('l', 40), &groups);
        match out {
            Outcome::MenuOpen { candidates, backspaces, .. } => {
                assert_eq!(backspaces, 4, "菜单过滤字符也需回删");
                assert!(candidates.len() <= 3, "过滤后候选不应增加");
            }
            other => panic!("期望 MenuOpen，实际 {:?}", other),
        }
        // 退格可恢复过滤前的候选集
        let out = m.feed(&KeyEvent::backspace(50), &groups);
        match out {
            Outcome::MenuOpen { candidates, backspaces, .. } => {
                assert_eq!(backspaces, 3);
                assert_eq!(candidates.len(), 3);
            }
            other => panic!("期望 MenuOpen，实际 {:?}", other),
        }
    }

    #[test]
    fn escape_cancels() {
        let groups = vec![sx_multi()];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        let out = m.feed(&KeyEvent::escape(20), &groups);
        assert_eq!(out, Outcome::Cancelled { reason: ResetReason::Escape });
        assert_eq!(m.phase(), Phase::Idle);
        assert_eq!(m.second_chars(), "");
    }

    #[test]
    fn timeout_resets() {
        let groups = vec![sx_multi()];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        let out = m.feed(&KeyEvent::char('s', 10 + 5001), &groups);
        assert_eq!(out, Outcome::Cancelled { reason: ResetReason::Timeout });
        assert_eq!(m.phase(), Phase::Idle);
    }

    #[test]
    fn no_candidate_cancels() {
        let groups = vec![sx_single()];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        let out = m.feed(&KeyEvent::char('z', 20), &groups);
        assert_eq!(out, Outcome::Cancelled { reason: ResetReason::NoCandidate });
    }

    #[test]
    fn longest_prefix_wins() {
        // 只有 sx / sxyz 两个组：输入 s → 等待；输入 x → 命中 sx；输入 xyz 需先命中 sx 之外的前缀
        let groups = vec![
            group("g_sxyz", "sxyz", "长触发", vec![item("i_9", "长", "长内容", 1)]),
            sx_multi(),
        ];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        // s 是 sx 与 sxyz 的公共前缀 → Selecting
        let out = m.feed(&KeyEvent::char('s', 20), &groups);
        assert!(matches!(out, Outcome::Selecting { .. }));
        // x 精确命中 sx（短触发优先命中）
        let out = m.feed(&KeyEvent::char('x', 30), &groups);
        assert!(matches!(out, Outcome::MenuOpen { .. }));
    }

    #[test]
    fn only_long_trigger_waiting() {
        let groups = vec![group(
            "g_sxyz",
            "sxyz",
            "长触发",
            vec![item("i_9", "长", "长内容", 1)],
        )];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        assert!(matches!(
            m.feed(&KeyEvent::char('s', 20), &groups),
            Outcome::Selecting { .. }
        ));
        assert!(matches!(
            m.feed(&KeyEvent::char('x', 30), &groups),
            Outcome::Selecting { .. }
        ));
        assert!(matches!(
            m.feed(&KeyEvent::char('y', 40), &groups),
            Outcome::Selecting { .. }
        ));
        assert!(matches!(
            m.feed(&KeyEvent::char('z', 50), &groups),
            Outcome::DirectInject { .. }
        ));
    }

    #[test]
    fn disabled_group_not_matched() {
        let mut g = sx_single();
        g.enabled = false;
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &[g]);
        assert!(matches!(
            m.feed(&KeyEvent::char('s', 20), &[]),
            Outcome::Cancelled { .. }
        ));
    }

    #[test]
    fn backspace_removes_second_char() {
        let groups = vec![group("g_sxyz", "sxyz", "长触发", vec![item("i_9", "长", "内容", 1)])];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        m.feed(&KeyEvent::char('s', 20), &groups);
        let out = m.feed(&KeyEvent::backspace(30), &groups);
        assert_eq!(
            out,
            Outcome::Selecting {
                second_chars: String::new(),
                candidates: Vec::new(),
                backspaces: 1
            }
        );
        assert_eq!(m.phase(), Phase::PrefixArmed);
    }

    #[test]
    fn injected_events_are_ignored() {
        let groups = vec![sx_single()];
        let mut m = Matcher::with_defaults();
        let mut ev = KeyEvent::char('u', 10);
        ev.injected = true;
        assert_eq!(m.feed(&ev, &groups), Outcome::Ignored);
        assert_eq!(m.phase(), Phase::Idle);
    }

    #[test]
    fn modifier_combo_cancels() {
        let groups = vec![sx_multi()];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        let mut ev = KeyEvent::char('c', 20);
        ev.ctrl = true;
        assert_eq!(
            m.feed(&ev, &groups),
            Outcome::Cancelled { reason: ResetReason::ModifierCombo }
        );
    }

    #[test]
    fn second_char_length_limited() {
        let groups = vec![group(
            "g_long",
            "abcdefghij",
            "十位触发",
            vec![item("i_1", "项", "内容", 1)],
        )];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 1), &groups);
        let mut ts = 1u64;
        for ch in "abcdefghi".chars() {
            ts += 1;
            let out = m.feed(&KeyEvent::char(ch, ts), &groups);
            assert!(
                matches!(out, Outcome::Selecting { .. }),
                "输入 {} 时仍应等待",
                ch
            );
        }
        ts += 1;
        let out = m.feed(&KeyEvent::char('j', ts), &groups);
        assert!(matches!(out, Outcome::DirectInject { .. }), "输入满 10 位应命中");
    }

    #[test]
    fn buffer_is_ring_of_capacity() {
        let mut buf = RingBuffer::new(4);
        for ch in "abcdef".chars() {
            buf.push(ch);
        }
        assert_eq!(buf.len(), 4);
        assert_eq!(buf.snapshot(), "cdef");
    }

    #[test]
    fn fuzzy_score_ordering() {
        let exact = fuzzy_score("西安", "西安").unwrap();
        let prefix = fuzzy_score("西安", "西安办公室地址").unwrap();
        let contains = fuzzy_score("办公", "西安办公室地址").unwrap();
        let subsequence = fuzzy_score("西安址", "西安办公室地址").unwrap();
        assert!(exact > prefix);
        assert!(prefix > contains);
        assert!(contains > subsequence);
        assert!(fuzzy_score("zzz", "西安办公室地址").is_none());
    }

    #[test]
    fn fuzzy_word_initial_match() {
        // "西安 office building" 的词首为 西/o/b，query "ob" 命中词首匹配
        let score = fuzzy_score("ob", "西安 office building");
        assert!(score.is_some());
        assert!(score.unwrap() >= 250);
    }

    #[test]
    fn menu_max_items_does_not_truncate() {
        let items: Vec<Item> = (0..12)
            .map(|i| item(&format!("i_{}", i), &format!("条目{}", i), "内容", i))
            .collect();
        let groups = vec![group("g_big", "big", "大组", items)];
        let config = MatcherConfig {
            menu_max_items: 5,
            ..MatcherConfig::default()
        };
        let mut m = Matcher::new(config);
        m.feed(&KeyEvent::char('u', 1), &groups);
        // 二级字符仍是 trigger 的前缀时保持渐进输入，只给出候选预览。
        let out = m.feed(&KeyEvent::char('b', 2), &groups);
        assert!(matches!(out, Outcome::Selecting { .. }));
        let out = m.feed(&KeyEvent::char('i', 3), &groups);
        assert!(matches!(out, Outcome::Selecting { .. }));
        // 补全 trigger 后候选全部下发，不再按 menu_max_items 截断：
        // 该设置项改为控制菜单可见行数，超出部分在菜单内滚动查看。
        let out = m.feed(&KeyEvent::char('g', 4), &groups);
        match out {
            Outcome::MenuOpen { candidates, .. } => assert_eq!(candidates.len(), 12),
            other => panic!("期望 MenuOpen，实际 {:?}", other),
        }
        // 未被截断的候选可直接用数字键选择：键 9 对应第 9 项。
        let out = m.feed(&KeyEvent::char('9', 5), &groups);
        assert!(matches!(out, Outcome::DirectInject { .. }), "12 条候选时键 9 应直接选中第 9 项");
    }

    fn nav(vk: u32, ts: u64) -> KeyEvent {
        KeyEvent {
            vk,
            ..Default::default()
        }
        .with_timestamp(ts)
    }

    fn open_fruit_menu(m: &mut Matcher, groups: &[Group]) {
        m.feed(&KeyEvent::char('u', 1), groups);
        for (i, ch) in "fruit".chars().enumerate() {
            m.feed(&KeyEvent::char(ch, 2 + i as u64), groups);
        }
    }

    fn fruit_groups() -> Vec<Group> {
        vec![group(
            "g_fruit",
            "fruit",
            "水果",
            vec![
                item("a", "苹果", "AAA", 1),
                item("b", "香蕉", "BBB", 2),
                item("c", "橙子", "CCC", 3),
            ],
        )]
    }

    /// 菜单期被钩子吞掉的过滤字符不落进目标编辑区，回删数不能随之增长。
    #[test]
    fn swallowed_filter_chars_do_not_increase_backspaces() {
        let groups = fruit_groups();
        let mut m = Matcher::with_defaults();
        open_fruit_menu(&mut m, &groups);
        assert_eq!(m.phase(), Phase::MenuOpen);
        let base = m.backspaces();
        assert_eq!(base, 6, "u+fruit 共 6 个字符落进编辑区");

        let mut ev = KeyEvent::char('a', 20);
        ev.swallowed = true;
        let out = m.feed(&ev, &groups);
        assert!(matches!(out, Outcome::MenuOpen { .. }));
        // 过滤串增长但字符被吞，回删数保持不变。
        assert_eq!(m.backspaces(), base);
        assert_eq!(m.typed_tail(), "ufruit");
    }

    /// 菜单期被吞掉的数字选号键不需要额外补删一个字符。
    #[test]
    fn swallowed_menu_digit_keeps_backspace_balance() {
        let groups = fruit_groups();
        let mut m = Matcher::with_defaults();
        open_fruit_menu(&mut m, &groups);
        let mut ev = KeyEvent::char('2', 20);
        ev.swallowed = true;
        match m.feed(&ev, &groups) {
            Outcome::DirectInject { plan } => {
                assert_eq!(plan.item_id, "b");
                assert_eq!(plan.backspaces, 6);
                assert_eq!(plan.typed_tail, "ufruit");
            }
            other => panic!("期望直接注入，实际 {:?}", other),
        }
    }

    #[test]
    fn menu_arrow_keys_move_selection() {
        let groups = fruit_groups();
        let mut m = Matcher::with_defaults();
        open_fruit_menu(&mut m, &groups);
        assert_eq!(m.phase(), Phase::MenuOpen);
        assert_eq!(m.selected(), 0);
        m.feed(&nav(0x28, 10), &groups);
        assert_eq!(m.selected(), 1);
        m.feed(&nav(0x26, 11), &groups);
        assert_eq!(m.selected(), 0);
        // 首项继续上移循环到末项
        m.feed(&nav(0x26, 12), &groups);
        assert_eq!(m.selected(), 2);
        // 末项继续下移回卷到首项
        m.feed(&nav(0x28, 13), &groups);
        assert_eq!(m.selected(), 0);
        // 方向键不改变过滤串与回删字符数
        assert_eq!(m.filter_query(), "");
        assert_eq!(m.backspaces(), 6);
    }

    #[test]
    fn menu_enter_injects_highlighted_item() {
        let groups = fruit_groups();
        let mut m = Matcher::with_defaults();
        open_fruit_menu(&mut m, &groups);
        m.feed(&nav(0x28, 10), &groups);
        match m.feed(&nav(0x0D, 5), &groups) {
            Outcome::DirectInject { plan } => {
                assert_eq!(plan.item_id, "b");
                assert_eq!(plan.content, "BBB");
                assert_eq!(plan.backspaces, 6);
            }
            other => panic!("期望 DirectInject，实际 {:?}", other),
        }
        assert_eq!(m.phase(), Phase::Injecting);
    }

    #[test]
    fn menu_digit_key_selects_by_index() {
        let groups = fruit_groups();
        let mut m = Matcher::with_defaults();
        open_fruit_menu(&mut m, &groups);
        match m.feed(&KeyEvent::char('2', 4), &groups) {
            Outcome::DirectInject { plan } => {
                assert_eq!(plan.item_id, "b");
                // u + fruit 共 6 个字符，数字键 2 也已落进编辑区，必须回删 7 个。
                assert_eq!(plan.backspaces, 7);
            }
            other => panic!("期望 DirectInject，实际 {:?}", other),
        }
    }

    #[test]
    fn menu_escape_closes_without_inject() {
        let groups = fruit_groups();
        let mut m = Matcher::with_defaults();
        open_fruit_menu(&mut m, &groups);
        m.feed(&nav(0x28, 10), &groups);
        match m.feed(&KeyEvent::escape(5), &groups) {
            Outcome::Cancelled { reason } => assert_eq!(reason, ResetReason::Escape),
            other => panic!("期望 Cancelled，实际 {:?}", other),
        }
        assert_eq!(m.phase(), Phase::Idle);
        assert!(m.candidates().is_empty());
    }

    // ---------- 前缀残留回归：ukf 三条注入路径的回删数必须与已输入字符数一致 ----------

    fn kf_single() -> Group {
        group(
            "g_kf",
            "kf",
            "客服快捷语",
            vec![item("i_kf1", "开场白", "您好，很高兴为您服务", 1)],
        )
    }

    fn kf_multi() -> Group {
        group(
            "g_kf",
            "kf",
            "客服快捷语",
            vec![
                item("i_kf1", "开场白", "您好，很高兴为您服务", 1),
                item("i_kf2", "结束语", "感谢您的咨询，再见", 2),
                item("i_kf3", "道歉", "非常抱歉给您带来不便", 3),
            ],
        )
    }

    #[test]
    fn ukf_group_direct_deletes_prefix_too() {
        let groups = vec![kf_single()];
        let mut m = Matcher::with_defaults();
        assert_eq!(
            m.feed(&KeyEvent::char('u', 10), &groups),
            Outcome::Armed { prefix: 'u' }
        );
        assert_eq!(m.typed_chars(), 1);
        m.feed(&KeyEvent::char('k', 20), &groups);
        assert_eq!(m.typed_chars(), 2);
        match m.feed(&KeyEvent::char('f', 30), &groups) {
            Outcome::DirectInject { plan } => {
                assert_eq!(plan.item_id, "i_kf1");
                assert_eq!(plan.backspaces, 3, "u + kf 共 3 个字符，前缀 u 必须一并回删");
            }
            other => panic!("期望 DirectInject，实际 {:?}", other),
        }
        assert_eq!(m.phase(), Phase::Idle);
    }

    #[test]
    fn ukf_menu_select_deletes_prefix_too() {
        let groups = vec![kf_multi()];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        m.feed(&KeyEvent::char('k', 20), &groups);
        match m.feed(&KeyEvent::char('f', 30), &groups) {
            Outcome::MenuOpen {
                candidates,
                backspaces,
                ..
            } => {
                assert_eq!(candidates.len(), 3);
                assert_eq!(backspaces, 3, "菜单态同样需要回删 u + kf");
            }
            other => panic!("期望 MenuOpen，实际 {:?}", other),
        }
        let plan = m.select(2, &groups).expect("数字键应能选中候选");
        assert_eq!(plan.item_id, "i_kf2");
        assert_eq!(plan.backspaces, 3, "菜单选中后的注入计划回删数必须为 3");
    }

    #[test]
    fn ukf_menu_digit_key_deletes_digit_and_prefix() {
        // 真机复现：输入 u k f 1 时，数字 1 会先被目标程序写进编辑区，
        // 回删数必须是 4（u + kf + 1），否则 u 会残留。
        let groups = vec![kf_multi()];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        m.feed(&KeyEvent::char('k', 20), &groups);
        m.feed(&KeyEvent::char('f', 30), &groups);
        match m.feed(&KeyEvent::char('1', 40), &groups) {
            Outcome::DirectInject { plan } => {
                assert_eq!(plan.item_id, "i_kf1");
                assert_eq!(
                    plan.backspaces, 4,
                    "u + kf + 数字 1 共 4 个字符，数字键也必须回删"
                );
            }
            other => panic!("期望 DirectInject，实际 {:?}", other),
        }
        assert_eq!(m.phase(), Phase::Injecting);
        m.finish_inject();
        assert_eq!(m.phase(), Phase::Idle);
        assert_eq!(m.typed_chars(), 1, "注入结束后额外计数必须清零");
    }

    #[test]
    fn ukf_menu_filter_deletes_filter_chars_too() {
        let groups = vec![kf_multi()];
        let mut m = Matcher::with_defaults();
        m.feed(&KeyEvent::char('u', 10), &groups);
        m.feed(&KeyEvent::char('k', 20), &groups);
        m.feed(&KeyEvent::char('f', 30), &groups);
        // 菜单打开后再输入过滤字符 "a"（拉丁字母作为过滤查询）。
        match m.feed(&KeyEvent::char('a', 40), &groups) {
            Outcome::MenuOpen { backspaces, .. } => {
                assert_eq!(backspaces, 4, "u + kf + 过滤字符 共 4 个字符");
            }
            other => panic!("期望 MenuOpen，实际 {:?}", other),
        }
        assert_eq!(m.typed_chars(), 4);
        // 退格撤回过滤字符后，回删数必须回到 3。
        match m.feed(&KeyEvent::backspace(50), &groups) {
            Outcome::MenuOpen { backspaces, .. } => {
                assert_eq!(backspaces, 3);
            }
            other => panic!("期望 MenuOpen，实际 {:?}", other),
        }
        assert_eq!(m.backspaces(), m.typed_chars());
    }

    #[test]
    fn typed_chars_always_equals_backspaces() {
        let groups = vec![kf_multi()];
        let mut m = Matcher::with_defaults();
        for (idx, ch) in ['u', 'k', 'f', 'a', 'b'].into_iter().enumerate() {
            m.feed(&KeyEvent::char(ch, 10 + idx as u64 * 10), &groups);
            assert_eq!(
                m.backspaces(),
                m.typed_chars(),
                "输入 {} 后回删数与已输入字符数必须一致",
                ch
            );
        }
        let text = m.buffer_snapshot();
        assert_eq!(
            m.backspaces(),
            text.chars().filter(|c| !c.is_control()).count().max(1),
            "回删数应与缓冲区中可见字符数一致"
        );
    }
}
