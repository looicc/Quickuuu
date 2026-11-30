//! 数据模型（对应 docs/数据模型.md）
//!
//! 该模块只描述数据结构与校验规则，不依赖 Win32，也不依赖 tauri，
//! 供 matcher / storage / variable / 前端命令层共同使用。

use serde::{Deserialize, Serialize};

mod seed;
pub use seed::demo_groups;

/// 短语库当前的结构版本。
pub const SCHEMA_VERSION: i64 = 1;
/// 组触发字符最大长度。
pub const TRIGGER_MAX_LEN: usize = 10;
/// 条目名称最大字符数。
pub const LABEL_MAX_CHARS: usize = 64;
/// 条目正文最大字符数。
pub const CONTENT_MAX_CHARS: usize = 20000;
/// 备注最大字符数。
pub const REMARK_MAX_CHARS: usize = 200;
/// 组名最大字符数。
pub const GROUP_NAME_MAX_CHARS: usize = 32;
/// 组描述最大字符数。
pub const GROUP_DESC_MAX_CHARS: usize = 200;

fn default_schema_version() -> i64 {
    SCHEMA_VERSION
}

fn default_true() -> bool {
    true
}

/// groups.json 顶层结构。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupsFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: i64,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub groups: Vec<Group>,
}

impl Default for GroupsFile {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            revision: 0,
            groups: Vec::new(),
        }
    }
}

impl GroupsFile {
    pub fn find_group(&self, trigger: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.trigger == trigger)
    }

    /// 匹配可用组列表：启用 + 含可用条目 + 触发字符合法。
    pub fn matchable_groups(&self) -> Vec<&Group> {
        self.groups
            .iter()
            .filter(|g| g.enabled && !g.items.is_empty() && validate_trigger(&g.trigger).is_ok())
            .collect()
    }

    pub fn find_item(&self, group_id: &str, item_id: &str) -> Option<(&Group, &Item)> {
        self.groups.iter().find(|g| g.id == group_id).and_then(|g| {
            g.items
                .iter()
                .find(|i| i.id == item_id)
                .map(|i| (g, i))
        })
    }
}

/// 短语组。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub trigger: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub order: i64,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub items: Vec<Item>,
}

impl Group {
    /// 参与候选集的条目：启用状态。
    pub fn enabled_items(&self) -> Vec<&Item> {
        self.items.iter().filter(|i| i.enabled).collect()
    }

    /// 按 order 升序、created_at 升序排序后的启用条目。
    pub fn ordered_items(&self) -> Vec<&Item> {
        let mut items = self.enabled_items();
        items.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.created_at.cmp(&b.created_at)));
        items
    }
}

/// 短语条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub remark: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub order: i64,
    #[serde(default)]
    pub hotkey_hint: Option<String>,
    #[serde(default)]
    pub completion: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub stats: ItemStats,
}

/// 条目使用统计。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ItemStats {
    #[serde(default)]
    pub use_count: u64,
    #[serde(default)]
    pub last_used_at: Option<String>,
}

/// 应用配置（settings.json）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub trigger: TriggerSettings,
    #[serde(default)]
    pub behavior: BehaviorSettings,
    #[serde(default)]
    pub scope: ScopeSettings,
    #[serde(default)]
    pub appearance: AppearanceSettings,
    #[serde(default)]
    pub startup: StartupSettings,
    #[serde(default)]
    pub diagnostics: DiagnosticsSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            trigger: TriggerSettings::default(),
            behavior: BehaviorSettings::default(),
            scope: ScopeSettings::default(),
            appearance: AppearanceSettings::default(),
            startup: StartupSettings::default(),
            diagnostics: DiagnosticsSettings::default(),
        }
    }
}

/// 触发相关配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerSettings {
    /// 全局前缀字符，单字母。
    #[serde(default = "default_prefix")]
    pub prefix_char: String,
    /// 二级触发字符最大长度（1-10）。
    #[serde(default = "default_second_max_len")]
    pub second_char_max_len: usize,
}

fn default_prefix() -> String {
    "u".to_string()
}

fn default_second_max_len() -> usize {
    10
}

impl Default for TriggerSettings {
    fn default() -> Self {
        Self {
            prefix_char: default_prefix(),
            second_char_max_len: default_second_max_len(),
        }
    }
}

impl TriggerSettings {
    pub fn prefix(&self) -> char {
        self.prefix_char
            .chars()
            .next()
            .unwrap_or('u')
            .to_ascii_lowercase()
    }
}

/// 行为相关配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BehaviorSettings {
    #[serde(default = "default_buffer_reset_ms")]
    pub buffer_reset_ms: u64,
    #[serde(default = "default_menu_timeout_ms")]
    pub menu_timeout_ms: u64,
    #[serde(default = "default_menu_max_items")]
    pub menu_max_items: usize,
    #[serde(default = "default_true")]
    pub fuzzy_filter: bool,
    #[serde(default)]
    pub inject_method: InjectMethod,
    #[serde(default = "default_paste_delay_ms")]
    pub paste_delay_ms: u64,
    #[serde(default = "default_ime_guard_ms")]
    pub ime_guard_ms: u64,
    #[serde(default = "default_true")]
    pub skip_password_fields: bool,
}

fn default_buffer_reset_ms() -> u64 {
    5000
}
fn default_menu_timeout_ms() -> u64 {
    3000
}
fn default_menu_max_items() -> usize {
    9
}
fn default_paste_delay_ms() -> u64 {
    50
}
fn default_ime_guard_ms() -> u64 {
    120
}

impl Default for BehaviorSettings {
    fn default() -> Self {
        Self {
            buffer_reset_ms: default_buffer_reset_ms(),
            menu_timeout_ms: default_menu_timeout_ms(),
            menu_max_items: default_menu_max_items(),
            fuzzy_filter: true,
            inject_method: InjectMethod::Keystroke,
            paste_delay_ms: default_paste_delay_ms(),
            ime_guard_ms: default_ime_guard_ms(),
            skip_password_fields: true,
        }
    }
}

/// 文本注入方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InjectMethod {
    /// 剪贴板粘贴（历史遗留枚举值，仅为兼容旧配置保留；工具本体不读写剪贴板）。
    Clipboard,
    /// 逐字符键盘输入（唯一实际执行的注入方式）。
    Keystroke,
    /// 自动选择（历史遗留枚举值，现等价于 `Keystroke`）。
    Auto,
}

impl Default for InjectMethod {
    fn default() -> Self {
        // 纯文本扩展工具，不涉及系统剪贴板，默认即逐字符输入。
        InjectMethod::Keystroke
    }
}

/// 生效范围配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopeSettings {
    #[serde(default)]
    pub mode: ScopeMode,
    #[serde(default)]
    pub process_list: Vec<String>,
}

impl Default for ScopeSettings {
    fn default() -> Self {
        Self {
            mode: ScopeMode::All,
            process_list: Vec::new(),
        }
    }
}

/// 进程生效模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeMode {
    /// 全部程序生效。
    All,
    /// 仅名单内程序生效。
    Include,
    /// 排除名单内程序。
    Exclude,
}

impl Default for ScopeMode {
    fn default() -> Self {
        ScopeMode::All
    }
}

/// 外观配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppearanceSettings {
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default = "default_menu_width")]
    pub menu_width: u32,
    #[serde(default = "default_menu_max_height")]
    pub menu_max_height: u32,
    #[serde(default = "default_menu_opacity")]
    pub menu_opacity: u8,
    #[serde(default = "default_true")]
    pub menu_show_index: bool,
}

fn default_menu_width() -> u32 {
    // 与软件内「菜单预览」页宽度一致；实际窗口宽度由 AppearanceSettings.menu_width 控制。
    crate::menu::MENU_WIDTH as u32
}
fn default_menu_max_height() -> u32 {
    480
}
fn default_menu_opacity() -> u8 {
    98
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            menu_width: default_menu_width(),
            menu_max_height: default_menu_max_height(),
            menu_opacity: default_menu_opacity(),
            menu_show_index: true,
        }
    }
}

/// 主题模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

impl Default for ThemeMode {
    fn default() -> Self {
        ThemeMode::System
    }
}

/// 启动配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartupSettings {
    #[serde(default)]
    pub run_at_login: bool,
    #[serde(default)]
    pub start_minimized: bool,
    /// 点击窗口关闭按钮时是否缩到系统托盘（隐藏窗口与任务栏图标）。
    #[serde(default = "default_minimize_to_tray")]
    pub minimize_to_tray: bool,
}

fn default_minimize_to_tray() -> bool {
    true
}

impl Default for StartupSettings {
    fn default() -> Self {
        Self {
            run_at_login: false,
            start_minimized: false,
            minimize_to_tray: default_minimize_to_tray(),
        }
    }
}


/// 诊断配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsSettings {
    #[serde(default)]
    pub log_level: LogLevel,
    #[serde(default)]
    pub trace_hook_events: bool,
}

impl Default for DiagnosticsSettings {
    fn default() -> Self {
        Self {
            log_level: LogLevel::Info,
            trace_hook_events: false,
        }
    }
}

/// 日志级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl Default for LogLevel {
    fn default() -> Self {
        LogLevel::Info
    }
}

/// 校验组触发字符：^[a-z0-9]{1,10}$（统一转小写后校验）。
pub fn validate_trigger(trigger: &str) -> Result<(), String> {
    let lowered = trigger.to_ascii_lowercase();
    if lowered.is_empty() {
        return Err("触发字符不能为空".to_string());
    }
    if lowered.chars().count() > TRIGGER_MAX_LEN {
        return Err(format!("触发字符最多 {} 位", TRIGGER_MAX_LEN));
    }
    if !lowered
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    {
        return Err("触发字符只允许字母和数字".to_string());
    }
    Ok(())
}

/// 校验前缀字符：单字母。
pub fn validate_prefix(prefix: &str) -> Result<(), String> {
    let chars: Vec<char> = prefix.chars().collect();
    if chars.len() != 1 {
        return Err("前缀字符必须是单个字母".to_string());
    }
    if !chars[0].is_ascii_alphabetic() {
        return Err("前缀字符必须是字母".to_string());
    }
    Ok(())
}

/// 校验组名。
pub fn validate_group_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("组名不能为空".to_string());
    }
    if trimmed.chars().count() > GROUP_NAME_MAX_CHARS {
        return Err(format!("组名最多 {} 个字符", GROUP_NAME_MAX_CHARS));
    }
    Ok(())
}

/// 校验条目。
pub fn validate_item(item: &Item) -> Result<(), String> {
    if item.label.trim().is_empty() {
        return Err("条目名称不能为空".to_string());
    }
    if item.label.chars().count() > LABEL_MAX_CHARS {
        return Err(format!("条目名称最多 {} 个字符", LABEL_MAX_CHARS));
    }
    if item.content.chars().count() > CONTENT_MAX_CHARS {
        return Err(format!("正文最多 {} 个字符", CONTENT_MAX_CHARS));
    }
    if let Some(remark) = &item.remark {
        if remark.chars().count() > REMARK_MAX_CHARS {
            return Err(format!("备注最多 {} 个字符", REMARK_MAX_CHARS));
        }
    }
    Ok(())
}

/// 校验整库：触发字符格式、唯一性、ID 唯一、名称为空等。
pub fn validate_groups(file: &GroupsFile) -> Result<(), String> {
    let mut seen_triggers = std::collections::HashSet::new();
    let mut seen_ids = std::collections::HashSet::new();
    for group in &file.groups {
        validate_trigger(&group.trigger)?;
        validate_group_name(&group.name)?;
        let lowered = group.trigger.to_ascii_lowercase();
        if !seen_triggers.insert(lowered) {
            return Err(format!("触发字符重复：{}", group.trigger));
        }
        if !seen_ids.insert(group.id.clone()) {
            return Err(format!("组 ID 重复：{}", group.id));
        }
        for item in &group.items {
            validate_item(item)?;
            if !seen_ids.insert(item.id.clone()) {
                return Err(format!("条目 ID 重复：{}", item.id));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, label: &str, order: i64) -> Item {
        Item {
            id: id.to_string(),
            label: label.to_string(),
            content: "内容".to_string(),
            remark: None,
            enabled: true,
            order,
            hotkey_hint: None,
            completion: false,
            created_at: "2026-11-27T10:00:00+08:00".to_string(),
            updated_at: "2026-11-27T10:00:00+08:00".to_string(),
            stats: ItemStats::default(),
        }
    }

    fn group(id: &str, trigger: &str, items: Vec<Item>) -> Group {
        Group {
            id: id.to_string(),
            trigger: trigger.to_string(),
            name: "组".to_string(),
            description: None,
            enabled: true,
            order: 1,
            created_at: "2026-11-27T10:00:00+08:00".to_string(),
            updated_at: "2026-11-27T10:00:00+08:00".to_string(),
            items,
        }
    }

    #[test]
    fn trigger_validation_accepts_valid() {
        assert!(validate_trigger("sx").is_ok());
        assert!(validate_trigger("a1b2c3").is_ok());
        assert!(validate_trigger("SX").is_ok());
    }

    #[test]
    fn trigger_validation_rejects_invalid() {
        assert!(validate_trigger("").is_err());
        assert!(validate_trigger("s-x").is_err());
        assert!(validate_trigger("abcdefghijk").is_err());
        assert!(validate_trigger("中文").is_err());
    }

    #[test]
    fn prefix_validation() {
        assert!(validate_prefix("u").is_ok());
        assert!(validate_prefix("U").is_ok());
        assert!(validate_prefix("uu").is_err());
        assert!(validate_prefix("1").is_err());
    }

    #[test]
    fn duplicate_trigger_rejected() {
        let file = GroupsFile {
            schema_version: 1,
            revision: 1,
            groups: vec![
                group("g_000001", "sx", vec![item("i_000001", "A", 1)]),
                group("g_000002", "SX", vec![item("i_000002", "B", 1)]),
            ],
        };
        assert!(validate_groups(&file).is_err());
    }

    #[test]
    fn ordered_items_sorted_by_order_then_created_at() {
        let g = group(
            "g_000001",
            "sx",
            vec![item("i_1", "C", 2), item("i_2", "A", 1), item("i_3", "B", 1)],
        );
        let labels: Vec<&str> = g.ordered_items().iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, vec!["A", "B", "C"]);
    }

    #[test]
    fn disabled_items_excluded() {
        let mut disabled = item("i_2", "隐藏", 2);
        disabled.enabled = false;
        let g = group("g_000001", "sx", vec![item("i_1", "显示", 1), disabled]);
        assert_eq!(g.enabled_items().len(), 1);
    }
}
